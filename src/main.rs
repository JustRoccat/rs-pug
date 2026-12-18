use anyhow::Result;
use clap::Parser;
use crossterm::event::{self, Event, KeyEvent};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::mpsc;
mod actions;
mod audio;
mod cli;
mod config;
mod core;
mod cover;
mod db;
mod discord;
mod eq;
mod events;
mod extras;
mod fft;
mod fx;
mod icons;
mod input;
mod lyrics;
mod lyrics_online;
mod model;
mod mpris;
mod mpv;
mod paths;
mod playlist;
mod plugins;
mod sonum;
mod storage;
mod terminal;
mod tui;
mod ui_helpers;
mod utils;
mod visualizer;
use config::load_config_with_diagnostics;
use core::{Core, CoreCmd, CoreEvent};
use input::KeyPluginAction;
use model::{App, MainTabKind, Tab};
use plugins::{
    PluginDispatch, PluginManager, PluginPanel, PluginTab, PluginUiConfig, PluginUiInject,
    PluginUiSections, PluginUiState,
};
use storage::Storage;
enum PluginTaskResult {
    UiConfig(Option<PluginUiConfig>),
    UiUpdate {
        state: PluginUiState,
        layout: Option<plugins::PluginLayoutConfig>,
    },
    UiSurface {
        state: PluginUiState,
        surface: Option<(
            Vec<PluginTab>,
            Vec<PluginPanel>,
            PluginUiSections,
            PluginUiInject,
        )>,
    },
    EventDispatch(PluginDispatch),
    KeyDispatch {
        key: KeyEvent,
        state: PluginUiState,
        dispatch: PluginDispatch,
    },
    PluginsReloaded,
}
struct PendingPluginKey {
    key: KeyEvent,
    labels: Vec<String>,
    state: PluginUiState,
}
fn init_logging(debug: bool) {
    if !debug {
        return;
    }
    let path = config::log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let file = match fs::File::create(&path) {
        Ok(file) => file,
        Err(_) => return,
    };
    let _ =
        simplelog::WriteLogger::init(log::LevelFilter::Debug, simplelog::Config::default(), file);
    log::info!(
        "rs-pug starting, debug logging enabled -> {}",
        path.display()
    );
}
const MAX_IPC_LINE_BYTES: usize = 4096;
async fn read_ipc_line<R>(
    reader: &mut tokio::io::BufReader<R>,
    pending: &mut Vec<u8>,
) -> std::io::Result<Option<String>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    loop {
        if let Some(pos) = pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = pending.drain(..=pos).collect();
            return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
        }
        if pending.len() > MAX_IPC_LINE_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "IPC line too long",
            ));
        }
        let mut chunk = [0u8; 256];
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            if pending.is_empty() {
                return Ok(None);
            }
            let line = std::mem::take(pending);
            return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
        }
        pending.extend_from_slice(&chunk[..n]);
    }
}
fn validated_ipc_play(raw: &str) -> Option<String> {
    let arg = raw.trim();
    if arg.is_empty() {
        return None;
    }
    if arg.starts_with("http://") || arg.starts_with("https://") {
        return Some(arg.to_owned());
    }
    let path = Path::new(arg);
    if path.is_absolute() && path.exists() {
        return Some(arg.to_owned());
    }
    None
}
#[tokio::main]
async fn main() -> Result<()> {
    let args = cli::Args::parse();
    init_logging(args.debug);
    let ipc_sock_path = config::default_ipc_socket();
    let is_client_cmd = args.toggle_pause || args.next || args.prev || args.play.is_some();
    if is_client_cmd {
        if let Ok(mut stream) = tokio::net::UnixStream::connect(&ipc_sock_path).await {
            use tokio::io::AsyncWriteExt;
            if args.toggle_pause {
                let _ = stream.write_all(b"TOGGLE_PAUSE\n").await;
            }
            if args.next {
                let _ = stream.write_all(b"NEXT\n").await;
            }
            if args.prev {
                let _ = stream.write_all(b"PREV\n").await;
            }
            if let Some(play) = args.play {
                let _ = stream.write_all(format!("PLAY {play}\n").as_bytes()).await;
            }
        } else {
            log::warn!("failed to connect to IPC socket at {ipc_sock_path}");
            eprintln!("Failed to connect to rs-pug instance at {ipc_sock_path}. Is it running?");
            std::process::exit(1);
        }
        return Ok(());
    }
    terminal::install_panic_hook();
    config::ensure_default_dirs();
    sonum::ensure_sonum_config();
    let (mut config, config_warning, config_path) = load_config_with_diagnostics();
    if let Some(source_arg) = args.source {
        match cli::resolve_cli_source(&source_arg, &config.search.custom_sources) {
            Ok(source) => config.search.source = source,
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(2);
            }
        }
    }
    if args.validate {
        let (report, code) =
            cli::validate_report(&config, config_warning.as_deref(), config_path.as_deref());
        print!("{report}");
        std::process::exit(code);
    }
    let plugin_manager = Arc::new(Mutex::new(PluginManager::load(
        config.general.plugins_enabled,
        config.general.plugins_dir.as_str(),
        config.lua.allow_lua_ui_changes,
    )));
    let mut terminal = terminal::setup_terminal()?;
    cover::init_terminal_cell_size();
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (evt_tx, mut evt_rx) = mpsc::unbounded_channel();
    let (plugin_tx, mut plugin_rx) = mpsc::unbounded_channel();
    let (mpris_server, mut mpris_action_rx) =
        mpris::MprisServer::start(config.general.mpris_enabled).await;
    let discord =
        discord::DiscordClient::start(config.discord.enabled, config.discord.client_id.clone());
    let core = match Core::new(config.clone(), Arc::clone(&plugin_manager)).await {
        Ok(core) => core,
        Err(err) => {
            terminal::restore_terminal(terminal)?;
            return Err(err);
        }
    };
    tokio::spawn(core.run(cmd_rx, evt_tx.clone(), cmd_tx.clone()));
    let ipc_cmd_tx = cmd_tx.clone();
    tokio::spawn(async move {
        config::ensure_socket_parent(&ipc_sock_path);
        if tokio::net::UnixStream::connect(&ipc_sock_path)
            .await
            .is_ok()
        {
            log::error!("another rs-pug instance owns IPC socket at {ipc_sock_path}");
            return;
        }
        let _ = std::fs::remove_file(&ipc_sock_path);
        let listener = match tokio::net::UnixListener::bind(&ipc_sock_path) {
            Ok(listener) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(
                        &ipc_sock_path,
                        std::fs::Permissions::from_mode(0o600),
                    );
                }
                listener
            }
            Err(err) => {
                log::error!("failed to bind IPC socket at {ipc_sock_path}: {err}");
                eprintln!("Failed to bind IPC socket at {ipc_sock_path}: {err}");
                return;
            }
        };
        {
            use tokio::io::BufReader;
            loop {
                if let Ok((mut stream, _)) = listener.accept().await {
                    let tx = ipc_cmd_tx.clone();
                    tokio::spawn(async move {
                        let (read, _) = stream.split();
                        let mut reader = BufReader::new(read);
                        let mut pending = Vec::new();
                        let mut line_count = 0usize;
                        loop {
                            let line = match read_ipc_line(&mut reader, &mut pending).await {
                                Ok(Some(line)) => line,
                                Ok(None) => break,
                                Err(_) => {
                                    log::warn!("dropping oversize IPC line");
                                    break;
                                }
                            };
                            line_count += 1;
                            if line_count > 1000 {
                                log::warn!("IPC client exceeded line limit, dropping connection");
                                break;
                            }
                            let cmd = line.trim();
                            if cmd == "TOGGLE_PAUSE" {
                                let _ = tx.send(CoreCmd::TogglePause);
                            } else if cmd == "NEXT" {
                                let _ = tx.send(CoreCmd::Next);
                            } else if cmd == "PREV" {
                                let _ = tx.send(CoreCmd::Prev);
                            } else if let Some(path) = cmd.strip_prefix("PLAY ") {
                                match validated_ipc_play(path) {
                                    Some(url) => {
                                        let song = crate::model::Song {
                                            id: url.clone(),
                                            title: url.clone(),
                                            webpage_url: url,
                                            uploader: Some("IPC".to_string()),
                                            duration: None,
                                            origin: None,
                                        };
                                        let _ = tx.send(CoreCmd::Play(song));
                                    }
                                    None => {
                                        log::warn!("rejected IPC PLAY payload");
                                    }
                                }
                            }
                        }
                    });
                }
            }
        }
    });
    let storage = match Storage::init() {
        Ok(storage) => storage,
        Err(err) => {
            log::error!("failed to init storage: {err}");
            terminal::restore_terminal(terminal)?;
            anyhow::bail!("Failed to init storage: {err}");
        }
    };
    let mut app = App::new(storage);
    app.apply_config(&config);
    if let Some(warning) = config_warning {
        app.set_flash(warning, 6);
    }
    if config.general.fft_visualizer_default {
        app.show_fft = true;
        app.fft_state = Some(fft::start_fft_monitor());
    }
    if app.plugin_ui.allow_lua_ui_changes {
        app.set_flash("Lua UI changes enabled", 4);
    }
    if let Ok(plugins) = plugin_manager.try_lock() {
        for warning in plugins.drain_warnings() {
            app.push_plugin_warning(warning.label());
        }
    }
    match app.storage.load_playlists() {
        Ok(playlists) => {
            app.playlists.playlists = playlists;
            app.playlists.expanded = vec![false; app.playlists.playlists.len()];
        }
        Err(e) => app.set_flash(format!("Error loading playlists: {e}"), 5),
    }
    if config.general.smart_playlists_enabled {
        playlist::refresh_smart_playlist(&mut app);
    }
    match app.storage.load_recently_played() {
        Ok(recent) => app.recently_played = recent.into(),
        Err(e) => app.set_flash(format!("Error loading recent: {e}"), 5),
    }
    if let Some((window, offset, total)) = ui_helpers::fetch_local_window(&app, 0) {
        app.local.window = window;
        app.local.offset = offset;
        app.local.total = total;
    }
    if let Ok(Some(session)) = app.storage.load_session() {
        app.queue = session.queue.into();
        app.selected_queue = 0;
        app.volume = session.volume.min(130);
        app.muted = session.muted;
        app.repeat_mode = session.repeat;
        app.playback_speed = session.speed.clamp(0.25, 2.0);
        app.playback_pos = session.position.max(0.0);
        if session.muted {
            let _ = cmd_tx.send(CoreCmd::ToggleMute);
        }
        let _ = cmd_tx.send(CoreCmd::SetVolume(app.volume));
        app.resume_pending = session
            .current
            .clone()
            .map(|song| (song.id.clone(), session.position.max(0.0)));
        if let Some(current) = session.current {
            app.set_flash(format!("Resumed session: {}", current.title), 3);
            let _ = cmd_tx.send(CoreCmd::Play(current));
        }
    }
    crate::audio::apply_startup_audio(&cmd_tx, &app);
    app.eq.custom_presets = config::load_eq_presets();
    app.local.scanning = true;
    let storage_clone = app.storage.clone();
    let config_clone = config.clone();
    let evt_tx_clone = evt_tx.clone();
    tokio::spawn(async move {
        let _ = tokio::task::spawn_blocking(move || {
            core::check_and_refresh_library(&config_clone, &storage_clone)
        })
        .await;
        let _ = evt_tx_clone.send(CoreEvent::LibraryRefreshDone);
    });
    let tick_rate = Duration::from_millis(33);
    let (hr_result_tx, mut hr_result_rx) = mpsc::unbounded_channel::<HotReloadResult>();
    let (hr_paths_tx, hr_paths_rx) = mpsc::unbounded_channel::<HotReloadPaths>();
    let (cover_tx, mut cover_rx) = mpsc::unbounded_channel::<cover::CoverResult>();
    let (proto_tx, mut proto_rx) = mpsc::unbounded_channel::<ProtoResult>();
    let (lyrics_tx, mut lyrics_rx) =
        mpsc::unbounded_channel::<(String, Option<crate::lyrics::Lyrics>)>();
    spawn_hot_reload_task(config.clone(), hr_result_tx, hr_paths_rx);
    let mut startup_ui_config_scheduled = false;
    let mut startup_ui_config_done = !app.plugin_ui.allow_lua_ui_changes;
    let mut ui_update_pending = false;
    let mut ui_surface_pending = false;
    let mut key_hook_pending = false;
    let mut queued_plugin_keys = VecDeque::new();
    let mut last_ui_state: Option<PluginUiState> = None;
    let mut last_ui_surface_state: Option<PluginUiState> = None;
    let mut last_cover_build = Instant::now()
        .checked_sub(Duration::from_secs(60))
        .unwrap_or_else(Instant::now);
    let mut proto_inflight: Option<(String, crate::cover::CoverBackend, u16, u16, u16, u16)> = None;
    let mut run_error: Option<anyhow::Error> = None;
    let mut cover_inflight = 0usize;
    let mut lyrics_inflight = 0usize;
    let mut mpris_extra_key = String::new();
    let mut mpris_extra = mpris::MprisLocalMeta::default();
    let mut mpris_art_key = String::new();
    let mut mpris_art_url: Option<String> = None;
    loop {
        while let Ok(hr) = hr_result_rx.try_recv() {
            let mut should_reload_plugins = hr.plugins_changed;
            if hr.config_changed {
                let old = config.clone();
                let prev_opt_theme = app.opt_theme.clone();
                let (reloaded, warning, _) = load_config_with_diagnostics();
                config = reloaded;
                let prev_lyrics = app.opt_lyrics_source;
                app.apply_config(&config);
                discord.set_config(app.opt_discord_enabled, app.opt_discord_client_id.clone());
                app.opt_theme = prev_opt_theme;
                if app.opt_lyrics_source != prev_lyrics {
                    app.lyrics.key.clear();
                }
                if config::custom_source_for(app.opt_source, &app.opt_custom_sources).is_none()
                    && matches!(app.opt_source, config::SearchSource::Custom(_))
                {
                    app.opt_source = config::SearchSource::YouTube;
                    config.search.source = config::SearchSource::YouTube;
                    app.set_flash(
                        "Saved search source no longer exists, falling back to YouTube",
                        6,
                    );
                }
                app.sync_albums_tab();
                let _ = cmd_tx.send(CoreCmd::UpdateSearchSource(
                    app.opt_source,
                    std::sync::Arc::clone(&app.opt_custom_sources),
                ));
                if let Some(warning) = warning {
                    app.set_flash(warning, 6);
                }
                let _ = hr_paths_tx.send(HotReloadPaths {
                    plugins_dir: config.general.plugins_dir.clone(),
                    music_dirs: config.general.music_directories.clone(),
                });
                if config.general.plugins_enabled != old.general.plugins_enabled
                    || config.general.plugins_dir != old.general.plugins_dir
                    || config.lua.allow_lua_ui_changes != old.lua.allow_lua_ui_changes
                {
                    should_reload_plugins = true;
                }
            }
            if hr.eq_changed {
                app.eq.custom_presets = config::load_eq_presets();
            }
            if should_reload_plugins {
                spawn_plugin_reload_task(
                    &plugin_manager,
                    &plugin_tx,
                    config.general.plugins_enabled,
                    config.general.plugins_dir.clone(),
                    config.lua.allow_lua_ui_changes,
                );
            }
            if hr.music_changed && !app.local.scanning {
                app.local.scanning = true;
                let storage_clone = app.storage.clone();
                let config_clone = config.clone();
                let evt_tx_clone = evt_tx.clone();
                tokio::spawn(async move {
                    let _ = tokio::task::spawn_blocking(move || {
                        core::check_and_refresh_library(&config_clone, &storage_clone)
                    })
                    .await;
                    let _ = evt_tx_clone.send(CoreEvent::LibraryRefreshDone);
                });
            }
        }
        while let Ok(action) = mpris_action_rx.try_recv() {
            match action {
                mpris::MprisAction::Next => {
                    actions::dispatch(&mut app, &cmd_tx, actions::Action::Next);
                }
                mpris::MprisAction::Previous => {
                    actions::dispatch(&mut app, &cmd_tx, actions::Action::Prev);
                }
                mpris::MprisAction::Play => {
                    if app.player_state == model::PlayerState::Idle
                        && let Some(song) = app.current_song.clone()
                    {
                        let _ = cmd_tx.send(CoreCmd::Play(song));
                    } else if app.player_state != model::PlayerState::Playing {
                        let _ = cmd_tx.send(CoreCmd::TogglePause);
                    }
                }
                mpris::MprisAction::Pause => {
                    if app.player_state == model::PlayerState::Playing {
                        let _ = cmd_tx.send(CoreCmd::TogglePause);
                    }
                }
                mpris::MprisAction::PlayPause => {
                    if app.player_state == model::PlayerState::Idle
                        && let Some(song) = app.current_song.clone()
                    {
                        let _ = cmd_tx.send(CoreCmd::Play(song));
                    } else {
                        let _ = cmd_tx.send(CoreCmd::TogglePause);
                    }
                }
                mpris::MprisAction::Stop => {
                    let _ = cmd_tx.send(CoreCmd::Stop);
                }
                mpris::MprisAction::SeekRelative(offset_micros) => {
                    let seconds = (offset_micros as f64 / 1_000_000.0).round() as i32;
                    if seconds != 0 {
                        let _ = cmd_tx.send(CoreCmd::SeekBy(seconds));
                    }
                }
                mpris::MprisAction::SetPositionAbsolute(position_micros) => {
                    let seconds = (position_micros as f64 / 1_000_000.0).max(0.0);
                    let _ = cmd_tx.send(CoreCmd::RawMpv(serde_json::json!([
                        "seek", seconds, "absolute"
                    ])));
                    mpris_server.notify_seeked(seconds);
                }
                mpris::MprisAction::OpenUri(uri) => {
                    let _ = cmd_tx.send(CoreCmd::PlayUrl {
                        url: uri,
                        title: None,
                    });
                }
                mpris::MprisAction::SetVolume(volume) => {
                    let percent = (volume.clamp(0.0, 1.3) * 100.0).round() as u8;
                    let _ = cmd_tx.send(CoreCmd::SetVolume(percent));
                }
                mpris::MprisAction::SetLoopStatus(value) => {
                    app.repeat_mode = match value.as_str() {
                        "Track" => model::RepeatMode::One,
                        "Playlist" => model::RepeatMode::All,
                        _ => model::RepeatMode::Off,
                    };
                }
            }
        }
        if let Ok(plugins) = plugin_manager.try_lock() {
            for warning in plugins.drain_warnings() {
                app.push_plugin_warning(warning.label());
            }
        }
        let mut keep_running = true;
        while let Ok(result) = plugin_rx.try_recv() {
            match result {
                PluginTaskResult::UiConfig(config) => {
                    if let Some(config) = config {
                        events::apply_ui_config(&mut app, config);
                    }
                    startup_ui_config_done = true;
                    last_ui_state = None;
                    last_ui_surface_state = None;
                }
                PluginTaskResult::UiUpdate { state, layout } => {
                    if state == PluginUiState::from_app(&app)
                        && let Some(layout) = layout
                    {
                        events::apply_layout_config(&mut app, layout);
                        last_ui_state = Some(state);
                    }
                    ui_update_pending = false;
                }
                PluginTaskResult::UiSurface { state, surface } => {
                    if state.active_plugin_tab.is_some()
                        && app.plugin_ui.pending_plugin_tab == state.active_plugin_tab
                    {
                        app.plugin_ui.active_tab = app.plugin_ui.pending_plugin_tab.take();
                        app.active_tab = Tab::Options;
                        app.plugin_ui.active_custom_tab = None;
                    }
                    if state == PluginUiState::from_app(&app)
                        && let Some((tabs, panels, sections, inject)) = surface
                    {
                        app.plugin_ui.tabs = tabs;
                        if let Some(active) = app.plugin_ui.active_tab.clone() {
                            if !app.plugin_ui.tabs.iter().any(|t| t.id == active) {
                                app.plugin_ui.active_tab = None;
                            }
                        }
                        app.plugin_ui.panels = panels;
                        if app.plugin_ui.allow_lua_ui_changes {
                            app.plugin_ui.section_items = sections;
                            app.plugin_ui.inject = inject;
                        }
                        last_ui_surface_state = Some(state);
                    }
                    ui_surface_pending = false;
                }
                PluginTaskResult::EventDispatch(dispatch) => {
                    let _ = events::apply_plugin_dispatch(&mut app, &cmd_tx, dispatch);
                    last_ui_state = None;
                    last_ui_surface_state = None;
                }
                PluginTaskResult::KeyDispatch {
                    key,
                    state,
                    dispatch,
                } => {
                    key_hook_pending = false;
                    let stale = state != PluginUiState::from_app(&app);
                    if stale || !events::apply_plugin_dispatch(&mut app, &cmd_tx, dispatch) {
                        keep_running = input::handle_native_key_event(&mut app, key, &cmd_tx);
                    }
                    last_ui_state = None;
                    last_ui_surface_state = None;
                    if keep_running {
                        start_next_plugin_key(
                            &plugin_manager,
                            &plugin_tx,
                            &mut queued_plugin_keys,
                            &mut key_hook_pending,
                        );
                    }
                }
                PluginTaskResult::PluginsReloaded => {
                    startup_ui_config_scheduled = false;
                    startup_ui_config_done = !app.plugin_ui.allow_lua_ui_changes;
                    ui_update_pending = false;
                    ui_surface_pending = false;
                    last_ui_state = None;
                    last_ui_surface_state = None;
                    app.plugin_ui.tabs.clear();
                    app.plugin_ui.panels.clear();
                    app.plugin_ui.pending_plugin_tab = None;
                    app.plugin_ui.section_items.clear();
                    app.plugin_ui.inject = PluginUiInject::default();
                }
            }
            if !keep_running {
                crate::events::persist_session_now(&mut app);
                break;
            }
        }
        if !keep_running {
            crate::events::persist_session_now(&mut app);
            break;
        }
        let ui_state = PluginUiState::from_app(&app);
        if app.plugin_ui.allow_lua_ui_changes && !startup_ui_config_scheduled {
            spawn_ui_config_task(&plugin_manager, &plugin_tx, ui_state.clone());
            startup_ui_config_scheduled = true;
        }
        let ui_state = PluginUiState::from_app(&app);
        if startup_ui_config_done
            && app.plugin_ui.allow_lua_ui_changes
            && !ui_update_pending
            && last_ui_state.as_ref() != Some(&ui_state)
        {
            spawn_ui_update_task(&plugin_manager, &plugin_tx, ui_state.clone());
            ui_update_pending = true;
        }
        if startup_ui_config_done && !ui_surface_pending {
            let surface_state = prospective_surface_state(&app, &ui_state);
            if last_ui_surface_state.as_ref() != Some(&surface_state) {
                spawn_ui_surface_task(
                    &plugin_manager,
                    &plugin_tx,
                    surface_state,
                    app.plugin_ui.allow_lua_ui_changes,
                );
                ui_surface_pending = true;
            }
        }
        app.anim_tick = app.anim_tick.wrapping_add(1);
        // Cover orchestration
        let want_cover = app
            .current_song
            .as_ref()
            .map(cover::song_key)
            .unwrap_or_default();
        if want_cover != app.cover_key && cover_inflight < 2 {
            app.cover_key = want_cover.clone();
            app.cover_bytes = None;
            app.cover_bitmap = None;
            app.cover_palette = None;
            app.cover_protocol = None;
            app.cover_loading = !want_cover.is_empty();
            proto_inflight = None;
            if let Some(song) = app.current_song.clone() {
                if !want_cover.is_empty() {
                    cover_inflight += 1;
                    let tx = cover_tx.clone();
                    tokio::task::spawn_blocking(move || {
                        let bytes = cover::load_blocking(&song);
                        let bitmap = bytes.as_ref().and_then(|b| cover::decode_cover(b));
                        let palette = bitmap.as_ref().map(cover::palette3);
                        let _ = tx.send(cover::CoverResult {
                            key: want_cover,
                            bytes,
                            bitmap,
                            palette,
                        });
                    });
                }
            }
        }
        while let Ok(cover) = cover_rx.try_recv() {
            cover_inflight = cover_inflight.saturating_sub(1);
            if cover.key == app.cover_key {
                app.cover_bytes = cover.bytes;
                app.cover_bitmap = cover.bitmap;
                app.cover_palette = cover.palette;
                app.cover_protocol = None;
                app.cover_loading = false;
            }
        }
        if app.minimal && app.cover_bitmap.is_some() {
            let (term_w, term_h) = crossterm::terminal::size().unwrap_or((0, 0));
            // Async art build
            let cover = tui::minimal_cover_area(term_w, term_h);
            let avail = ratatui::layout::Size::new(
                cover.width.saturating_sub(2),
                cover.height.saturating_sub(2),
            );
            let (fw, fh) = cover::terminal_cell_size();
            let (cw, ch) = cover::square_cover_cells(avail.width, avail.height, fw, fh);
            let backend = app.opt_cover_backend;
            let key = (app.cover_key.clone(), backend, cw, ch, fw, fh);
            let song_changed = app.cover_proto_key.0 != app.cover_key;
            let backend_changed = app.cover_proto_key.1 != backend;
            if backend_changed {
                app.cover_protocol = None;
            }
            let throttled = !song_changed
                && !backend_changed
                && app.cover_protocol.is_some()
                && last_cover_build.elapsed() < Duration::from_millis(200);
            if cw >= 10
                && ch >= 5
                && !throttled
                && proto_inflight != Some(key.clone())
                && (app.cover_protocol.is_none() || app.cover_proto_key != key)
            {
                if let Some(bitmap) = app.cover_bitmap.clone() {
                    let tx = proto_tx.clone();
                    tokio::task::spawn_blocking(move || {
                        let protocol = cover::encode_cover(bitmap, cw, ch, fw, fh, backend)
                            .map(crate::model::CoverProtocol);
                        let _ = tx.send(ProtoResult { key, protocol });
                    });
                    proto_inflight = Some((app.cover_key.clone(), backend, cw, ch, fw, fh));
                    last_cover_build = Instant::now();
                }
            }
        }
        while let Ok(proto) = proto_rx.try_recv() {
            if proto.key.0 == app.cover_key {
                match proto.protocol {
                    Some(p) => {
                        app.cover_protocol = Some(p);
                        app.cover_proto_key = proto.key.clone();
                    }
                    None => {
                        app.cover_bitmap = None;
                        app.cover_bytes = None;
                        app.cover_palette = None;
                    }
                }
            }
            if proto_inflight.as_ref() == Some(&proto.key) {
                proto_inflight = None;
            }
        }
        let want_lyrics = app
            .current_song
            .as_ref()
            .map(cover::song_key)
            .unwrap_or_default();
        if want_lyrics != app.lyrics.key && !want_lyrics.is_empty() && lyrics_inflight < 2 {
            app.lyrics.key = want_lyrics.clone();
            app.lyrics.lines.clear();
            app.lyrics.text = None;
            app.lyrics.loading = true;
            if let Some(song) = app.current_song.clone() {
                lyrics_inflight += 1;
                let tx = lyrics_tx.clone();
                let key = want_lyrics.clone();
                let source = app.opt_lyrics_source;
                tokio::task::spawn_blocking(move || {
                    let found = crate::lyrics::fetch_lyrics(&song, source);
                    let _ = tx.send((key, found));
                });
            }
        }
        if want_lyrics.is_empty() && !app.lyrics.key.is_empty() {
            app.lyrics.key.clear();
            app.lyrics.lines.clear();
            app.lyrics.text = None;
            app.lyrics.loading = false;
        }
        while let Ok((key, found)) = lyrics_rx.try_recv() {
            lyrics_inflight = lyrics_inflight.saturating_sub(1);
            if key == app.lyrics.key {
                if let Some(lyrics) = found {
                    app.lyrics.lines = lyrics.lines;
                    app.lyrics.text = lyrics.text;
                    app.lyrics.source = lyrics.source;
                }
                app.lyrics.loading = false;
            }
        }
        if let Err(err) = terminal.draw(|frame| tui::draw(frame, &mut app)) {
            run_error = Some(err.into());
            break;
        }
        while let Ok(event) = evt_rx.try_recv() {
            let resume_seek = match &event {
                CoreEvent::Started(song) => app
                    .resume_pending
                    .as_ref()
                    .filter(|(id, _)| id == &song.id)
                    .map(|(_, pos)| *pos),
                _ => None,
            };
            let plugin_event = events::plugin_event_from_core_event(&event);
            if let Some(cmd) = events::apply_event(&mut app, event) {
                let _ = cmd_tx.send(cmd);
            }
            if let Some(pos) = resume_seek {
                if pos > 3.0 {
                    let _ = cmd_tx.send(CoreCmd::RawMpv(serde_json::json!([
                        "seek",
                        pos - 2.0,
                        "absolute"
                    ])));
                }
                app.resume_pending = None;
            }
            let ui_state = PluginUiState::from_app(&app);
            spawn_event_dispatch_task(&plugin_manager, &plugin_tx, plugin_event, ui_state);
        }
        {
            let mpris_status = match app.player_state {
                model::PlayerState::Playing => mpris::MprisPlaybackStatus::Playing,
                model::PlayerState::Paused => mpris::MprisPlaybackStatus::Paused,
                model::PlayerState::Idle | model::PlayerState::Searching => {
                    mpris::MprisPlaybackStatus::Stopped
                }
            };
            let mpris_track = match app.current_song.as_ref() {
                Some(song) => {
                    if mpris_extra_key != song.id {
                        mpris_extra_key = song.id.clone();
                        let local = if cover::local_path_for(song).is_some() {
                            let mut paths = vec![song.id.clone()];
                            if song.webpage_url != song.id {
                                paths.push(song.webpage_url.clone());
                            }
                            app.storage
                                .load_songs_by_paths(&paths)
                                .ok()
                                .and_then(|rows| {
                                    rows.into_iter().find(|row| {
                                        row.path == song.id || row.path == song.webpage_url
                                    })
                                })
                        } else {
                            None
                        };
                        mpris_extra = mpris::MprisLocalMeta::from_local(song, local.as_ref());
                        mpris_art_key.clear();
                        mpris_art_url = None;
                    }
                    if let Some(bytes) = app.cover_bytes.as_ref()
                        && mpris_art_key != app.cover_key
                        && !app.cover_key.is_empty()
                    {
                        mpris_art_key = app.cover_key.clone();
                        mpris_art_url = mpris::art_url_for_cover(&app.cover_key, bytes);
                    }
                    let lyrics_text = app.lyrics.text.clone().or_else(|| {
                        if app.lyrics.lines.is_empty() {
                            None
                        } else {
                            Some(
                                app.lyrics
                                    .lines
                                    .iter()
                                    .map(|(_, line)| line.as_str())
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                            )
                        }
                    });
                    Some(mpris::track_from_song(
                        song,
                        &mpris_extra,
                        mpris_art_url.clone(),
                        lyrics_text,
                    ))
                }
                None => {
                    mpris_extra_key.clear();
                    mpris_extra = mpris::MprisLocalMeta::default();
                    mpris_art_key.clear();
                    mpris_art_url = None;
                    None
                }
            };
            mpris_server.sync(mpris_status, mpris_track, app.playback_pos, app.volume);
            mpris_server.sync_loop_status(app.repeat_mode);
            {
                let track = app.current_song.as_ref().map(|song| discord::Track {
                    id: song.id.clone(),
                    title: song.title.clone(),
                    artist: song.uploader.clone().unwrap_or_default(),
                    url: song.webpage_url.clone(),
                    position: app.playback_pos,
                    duration: app.playback_duration,
                });
                discord.sync(discord::Presence {
                    track,
                    paused: app.player_state == model::PlayerState::Paused,
                });
            }
        }
        let has_event = match event::poll(tick_rate) {
            Ok(has) => has,
            Err(err) => {
                run_error = Some(err.into());
                break;
            }
        };
        if has_event {
            let event = match event::read() {
                Ok(event) => event,
                Err(err) => {
                    run_error = Some(err.into());
                    break;
                }
            };
            match event {
                Event::Mouse(mouse) => {
                    input::handle_mouse_event(&mut app, mouse);
                }
                Event::Key(key) => {
                    match input::handle_key_event_pre_plugin(&mut app, key, &cmd_tx) {
                        KeyPluginAction::Handled(next) => {
                            if !next {
                                crate::events::persist_session_now(&mut app);
                                break;
                            }
                        }
                        KeyPluginAction::Dispatch { labels } => {
                            let request = PendingPluginKey {
                                key,
                                labels,
                                state: PluginUiState::from_app(&app),
                            };
                            queued_plugin_keys.push_back(request);
                            start_next_plugin_key(
                                &plugin_manager,
                                &plugin_tx,
                                &mut queued_plugin_keys,
                                &mut key_hook_pending,
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }
    crate::events::persist_session_now(&mut app);
    let _ = cmd_tx.send(CoreCmd::Quit);
    terminal::restore_terminal(terminal)?;
    match run_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}
fn spawn_plugin_reload_task(
    plugin_manager: &Arc<Mutex<PluginManager>>,
    plugin_tx: &mpsc::UnboundedSender<PluginTaskResult>,
    enabled: bool,
    plugins_dir: String,
    allow_lua_ui_changes: bool,
) {
    let plugins = Arc::clone(plugin_manager);
    let tx = plugin_tx.clone();
    tokio::spawn(async move {
        let job = tokio::task::spawn_blocking(move || {
            PluginManager::load(enabled, plugins_dir.as_str(), allow_lua_ui_changes)
        });
        let swapped = match tokio::time::timeout(plugins::PLUGIN_TASK_TIMEOUT, job).await {
            Ok(Ok(next)) => {
                plugins
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .swap_from(next);
                true
            }
            _ => false,
        };
        if swapped {
            let _ = tx.send(PluginTaskResult::PluginsReloaded);
        }
    });
}
fn prospective_surface_state(app: &App, ui_state: &PluginUiState) -> PluginUiState {
    let Some(pending) = app.plugin_ui.pending_plugin_tab.clone() else {
        return ui_state.clone();
    };
    let mut next = ui_state.clone();
    next.active_tab = "options".to_owned();
    next.active_plugin_tab = Some(pending);
    next.active_custom_tab = None;
    next.active_tab_index = app
        .main_tabs
        .iter()
        .position(|tab| matches!(&tab.kind, MainTabKind::Stock(stock) if *stock == Tab::Options))
        .map(|index| index + 1)
        .unwrap_or(1);
    next
}
fn spawn_ui_config_task(
    plugin_manager: &Arc<Mutex<PluginManager>>,
    plugin_tx: &mpsc::UnboundedSender<PluginTaskResult>,
    state: PluginUiState,
) {
    let plugins = Arc::clone(plugin_manager);
    let tx = plugin_tx.clone();
    tokio::spawn(async move {
        let job = tokio::task::spawn_blocking(move || {
            plugins
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .collect_ui_config(&state)
        });
        let config = match tokio::time::timeout(plugins::PLUGIN_TASK_TIMEOUT, job).await {
            Ok(Ok(config)) => Some(config),
            _ => None,
        };
        let _ = tx.send(PluginTaskResult::UiConfig(config));
    });
}
fn spawn_ui_update_task(
    plugin_manager: &Arc<Mutex<PluginManager>>,
    plugin_tx: &mpsc::UnboundedSender<PluginTaskResult>,
    state: PluginUiState,
) {
    let plugins = Arc::clone(plugin_manager);
    let tx = plugin_tx.clone();
    tokio::spawn(async move {
        let job_state = state.clone();
        let job = tokio::task::spawn_blocking(move || {
            plugins
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .collect_ui_update(&job_state)
        });
        let layout = match tokio::time::timeout(plugins::PLUGIN_TASK_TIMEOUT, job).await {
            Ok(Ok(layout)) => Some(layout),
            _ => None,
        };
        let _ = tx.send(PluginTaskResult::UiUpdate { state, layout });
    });
}
fn spawn_ui_surface_task(
    plugin_manager: &Arc<Mutex<PluginManager>>,
    plugin_tx: &mpsc::UnboundedSender<PluginTaskResult>,
    state: PluginUiState,
    allow_lua_ui_changes: bool,
) {
    let plugins = Arc::clone(plugin_manager);
    let tx = plugin_tx.clone();
    tokio::spawn(async move {
        let job_state = state.clone();
        let job = tokio::task::spawn_blocking(move || {
            let plugins = plugins.lock().unwrap_or_else(|e| e.into_inner());
            let sections = if allow_lua_ui_changes {
                plugins.collect_ui_sections(&job_state)
            } else {
                PluginUiSections::default()
            };
            let inject = if allow_lua_ui_changes {
                plugins.collect_ui_inject(&job_state)
            } else {
                PluginUiInject::default()
            };
            (
                plugins.collect_tabs(&job_state),
                plugins.collect_ui_panels(&job_state),
                sections,
                inject,
            )
        });
        let surface = match tokio::time::timeout(plugins::PLUGIN_TASK_TIMEOUT, job).await {
            Ok(Ok(surface)) => Some(surface),
            _ => None,
        };
        let _ = tx.send(PluginTaskResult::UiSurface { state, surface });
    });
}
fn spawn_event_dispatch_task(
    plugin_manager: &Arc<Mutex<PluginManager>>,
    plugin_tx: &mpsc::UnboundedSender<PluginTaskResult>,
    event: plugins::PluginEvent,
    state: PluginUiState,
) {
    let plugins = Arc::clone(plugin_manager);
    let tx = plugin_tx.clone();
    tokio::spawn(async move {
        let job = tokio::task::spawn_blocking(move || {
            plugins
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .dispatch_event(&event, &state)
        });
        let dispatch = match tokio::time::timeout(plugins::PLUGIN_TASK_TIMEOUT, job).await {
            Ok(Ok(dispatch)) => dispatch,
            _ => PluginDispatch::default(),
        };
        let _ = tx.send(PluginTaskResult::EventDispatch(dispatch));
    });
}
fn start_next_plugin_key(
    plugin_manager: &Arc<Mutex<PluginManager>>,
    plugin_tx: &mpsc::UnboundedSender<PluginTaskResult>,
    queued_plugin_keys: &mut VecDeque<PendingPluginKey>,
    key_hook_pending: &mut bool,
) {
    if *key_hook_pending {
        return;
    }
    let Some(request) = queued_plugin_keys.pop_front() else {
        return;
    };
    *key_hook_pending = true;
    let plugins = Arc::clone(plugin_manager);
    let tx = plugin_tx.clone();
    let result_state = request.state.clone();
    tokio::spawn(async move {
        let job = tokio::task::spawn_blocking(move || {
            let plugins = plugins.lock().unwrap_or_else(|e| e.into_inner());
            dispatch_key_with_aliases(&plugins, &request.labels, &request.state)
        });
        let dispatch = match tokio::time::timeout(plugins::PLUGIN_TASK_TIMEOUT, job).await {
            Ok(Ok(dispatch)) => dispatch,
            _ => PluginDispatch::default(),
        };
        let _ = tx.send(PluginTaskResult::KeyDispatch {
            key: request.key,
            state: result_state,
            dispatch,
        });
    });
}
fn dispatch_key_with_aliases(
    plugins: &PluginManager,
    labels: &[String],
    state: &PluginUiState,
) -> PluginDispatch {
    for label in labels {
        let dispatch = plugins.dispatch_key(label.as_str(), state);
        if plugin_dispatch_has_effect(&dispatch) {
            return dispatch;
        }
    }
    PluginDispatch::default()
}
fn plugin_dispatch_has_effect(dispatch: &PluginDispatch) -> bool {
    dispatch.consume
        || dispatch.flash.is_some()
        || dispatch.flash_seconds.is_some()
        || !dispatch.core_actions.is_empty()
        || dispatch.ui.set_tab.is_some()
        || dispatch.ui.set_search_query.is_some()
        || dispatch.ui.set_album_search_query.is_some()
        || dispatch.ui.set_focus.is_some()
        || dispatch.ui.set_search_mode.is_some()
        || dispatch.ui.set_selected_result.is_some()
        || dispatch.ui.set_selected_album_result.is_some()
        || dispatch.ui.set_selected_queue.is_some()
        || dispatch.ui.set_volume.is_some()
        || dispatch.ui.set_muted.is_some()
        || dispatch.ui.set_repeat_mode.is_some()
        || dispatch.ui.set_speed.is_some()
        || dispatch.ui.set_position.is_some()
        || dispatch.ui.clear_queue.is_some()
        || dispatch.ui.shuffle_queue.is_some()
        || dispatch.ui.play_queue_index.is_some()
        || dispatch.ui.remove_queue_index.is_some()
        || layout_patch_has_effect(&dispatch.ui.layout)
}
fn layout_patch_has_effect(layout: &plugins::PluginUiLayoutPatch) -> bool {
    layout.queue_width_percent.is_some()
        || layout.visualizer_height.is_some()
        || layout.tab_bar_position.is_some()
        || layout.tabs_width.is_some()
        || layout.queue_position.is_some()
        || layout.show_search_bar.is_some()
        || layout.show_tabs.is_some()
        || layout.show_now_playing.is_some()
        || layout.show_borders.is_some()
        || layout.visualizer_style.is_some()
        || !layout.hide_sections.is_empty()
        || !layout.show_sections.is_empty()
}
struct HotReloadResult {
    config_changed: bool,
    eq_changed: bool,
    #[allow(dead_code)]
    theme_changed: bool,
    plugins_changed: bool,
    music_changed: bool,
}
struct HotReloadPaths {
    plugins_dir: String,
    music_dirs: Vec<String>,
}
// Protocol result
struct ProtoResult {
    key: (String, crate::cover::CoverBackend, u16, u16, u16, u16),
    protocol: Option<crate::model::CoverProtocol>,
}
struct HotReloadState {
    config_snapshot: PathsSnapshot,
    theme_snapshot: DirSnapshot,
    eq_snapshot: DirSnapshot,
    plugin_snapshot: DirSnapshot,
    music_dirs_snapshot: MusicDirsSnapshot,
}
impl HotReloadState {
    fn new(config: &config::Config) -> Self {
        Self {
            config_snapshot: PathsSnapshot::capture(config::config_paths()),
            theme_snapshot: DirSnapshot::capture(config_resource_dir("themes"), "json"),
            eq_snapshot: DirSnapshot::capture(config_resource_dir("eqpresets"), "json"),
            plugin_snapshot: DirSnapshot::capture(&config.general.plugins_dir, "lua"),
            music_dirs_snapshot: MusicDirsSnapshot::capture(&config.general.music_directories),
        }
    }
    fn refresh_all(&mut self) -> HotReloadResult {
        HotReloadResult {
            config_changed: self.config_snapshot.refresh(),
            theme_changed: self.theme_snapshot.refresh(),
            eq_changed: self.eq_snapshot.refresh(),
            plugins_changed: self.plugin_snapshot.refresh(),
            music_changed: self.music_dirs_snapshot.refresh(),
        }
    }
    fn update_paths(&mut self, paths: HotReloadPaths) {
        self.plugin_snapshot = DirSnapshot::capture(&paths.plugins_dir, "lua");
        self.music_dirs_snapshot = MusicDirsSnapshot::capture(&paths.music_dirs);
    }
}
fn spawn_hot_reload_task(
    config: config::Config,
    result_tx: mpsc::UnboundedSender<HotReloadResult>,
    mut paths_rx: mpsc::UnboundedReceiver<HotReloadPaths>,
) {
    tokio::spawn(async move {
        let mut state =
            match tokio::task::spawn_blocking(move || HotReloadState::new(&config)).await {
                Ok(state) => state,
                Err(_) => return,
            };
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            interval.tick().await;
            let mut latest_paths: Option<HotReloadPaths> = None;
            while let Ok(p) = paths_rx.try_recv() {
                latest_paths = Some(p);
            }
            let result = tokio::task::spawn_blocking(move || {
                if let Some(paths) = latest_paths {
                    state.update_paths(paths);
                }
                let result = state.refresh_all();
                (state, result)
            })
            .await;
            let result = match result {
                Ok(result) => result,
                Err(_) => break,
            };
            state = result.0;
            if result_tx.send(result.1).is_err() {
                break;
            }
        }
    });
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileFingerprint {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: Option<u64>,
}
impl FileFingerprint {
    fn capture(path: PathBuf) -> Self {
        let metadata = fs::metadata(&path).ok();
        Self {
            path,
            modified: metadata.as_ref().and_then(|m| m.modified().ok()),
            len: metadata.as_ref().map(|m| m.len()),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct PathsSnapshot {
    files: Vec<FileFingerprint>,
}
impl PathsSnapshot {
    fn capture(mut paths: Vec<PathBuf>) -> Self {
        paths.sort();
        paths.dedup();
        Self {
            files: paths.into_iter().map(FileFingerprint::capture).collect(),
        }
    }
    fn refresh(&mut self) -> bool {
        let next = Self::capture(self.files.iter().map(|file| file.path.clone()).collect());
        if *self != next {
            *self = next;
            true
        } else {
            false
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct DirSnapshot {
    dir: PathBuf,
    extension: String,
    files: Vec<FileFingerprint>,
}
impl DirSnapshot {
    fn capture(dir: impl AsRef<Path>, extension: &str) -> Self {
        let dir = PathBuf::from(dir.as_ref());
        let mut paths = Vec::new();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) == Some(extension) {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        Self {
            dir,
            extension: extension.to_owned(),
            files: paths.into_iter().map(FileFingerprint::capture).collect(),
        }
    }
    fn refresh(&mut self) -> bool {
        let next = Self::capture(self.dir.clone(), &self.extension.clone());
        if *self != next {
            *self = next;
            true
        } else {
            false
        }
    }
}
fn config_resource_dir(kind: &str) -> PathBuf {
    crate::paths::rs_pug_dir().join(kind)
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct MusicDirsSnapshot {
    dirs: Vec<String>,
    files: Vec<FileFingerprint>,
}
impl MusicDirsSnapshot {
    fn capture(dirs: &[String]) -> Self {
        let mut paths = Vec::new();
        for dir in dirs {
            let path_str = crate::utils::expand_tilde(dir);
            let path = Path::new(&path_str);
            if !path.exists() {
                continue;
            }
            for entry in walkdir::WalkDir::new(path)
                .follow_links(true)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                if entry.file_type().is_file() {
                    let p = entry.path();
                    if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
                        if crate::utils::AUDIO_EXTENSIONS.contains(&ext.to_lowercase().as_str()) {
                            paths.push(p.to_path_buf());
                        }
                    }
                }
            }
        }
        paths.sort();
        Self {
            dirs: dirs.to_vec(),
            files: paths.into_iter().map(FileFingerprint::capture).collect(),
        }
    }
    fn refresh(&mut self) -> bool {
        let next = Self::capture(&self.dirs.clone());
        if *self != next {
            *self = next;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_plugin_tab_yields_options_backed_surface_state() {
        let dir = tempfile::tempdir().unwrap();
        let storage = crate::storage::Storage::open_at(dir.path().join("pug.db")).unwrap();
        let mut app = App::new(storage);
        let ui_state = PluginUiState::from_app(&app);
        assert_eq!(prospective_surface_state(&app, &ui_state), ui_state);
        app.plugin_ui.pending_plugin_tab = Some("scrobbles".to_owned());
        let next = prospective_surface_state(&app, &ui_state);
        assert_eq!(next.active_plugin_tab.as_deref(), Some("scrobbles"));
        assert_eq!(next.active_tab, "options");
        assert_eq!(next.active_custom_tab, None);
        app.plugin_ui.active_tab = app.plugin_ui.pending_plugin_tab.take();
        app.active_tab = Tab::Options;
        app.plugin_ui.active_custom_tab = None;
        assert_eq!(PluginUiState::from_app(&app), next);
    }
    #[test]
    fn ipc_play_accepts_http_urls_and_existing_absolute_paths() {
        assert_eq!(
            validated_ipc_play("https://example.com/song.mp3"),
            Some("https://example.com/song.mp3".to_owned())
        );
        assert_eq!(
            validated_ipc_play("http://example.com/song.mp3"),
            Some("http://example.com/song.mp3".to_owned())
        );
        assert_eq!(validated_ipc_play("ytdl://foo"), None);
        assert_eq!(validated_ipc_play("edl://foo"), None);
        assert_eq!(validated_ipc_play("relative/path.mp3"), None);
        assert_eq!(validated_ipc_play(""), None);
        assert_eq!(
            validated_ipc_play("/nonexistent-rs-pug-test-file.mp3"),
            None
        );
    }
    #[tokio::test]
    async fn ipc_line_reader_caps_length() {
        use tokio::io::{AsyncWriteExt, BufReader};
        let big = vec![b'a'; MAX_IPC_LINE_BYTES + 1];
        let (mut write, read) = tokio::io::duplex(big.len());
        write.write_all(&big).await.unwrap();
        drop(write);
        let mut reader = BufReader::new(read);
        let mut pending = Vec::new();
        assert!(read_ipc_line(&mut reader, &mut pending).await.is_err());
    }
    #[tokio::test]
    async fn ipc_line_reader_splits_pipelined_commands() {
        use tokio::io::{AsyncWriteExt, BufReader};
        let (mut write, read) = tokio::io::duplex(64);
        write.write_all(b"TOGGLE_PAUSE\nNEXT\n").await.unwrap();
        drop(write);
        let mut reader = BufReader::new(read);
        let mut pending = Vec::new();
        assert_eq!(
            read_ipc_line(&mut reader, &mut pending).await.unwrap(),
            Some("TOGGLE_PAUSE\n".to_owned())
        );
        assert_eq!(
            read_ipc_line(&mut reader, &mut pending).await.unwrap(),
            Some("NEXT\n".to_owned())
        );
        assert_eq!(
            read_ipc_line(&mut reader, &mut pending).await.unwrap(),
            None
        );
    }
}
