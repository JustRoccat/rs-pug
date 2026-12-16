use crate::core::{CoreCmd, CoreEvent};
use crate::model::{
    App, Focus, MainTab, MainTabKind, PlayerState, RepeatMode, Tab, default_main_tabs,
};
use crate::plugins::{
    PluginCoreAction, PluginDispatch, PluginEvent, PluginLayoutConfig, PluginUiConfig,
    PluginUiLayoutPatch,
};
use crate::ui_helpers;
use tokio::sync::mpsc;
pub fn apply_event(app: &mut App, event: CoreEvent) -> Option<CoreCmd> {
    let cmd = match event {
        CoreEvent::SearchDone(songs) => {
            app.search.results = songs;
            app.search.selected_result = 0;
            app.focus = Focus::Results;
            app.set_flash(format!("Loaded {} result(s)", app.search.results.len()), 4);
            None
        }
        CoreEvent::AlbumSearchDone(songs) => {
            app.albums.results = songs;
            app.albums.selected_result = 0;
            app.albums.selected_song = 0;
            app.albums.expanding_index = None;
            app.albums.play_after_expand = false;
            app.albums.expanded.clear();
            crate::playlist::ensure_album_state(app);
            app.focus = Focus::Results;
            app.set_flash(
                format!("Loaded {} album result(s)", app.albums.results.len()),
                4,
            );
            None
        }
        CoreEvent::SearchFailed(msg) => {
            app.set_flash(msg, 6);
            None
        }
        CoreEvent::AlbumSearchFailed(msg) => {
            app.set_flash(msg, 6);
            None
        }
        CoreEvent::AlbumExpanded { index, songs } => {
            // late event from a previous search, must not overwrite the new results
            if app.albums.expanding_index != Some(index) {
                return None;
            }
            app.albums.expanding_index = None;
            let autoplay = app.albums.play_after_expand;
            app.albums.play_after_expand = false;
            if let Some(album) = app.albums.results.get_mut(index) {
                album.songs = songs;
            }
            crate::playlist::ensure_album_state(app);
            if let Some(open) = app.albums.expanded.get_mut(index) {
                *open = true;
            }
            if autoplay {
                if let Some(album) = app.albums.results.get(index) {
                    app.queue.clear();
                    for s in &album.songs {
                        app.queue.push_back(s.clone());
                    }
                }
                if let Some(first) = app.queue.front().cloned() {
                    app.selected_queue = 0;
                    app.current_queue_pos = Some(0);
                    return Some(CoreCmd::Play(first));
                }
            }
            app.set_flash("Playlist expanded", 3);
            None
        }
        CoreEvent::AlbumExpandFailed(msg) => {
            app.albums.expanding_index = None;
            app.albums.play_after_expand = false;
            app.set_flash(msg, 6);
            None
        }
        CoreEvent::Started(song) => {
            if app
                .current_queue_pos
                .is_none_or(|pos| app.queue.get(pos).is_none_or(|s| s.id != song.id))
            {
                app.current_queue_pos = app.queue.iter().position(|s| s.id == song.id);
            }
            app.current_song = Some(song.clone());
            app.lyrics.key.clear();
            app.lyrics.lines.clear();
            app.lyrics.text = None;
            app.lyrics.loading = true;
            app.player_state = PlayerState::Playing;
            app.playback_pos = 0.0;
            app.playback_duration = song.duration.unwrap_or(0.0);
            app.recently_played.retain(|s| s.id != song.id);
            app.recently_played.push_front(song.clone());
            while app.recently_played.len() > 40 {
                let _ = app.recently_played.pop_back();
            }
            let history: Vec<_> = app.recently_played.iter().cloned().collect();
            if let Err(err) = app.storage.save_recently_played(&history) {
                log::warn!("save recently played: {err}");
            }
            if crate::utils::is_local_song_id(&song.id) {
                if let Err(err) = app.storage.record_local_play(&song.id) {
                    log::warn!("record local play: {err}");
                }
            }
            persist_session(app);
            app.set_flash(format!("Now playing: {} ({})", song.title, song.id), 4);
            None
        }
        CoreEvent::YtFallback {
            old_id,
            song,
            label,
        } => {
            let pos = match app.current_queue_pos {
                Some(pos) if app.queue.get(pos).is_some_and(|s| s.id == old_id) => Some(pos),
                _ => app.queue.iter().position(|s| s.id == old_id),
            };
            if let Some(pos) = pos {
                app.queue[pos] = song.clone();
            }
            persist_session(app);
            app.set_flash(format!("YT failed, playing from {label}"), 4);
            None
        }
        CoreEvent::Paused => {
            if app.current_song.is_some() {
                app.player_state = PlayerState::Paused;
                app.set_flash("Paused", 2);
            }
            None
        }
        CoreEvent::Resumed => {
            if app.current_song.is_some() {
                app.player_state = PlayerState::Playing;
            }
            None
        }
        CoreEvent::Stopped => {
            app.player_state = PlayerState::Idle;
            app.playback_pos = 0.0;
            app.set_flash("Stopped", 2);
            None
        }
        CoreEvent::MpvRestarted => {
            app.set_flash("mpv restarted", 4);
            let bands = if app.eq.enabled {
                app.eq.bands
            } else {
                [0.0; 10]
            };
            let filter = crate::audio::build_af(bands, app.opt_audio_normalize, app.opt_fade_secs);
            Some(CoreCmd::RawMpv(serde_json::json!([
                "set_property",
                "af",
                filter
            ])))
        }
        CoreEvent::TrackFinished => {
            if app.repeat_mode == RepeatMode::One
                && let Some(song) = app.current_song.clone()
            {
                // a track dying instantly every time must not replay forever
                if app.playback_pos < 5.0 {
                    app.repeat_failures += 1;
                } else {
                    app.repeat_failures = 0;
                }
                if app.repeat_failures < 3 {
                    return Some(CoreCmd::Play(song));
                }
                app.repeat_failures = 0;
            }
            let found_pos =
                app.current_song
                    .as_ref()
                    .and_then(|current| match app.current_queue_pos {
                        Some(pos) if app.queue.get(pos).is_some_and(|s| s.id == current.id) => {
                            Some(pos)
                        }
                        _ => app.queue.iter().position(|s| s.id == current.id),
                    });
            let (next_song, next_pos) = match found_pos {
                Some(pos) => {
                    app.queue.remove(pos);
                    match app.queue.get(pos) {
                        Some(next) => (Some(next.clone()), Some(pos)),
                        None if app.repeat_mode == RepeatMode::All => (
                            app.queue.front().cloned(),
                            (!app.queue.is_empty()).then_some(0),
                        ),
                        None => (None, None),
                    }
                }
                None => (
                    app.queue.front().cloned(),
                    (!app.queue.is_empty()).then_some(0),
                ),
            };
            persist_session(app);
            if let Some(next_song) = next_song {
                app.selected_queue = next_pos.unwrap_or(0);
                app.current_queue_pos = next_pos;
                app.set_flash(format!("Autoplay next: {}", next_song.title), 3);
                Some(CoreCmd::Play(next_song))
            } else {
                app.current_song = None;
                app.current_queue_pos = None;
                app.player_state = PlayerState::Idle;
                app.playback_pos = 0.0;
                app.playback_duration = 0.0;
                app.set_flash("Queue ended", 3);
                None
            }
        }
        CoreEvent::Progress { position, duration } => {
            app.playback_pos = position;
            if position >= 5.0 {
                app.repeat_failures = 0;
            }
            app.playback_duration = duration;
            if app.last_session_save.elapsed() > std::time::Duration::from_secs(30) {
                persist_session(app);
            }
            None
        }
        CoreEvent::VolumeChanged(volume) => {
            app.volume = volume;
            persist_session(app);
            app.set_flash(format!("Volume: {volume}%"), 2);
            None
        }
        CoreEvent::MuteChanged(muted) => {
            app.muted = muted;
            persist_session(app);
            app.set_flash(if muted { "Muted" } else { "Unmuted" }, 2);
            None
        }
        CoreEvent::Error(msg) => {
            app.set_flash(msg, 6);
            None
        }
        CoreEvent::LibraryRefreshDone => {
            app.local.scanning = false;
            if let Some((window, offset, total)) =
                ui_helpers::fetch_local_window(app, app.local.selected_song)
            {
                app.local.window = window;
                app.local.offset = offset;
                app.local.total = total;
            }
            app.set_flash("Library refreshed", 3);
            None
        }
        CoreEvent::DownloadFinished(result) => {
            match result {
                Ok(msg) => app.set_flash(msg, 5),
                Err(err) => app.set_flash(format!("Download failed: {err}"), 5),
            }
            None
        }
    };
    if app.active_tab == Tab::Local {
        ui_helpers::update_local_library_window(app);
    }
    cmd
}
pub fn map_plugin_action(action: PluginCoreAction) -> Option<CoreCmd> {
    match action {
        PluginCoreAction::Search { query } => Some(CoreCmd::Search(query)),
        PluginCoreAction::SearchAlbums { query } => Some(CoreCmd::SearchAlbums(query)),
        PluginCoreAction::Seek { seconds } => Some(CoreCmd::SeekBy(seconds)),
        PluginCoreAction::SeekTo { position } => Some(CoreCmd::SeekTo(position)),
        PluginCoreAction::TogglePause => Some(CoreCmd::TogglePause),
        PluginCoreAction::Pause => Some(CoreCmd::SetPaused(true)),
        PluginCoreAction::Resume => Some(CoreCmd::SetPaused(false)),
        PluginCoreAction::Stop => Some(CoreCmd::Stop),
        PluginCoreAction::ToggleMute => Some(CoreCmd::ToggleMute),
        PluginCoreAction::SetMuted { muted } => Some(CoreCmd::SetMuted(muted)),
        PluginCoreAction::VolumeUp => Some(CoreCmd::VolumeUp),
        PluginCoreAction::VolumeDown => Some(CoreCmd::VolumeDown),
        PluginCoreAction::Next => Some(CoreCmd::Next),
        PluginCoreAction::Prev => Some(CoreCmd::Prev),
        PluginCoreAction::SetVolume { value } => Some(CoreCmd::SetVolume(value)),
        PluginCoreAction::SetSpeed { speed } => Some(CoreCmd::SetSpeed(speed)),
        PluginCoreAction::PlayUrl { url, title } => Some(CoreCmd::PlayUrl { url, title }),
        PluginCoreAction::RawMpv { command } => Some(CoreCmd::RawMpv(command)),
        // queue and repeat actions edit App directly, no CoreCmd needed
        PluginCoreAction::SpeedUp
        | PluginCoreAction::SpeedDown
        | PluginCoreAction::SpeedReset
        | PluginCoreAction::CycleRepeat
        | PluginCoreAction::SetRepeat { .. }
        | PluginCoreAction::ShuffleQueue
        | PluginCoreAction::ClearQueue
        | PluginCoreAction::RemoveQueue { .. }
        | PluginCoreAction::PlayQueueIndex { .. }
        | PluginCoreAction::Enqueue { .. }
        | PluginCoreAction::EnqueueNext { .. } => None,
    }
}
pub fn apply_plugin_dispatch(
    app: &mut App,
    cmd_tx: &mpsc::UnboundedSender<CoreCmd>,
    dispatch: PluginDispatch,
) -> bool {
    if let Some(tab) = dispatch.ui.set_tab {
        if let Some(core_tab) = parse_tab_name(&tab) {
            if core_tab == Tab::Albums && !app.albums_available() {
                return dispatch.consume;
            }
            app.active_tab = core_tab;
            app.plugin_ui.active_tab = None;
            app.plugin_ui.active_custom_tab = None;
            app.plugin_ui.pending_plugin_tab = None;
        } else if app.plugin_ui.allow_lua_ui_changes
            && app
                .main_tabs
                .iter()
                .any(|t| matches!(& t.kind, MainTabKind::Custom(id) if id == & tab))
        {
            app.plugin_ui.active_custom_tab = Some(tab);
            app.plugin_ui.active_tab = None;
            app.plugin_ui.pending_plugin_tab = None;
        } else if app.plugin_ui.tabs.iter().any(|t| t.id == tab) {
            app.plugin_ui.pending_plugin_tab = Some(tab);
        }
    }
    if let Some(query) = dispatch.ui.set_search_query {
        app.search.query = query;
    }
    if let Some(query) = dispatch.ui.set_album_search_query {
        app.albums.search_query = query;
    }
    if let Some(mode) = dispatch.ui.set_search_mode {
        app.search_mode = mode;
    }
    if let Some(focus) = dispatch.ui.set_focus {
        app.focus = parse_focus_name(&focus).unwrap_or(app.focus);
    }
    if let Some(index) = dispatch.ui.set_selected_result {
        app.search.selected_result = index.min(app.search.results.len().saturating_sub(1));
    }
    if let Some(index) = dispatch.ui.set_selected_album_result {
        app.albums.selected_result = index.min(app.albums.results.len().saturating_sub(1));
        crate::playlist::ensure_album_state(app);
    }
    if let Some(index) = dispatch.ui.set_selected_queue {
        app.selected_queue = index.min(app.queue.len().saturating_sub(1));
    }
    if let Some(value) = dispatch.ui.set_volume {
        let _ = cmd_tx.send(CoreCmd::SetVolume(value));
    }
    if let Some(muted) = dispatch.ui.set_muted {
        let _ = cmd_tx.send(CoreCmd::SetMuted(muted));
    }
    if let Some(mode) = dispatch.ui.set_repeat_mode {
        if let Some(repeat) = parse_repeat_mode(&mode) {
            app.repeat_mode = repeat;
            app.set_flash(format!("Repeat mode: {}", app.repeat_mode.label()), 2);
        } else {
            app.push_plugin_warning(format!(
                "Lua WARN [ui.set_repeat_mode]: unknown repeat mode: {mode}"
            ));
        }
    }
    if let Some(speed) = dispatch.ui.set_speed {
        crate::extras::set_speed(app, cmd_tx, speed);
    }
    if let Some(position) = dispatch.ui.set_position {
        let _ = cmd_tx.send(CoreCmd::SeekTo(position));
    }
    if dispatch.ui.clear_queue.unwrap_or(false) {
        app.queue.clear();
        app.selected_queue = 0;
        persist_session(app);
    }
    if dispatch.ui.shuffle_queue.unwrap_or(false) {
        crate::ui_helpers::shuffle_queue_keep_current(app);
        persist_session(app);
    }
    // index patches last, they need the final order
    if let Some(index) = dispatch.ui.remove_queue_index {
        if index < app.queue.len() {
            app.queue.remove(index);
            app.selected_queue = app.selected_queue.min(app.queue.len().saturating_sub(1));
            persist_session(app);
        }
    }
    if let Some(index) = dispatch.ui.play_queue_index {
        if let Some(song) = app.queue.get(index).cloned() {
            app.selected_queue = index.min(app.queue.len().saturating_sub(1));
            app.current_queue_pos = Some(index);
            let _ = cmd_tx.send(CoreCmd::Play(song));
        }
    }
    if app.plugin_ui.allow_lua_ui_changes {
        apply_layout_patch(app, dispatch.ui.layout);
    }
    if let Some(msg) = dispatch.flash {
        app.set_flash(msg, dispatch.flash_seconds.unwrap_or(4));
    }
    for action in dispatch.core_actions {
        match action {
            PluginCoreAction::SpeedUp => {
                crate::extras::nudge_speed(app, cmd_tx, 1);
            }
            PluginCoreAction::SpeedDown => {
                crate::extras::nudge_speed(app, cmd_tx, -1);
            }
            PluginCoreAction::SpeedReset => {
                crate::extras::reset_speed(app, cmd_tx);
            }
            PluginCoreAction::SetSpeed { speed } => {
                crate::extras::set_speed(app, cmd_tx, speed);
            }
            PluginCoreAction::CycleRepeat => {
                app.repeat_mode = app.repeat_mode.next();
                app.set_flash(format!("Repeat mode: {}", app.repeat_mode.label()), 2);
                persist_session(app);
            }
            PluginCoreAction::SetRepeat { mode } => {
                if let Some(repeat) = parse_repeat_mode(&mode) {
                    app.repeat_mode = repeat;
                    app.set_flash(format!("Repeat mode: {}", app.repeat_mode.label()), 2);
                    persist_session(app);
                } else {
                    app.push_plugin_warning(format!(
                        "Lua WARN [core_actions.set_repeat]: unknown repeat mode: {mode}"
                    ));
                }
            }
            PluginCoreAction::ShuffleQueue => {
                crate::ui_helpers::shuffle_queue_keep_current(app);
                persist_session(app);
            }
            PluginCoreAction::ClearQueue => {
                app.queue.clear();
                app.selected_queue = 0;
                persist_session(app);
            }
            PluginCoreAction::RemoveQueue { index } => {
                if index < app.queue.len() {
                    app.queue.remove(index);
                    app.selected_queue = app.selected_queue.min(app.queue.len().saturating_sub(1));
                    persist_session(app);
                }
            }
            PluginCoreAction::PlayQueueIndex { index } => {
                if let Some(song) = app.queue.get(index).cloned() {
                    app.selected_queue = index.min(app.queue.len().saturating_sub(1));
                    let _ = cmd_tx.send(CoreCmd::Play(song));
                }
            }
            PluginCoreAction::Enqueue { song } => {
                let was_idle = app.current_song.is_none() && app.queue.is_empty();
                app.queue.push_back(song.clone());
                app.selected_queue = app.queue.len().saturating_sub(1);
                persist_session(app);
                if was_idle {
                    let _ = cmd_tx.send(CoreCmd::Play(song));
                }
            }
            PluginCoreAction::EnqueueNext { song } => {
                crate::extras::queue_play_next(app, cmd_tx, song);
                persist_session(app);
            }
            action => {
                if let Some(cmd) = map_plugin_action(action) {
                    let _ = cmd_tx.send(cmd);
                }
            }
        }
    }
    dispatch.consume
}
pub fn plugin_event_from_core_event(event: &CoreEvent) -> PluginEvent {
    match event {
        CoreEvent::Started(song) => PluginEvent {
            kind: "started".to_owned(),
            message: Some(song.title.clone()),
            value: None,
            detail: Some("started".to_owned()),
            song: Some(song.clone()),
            position: None,
            duration: song.duration,
        },
        CoreEvent::SearchDone(items) => PluginEvent {
            kind: "search_done".to_owned(),
            message: None,
            value: Some(items.len() as f64),
            detail: Some("search_done".to_owned()),
            song: None,
            position: None,
            duration: None,
        },
        CoreEvent::AlbumSearchDone(items) => PluginEvent {
            kind: "album_search_done".to_owned(),
            message: None,
            value: Some(items.len() as f64),
            detail: Some("album_search_done".to_owned()),
            song: None,
            position: None,
            duration: None,
        },
        CoreEvent::Progress { position, duration } => PluginEvent {
            kind: "progress".to_owned(),
            message: None,
            value: Some(*position),
            detail: Some("progress".to_owned()),
            song: None,
            position: Some(*position),
            duration: Some(*duration),
        },
        CoreEvent::Paused => PluginEvent {
            kind: "event".to_owned(),
            message: None,
            value: None,
            detail: Some("paused".to_owned()),
            song: None,
            position: None,
            duration: None,
        },
        CoreEvent::Resumed => PluginEvent {
            kind: "event".to_owned(),
            message: None,
            value: None,
            detail: Some("resumed".to_owned()),
            song: None,
            position: None,
            duration: None,
        },
        CoreEvent::TrackFinished => PluginEvent {
            kind: "event".to_owned(),
            message: None,
            value: None,
            detail: Some("track_finished".to_owned()),
            song: None,
            position: None,
            duration: None,
        },
        CoreEvent::Stopped => PluginEvent {
            kind: "event".to_owned(),
            message: None,
            value: None,
            detail: Some("stopped".to_owned()),
            song: None,
            position: None,
            duration: None,
        },
        CoreEvent::VolumeChanged(volume) => PluginEvent {
            kind: "event".to_owned(),
            message: None,
            value: Some(f64::from(*volume)),
            detail: Some("volume_changed".to_owned()),
            song: None,
            position: None,
            duration: None,
        },
        CoreEvent::MuteChanged(muted) => PluginEvent {
            kind: "event".to_owned(),
            message: Some(if *muted {
                "muted".to_owned()
            } else {
                "unmuted".to_owned()
            }),
            value: Some(if *muted { 1.0 } else { 0.0 }),
            detail: Some("mute_changed".to_owned()),
            song: None,
            position: None,
            duration: None,
        },
        CoreEvent::Error(msg) => PluginEvent {
            kind: "error".to_owned(),
            message: Some(msg.clone()),
            value: None,
            detail: Some("error".to_owned()),
            song: None,
            position: None,
            duration: None,
        },
        CoreEvent::YtFallback { song, label, .. } => PluginEvent {
            kind: "event".to_owned(),
            message: Some(label.clone()),
            value: None,
            detail: Some("fallback".to_owned()),
            song: Some(song.clone()),
            position: None,
            duration: song.duration,
        },
        _ => PluginEvent {
            kind: "event".to_owned(),
            message: None,
            value: None,
            detail: Some("event".to_owned()),
            song: None,
            position: None,
            duration: None,
        },
    }
}
pub fn parse_repeat_mode(raw: &str) -> Option<RepeatMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" => Some(RepeatMode::Off),
        "one" => Some(RepeatMode::One),
        "all" => Some(RepeatMode::All),
        _ => None,
    }
}
fn persist_session(app: &mut App) {
    app.last_session_save = std::time::Instant::now();
    let session = app.session_state();
    if let Err(err) = app.storage.save_session(&session) {
        log::warn!("save session: {err}");
    }
}
pub fn persist_session_now(app: &mut App) {
    persist_session(app);
}
pub fn parse_tab_name(raw: &str) -> Option<Tab> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "discover" => Some(Tab::Discover),
        "albums" => Some(Tab::Albums),
        "library" => Some(Tab::Library),
        "options" => Some(Tab::Options),
        "local" => Some(Tab::Local),
        "lyrics" => Some(Tab::Lyrics),
        _ => None,
    }
}
pub fn parse_focus_name(raw: &str) -> Option<Focus> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "search" => Some(Focus::Search),
        "results" => Some(Focus::Results),
        "queue" => Some(Focus::Queue),
        _ => None,
    }
}
pub fn apply_ui_config(app: &mut App, config: PluginUiConfig) {
    if !app.plugin_ui.allow_lua_ui_changes {
        return;
    }
    let mut tabs = default_main_tabs();
    for id in &config.tabs.remove {
        if !tabs.iter().any(|tab| &tab.id == id) {
            app.push_plugin_warning(format!(
                "Lua WARN [on_ui_config]: unknown tab in tabs.remove: {id}"
            ));
        }
    }
    tabs.retain(|tab| !config.tabs.remove.iter().any(|id| id == &tab.id));
    for (id, rename) in &config.tabs.rename {
        if !tabs.iter().any(|tab| &tab.id == id) {
            app.push_plugin_warning(format!(
                "Lua WARN [on_ui_config]: unknown tab in tabs.rename: {id}"
            ));
            continue;
        }
        if let Some(tab) = tabs.iter_mut().find(|tab| &tab.id == id) {
            if let Some(title) = &rename.title {
                tab.title = title.to_uppercase();
            }
            if let Some(icon) = &rename.icon {
                tab.icon = icon.clone();
            }
        }
    }
    if !config.tabs.order.is_empty() {
        let mut ordered = Vec::new();
        for id in &config.tabs.order {
            if let Some(pos) = tabs.iter().position(|tab| &tab.id == id) {
                ordered.push(tabs.remove(pos));
            } else {
                app.push_plugin_warning(format!(
                    "Lua WARN [on_ui_config]: unknown tab in tabs.order: {id}"
                ));
            }
        }
        ordered.extend(tabs);
        tabs = ordered;
    }
    for custom in config.tabs.custom {
        if custom.id.trim().is_empty() {
            app.push_plugin_warning(
                "Lua WARN [on_ui_config]: custom tab without id ignored".to_owned(),
            );
            continue;
        }
        if tabs.iter().any(|tab| tab.id == custom.id) {
            app.push_plugin_warning(format!(
                "Lua WARN [on_ui_config]: duplicate custom tab id ignored: {}",
                custom.id
            ));
            continue;
        }
        let tab = MainTab {
            id: custom.id.clone(),
            title: custom.title.to_uppercase(),
            icon: custom.icon.unwrap_or_else(|| "◌".to_owned()),
            kind: MainTabKind::Custom(custom.id),
        };
        let requested = custom.position.unwrap_or(tabs.len() + 1);
        let pos = requested.saturating_sub(1).min(tabs.len());
        if requested == 0 || requested > tabs.len() + 1 {
            app.push_plugin_warning(format!(
                "Lua WARN [on_ui_config]: custom tab position clamped: {requested}"
            ));
        }
        tabs.insert(pos, tab);
    }
    app.main_tabs = tabs;
    if app.main_tabs.is_empty() {
        app.push_plugin_warning(
            "Lua WARN [on_ui_config]: all stock tabs removed; defaults restored".to_owned(),
        );
        app.main_tabs = default_main_tabs();
    }
    if !app.main_tabs.iter().any(|tab| match &tab.kind {
        MainTabKind::Stock(stock) => {
            app.plugin_ui.active_custom_tab.is_none() && *stock == app.active_tab
        }
        MainTabKind::Custom(id) => app.plugin_ui.active_custom_tab.as_ref() == Some(id),
    }) {
        activate_main_tab(app, 0);
    }
    apply_layout_config(app, config.layout);
}
pub fn apply_layout_config(app: &mut App, layout: PluginLayoutConfig) {
    if !app.plugin_ui.allow_lua_ui_changes {
        return;
    }
    apply_layout_dimensions(
        app,
        layout.queue_width_percent,
        layout.visualizer_height,
        layout.tab_bar_position.as_deref(),
        layout.tabs_width,
        layout.queue_position.as_deref(),
        "layout",
    );
    if let Some(value) = layout.show_progress_bar {
        app.ui_layout.show_progress_bar = value;
    }
    if let Some(value) = layout.show_volume_bar {
        app.ui_layout.show_volume_bar = value;
    }
    if let Some(value) = layout.show_statusbar {
        app.ui_layout.show_statusbar = value;
    }
    if let Some(value) = layout.show_keybind_hints {
        app.ui_layout.show_keybind_hints = value;
    }
    if let Some(value) = layout.show_search_bar {
        app.ui_layout.show_search_bar = value;
    }
    if let Some(value) = layout.show_tabs {
        app.ui_layout.show_tabs = value;
    }
    if let Some(value) = layout.show_now_playing {
        app.ui_layout.show_now_playing = value;
    }
    if let Some(value) = layout.show_borders {
        app.ui_layout.show_borders = value;
    }
    if let Some(value) = layout.tabs_title {
        app.ui_layout.tabs_title = Some(value);
    }
    if let Some(value) = layout.now_playing_title {
        app.ui_layout.now_playing_title = Some(value);
    }
    if let Some(value) = layout.progress_title {
        app.ui_layout.progress_title = Some(value);
    }
    if let Some(value) = layout.statusbar_title {
        app.ui_layout.statusbar_title = Some(value);
    }
    if let Some(style) = layout.visualizer_style {
        app.visualizer_style = crate::config::normalize_visualizer_style(&style);
    }
    apply_layout_hide(app, layout.hide);
    apply_custom_sections(app, layout.custom_sections);
    update_section_visibility(app, layout.hide_sections, layout.show_sections);
}
pub fn apply_layout_patch(app: &mut App, patch: PluginUiLayoutPatch) {
    if !app.plugin_ui.allow_lua_ui_changes {
        return;
    }
    apply_layout_dimensions(
        app,
        patch.queue_width_percent,
        patch.visualizer_height,
        patch.tab_bar_position.as_deref(),
        patch.tabs_width,
        patch.queue_position.as_deref(),
        "ui.layout",
    );
    if let Some(value) = patch.show_search_bar {
        app.ui_layout.show_search_bar = value;
    }
    if let Some(value) = patch.show_tabs {
        app.ui_layout.show_tabs = value;
    }
    if let Some(value) = patch.show_now_playing {
        app.ui_layout.show_now_playing = value;
    }
    if let Some(value) = patch.show_borders {
        app.ui_layout.show_borders = value;
    }
    if let Some(style) = patch.visualizer_style {
        app.visualizer_style = crate::config::normalize_visualizer_style(&style);
    }
    update_section_visibility(app, patch.hide_sections, patch.show_sections);
}
fn apply_layout_dimensions(
    app: &mut App,
    queue_width_percent: Option<u16>,
    visualizer_height: Option<u16>,
    tab_bar_position: Option<&str>,
    tabs_width: Option<u16>,
    queue_position: Option<&str>,
    source: &str,
) {
    if let Some(value) = queue_width_percent {
        let clamped = value.clamp(10, 90);
        if clamped != value {
            app.push_plugin_warning(format!(
                "Lua WARN [{source}]: queue_width_percent clamped from {value} to {clamped}"
            ));
        }
        app.ui_layout.queue_width_percent = clamped;
    }
    if let Some(value) = visualizer_height {
        let clamped = value.clamp(0, 10);
        if clamped != value {
            app.push_plugin_warning(format!(
                "Lua WARN [{source}]: visualizer_height clamped from {value} to {clamped}"
            ));
        }
        app.ui_layout.visualizer_height = clamped;
    }
    if let Some(value) = tab_bar_position {
        apply_tab_bar_position(app, value, &format!("{source}.tab_bar_position"));
    }
    if let Some(value) = tabs_width {
        apply_tabs_width(app, value, &format!("{source}.tabs_width"));
    }
    if let Some(value) = queue_position {
        apply_queue_position(app, value, &format!("{source}.queue_position"));
    }
}
fn apply_layout_hide(app: &mut App, hidden_items: Vec<String>) {
    for item in hidden_items {
        match item.as_str() {
            "visualizer" => app.ui_layout.visualizer_height = 0,
            "progress_bar" => app.ui_layout.show_progress_bar = false,
            "volume_bar" => app.ui_layout.show_volume_bar = false,
            "statusbar" => app.ui_layout.show_statusbar = false,
            "keybind_hints" => app.ui_layout.show_keybind_hints = false,
            "search_bar" => app.ui_layout.show_search_bar = false,
            "tabs" => app.ui_layout.show_tabs = false,
            "now_playing" => app.ui_layout.show_now_playing = false,
            "borders" => app.ui_layout.show_borders = false,
            _ => app.push_plugin_warning(format!(
                "Lua WARN [layout.hide]: unknown UI element: {item}"
            )),
        }
    }
}
fn apply_custom_sections(app: &mut App, sections: Vec<crate::plugins::PluginCustomSection>) {
    for section in sections {
        if section.id.trim().is_empty() {
            app.push_plugin_warning(
                "Lua WARN [layout.plugin_ui.custom_sections]: section without id ignored"
                    .to_owned(),
            );
            continue;
        }
        if !matches!(
            section.position.as_str(),
            "above_player" | "below_player" | "left" | "right" | "top" | "bottom"
        ) {
            app.push_plugin_warning(format!(
                "Lua WARN [layout.plugin_ui.custom_sections]: invalid position for {}: {}",
                section.id, section.position
            ));
            continue;
        }
        if !app
            .plugin_ui
            .custom_sections
            .iter()
            .any(|s| s.id == section.id)
        {
            app.plugin_ui.custom_sections.push(section);
        } else {
            app.push_plugin_warning(format!(
                "Lua WARN [layout.plugin_ui.custom_sections]: duplicate section id ignored: {}",
                section.id
            ));
        }
    }
}
fn apply_tab_bar_position(app: &mut App, raw: &str, source: &str) {
    match raw.trim().to_ascii_lowercase().as_str() {
        "top" | "bottom" | "left" | "right" => {
            app.ui_layout.tab_bar_position = raw.trim().to_ascii_lowercase();
        }
        other => app.push_plugin_warning(format!(
            "Lua WARN [{source}]: unknown tab_bar_position: {other}"
        )),
    }
}
fn apply_queue_position(app: &mut App, raw: &str, source: &str) {
    match raw.trim().to_ascii_lowercase().as_str() {
        "left" | "right" => {
            app.ui_layout.queue_position = raw.trim().to_ascii_lowercase();
        }
        other => app.push_plugin_warning(format!(
            "Lua WARN [{source}]: unknown queue_position: {other}"
        )),
    }
}
fn apply_tabs_width(app: &mut App, value: u16, source: &str) {
    let clamped = value.clamp(12, 40);
    if clamped != value {
        app.push_plugin_warning(format!(
            "Lua WARN [{source}]: tabs_width clamped from {value} to {clamped}"
        ));
    }
    app.ui_layout.tabs_width = clamped;
}
pub fn activate_main_tab(app: &mut App, index: usize) {
    if let Some(tab) = app.main_tabs.get(index) {
        match &tab.kind {
            MainTabKind::Stock(stock) => {
                app.active_tab = *stock;
                app.plugin_ui.active_custom_tab = None;
            }
            MainTabKind::Custom(id) => {
                app.plugin_ui.active_custom_tab = Some(id.clone());
            }
        }
        app.plugin_ui.active_tab = None;
        app.plugin_ui.pending_plugin_tab = None;
    }
}
fn update_section_visibility(app: &mut App, hide: Vec<String>, show: Vec<String>) {
    for id in hide {
        if !app
            .plugin_ui
            .hidden_sections
            .iter()
            .any(|hidden| hidden == &id)
        {
            app.plugin_ui.hidden_sections.push(id);
        }
    }
    for id in show {
        app.plugin_ui.hidden_sections.retain(|hidden| hidden != &id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Song;
    use crate::plugins::PluginUiPatch;

    fn test_song(id: &str) -> Song {
        Song {
            id: id.to_owned(),
            title: format!("title {id}"),
            webpage_url: format!("https://example.com/{id}"),
            uploader: None,
            duration: None,
            origin: None,
        }
    }

    fn test_app() -> (App, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let storage = crate::storage::Storage::open_at(dir.path().join("pug.db")).unwrap();
        (App::new(storage), dir)
    }

    #[test]
    fn core_events_keep_legacy_kind_with_detail() {
        for (event, detail) in [
            (CoreEvent::Paused, "paused"),
            (CoreEvent::Resumed, "resumed"),
            (CoreEvent::TrackFinished, "track_finished"),
            (CoreEvent::Stopped, "stopped"),
            (CoreEvent::VolumeChanged(42), "volume_changed"),
            (CoreEvent::MuteChanged(true), "mute_changed"),
        ] {
            let mapped = plugin_event_from_core_event(&event);
            assert_eq!(mapped.kind, "event");
            assert_eq!(mapped.detail.as_deref(), Some(detail));
        }
        let volume = plugin_event_from_core_event(&CoreEvent::VolumeChanged(42));
        assert_eq!(volume.value, Some(42.0));
        let muted = plugin_event_from_core_event(&CoreEvent::MuteChanged(true));
        assert_eq!(muted.value, Some(1.0));
        let progress = plugin_event_from_core_event(&CoreEvent::Progress {
            position: 12.5,
            duration: 60.0,
        });
        assert_eq!(progress.kind, "progress");
        assert_eq!(progress.detail.as_deref(), Some("progress"));
        assert_eq!(progress.position, Some(12.5));
        assert_eq!(progress.duration, Some(60.0));
        let started = plugin_event_from_core_event(&CoreEvent::Started(test_song("a")));
        assert_eq!(started.kind, "started");
        assert_eq!(started.detail.as_deref(), Some("started"));
        assert!(started.song.is_some());
    }

    #[test]
    fn search_outcomes_keep_player_state() {
        let (mut app, _dir) = test_app();
        app.current_song = Some(test_song("a"));
        app.player_state = PlayerState::Paused;
        apply_event(&mut app, CoreEvent::SearchDone(vec![test_song("b")]));
        assert_eq!(app.player_state, PlayerState::Paused);
        app.player_state = PlayerState::Playing;
        apply_event(&mut app, CoreEvent::SearchFailed("boom".to_owned()));
        assert_eq!(app.player_state, PlayerState::Playing);
        apply_event(&mut app, CoreEvent::AlbumSearchDone(vec![]));
        assert_eq!(app.player_state, PlayerState::Playing);
        apply_event(&mut app, CoreEvent::AlbumSearchFailed("boom".to_owned()));
        assert_eq!(app.player_state, PlayerState::Playing);
    }

    #[test]
    fn pause_events_set_state_instead_of_toggling() {
        let (mut app, _dir) = test_app();
        apply_event(&mut app, CoreEvent::Resumed);
        assert_eq!(app.player_state, PlayerState::Idle);
        app.current_song = Some(test_song("a"));
        app.player_state = PlayerState::Playing;
        apply_event(&mut app, CoreEvent::Paused);
        assert_eq!(app.player_state, PlayerState::Paused);
        apply_event(&mut app, CoreEvent::Paused);
        assert_eq!(app.player_state, PlayerState::Paused);
        apply_event(&mut app, CoreEvent::Resumed);
        assert_eq!(app.player_state, PlayerState::Playing);
    }

    #[test]
    fn stopped_keeps_queue_and_current_song() {
        let (mut app, _dir) = test_app();
        app.queue.push_back(test_song("a"));
        app.queue.push_back(test_song("b"));
        app.current_song = Some(test_song("a"));
        app.player_state = PlayerState::Playing;
        app.playback_pos = 42.0;
        let cmd = apply_event(&mut app, CoreEvent::Stopped);
        assert!(cmd.is_none());
        assert_eq!(app.player_state, PlayerState::Idle);
        assert_eq!(app.current_song.as_ref().map(|s| s.id.as_str()), Some("a"));
        assert_eq!(app.queue.len(), 2);
        assert_eq!(app.playback_pos, 0.0);
    }

    #[test]
    fn track_finished_removes_the_playing_duplicate_copy() {
        let (mut app, _dir) = test_app();
        app.queue.push_back(test_song("a"));
        app.queue.push_back(test_song("b"));
        app.queue.push_back(test_song("a"));
        app.current_song = Some(test_song("a"));
        app.current_queue_pos = Some(2);
        app.playback_pos = 30.0;
        let cmd = apply_event(&mut app, CoreEvent::TrackFinished);
        assert!(cmd.is_none());
        let ids: Vec<&str> = app.queue.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b"]);
        assert_eq!(app.current_queue_pos, None);
    }

    #[test]
    fn started_derives_queue_pos_when_unset() {
        let (mut app, _dir) = test_app();
        app.queue.push_back(test_song("b"));
        app.queue.push_back(test_song("a"));
        app.queue.push_back(test_song("a"));
        apply_event(&mut app, CoreEvent::Started(test_song("a")));
        assert_eq!(app.current_queue_pos, Some(1));
    }

    #[test]
    fn repeat_one_stops_replaying_instantly_failing_track() {
        let (mut app, _dir) = test_app();
        app.repeat_mode = RepeatMode::One;
        app.queue.push_back(test_song("a"));
        app.queue.push_back(test_song("b"));
        app.current_song = Some(test_song("a"));
        app.playback_pos = 0.5;
        for _ in 0..2 {
            let cmd = apply_event(&mut app, CoreEvent::TrackFinished);
            assert!(matches!(cmd, Some(CoreCmd::Play(s)) if s.id == "a"));
        }
        let cmd = apply_event(&mut app, CoreEvent::TrackFinished);
        assert!(matches!(cmd, Some(CoreCmd::Play(s)) if s.id == "b"));
        app.current_song = Some(test_song("a"));
        app.playback_pos = 0.5;
        apply_event(&mut app, CoreEvent::TrackFinished);
        apply_event(
            &mut app,
            CoreEvent::Progress {
                position: 30.0,
                duration: 60.0,
            },
        );
        app.playback_pos = 0.5;
        let cmd = apply_event(&mut app, CoreEvent::TrackFinished);
        assert!(matches!(cmd, Some(CoreCmd::Play(s)) if s.id == "a"));
    }

    #[test]
    fn dispatch_queue_actions_mutate_app() {
        let (mut app, _dir) = test_app();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        app.queue.push_back(test_song("a"));
        app.queue.push_back(test_song("b"));
        app.queue.push_back(test_song("c"));

        let dispatch = PluginDispatch {
            ui: PluginUiPatch {
                shuffle_queue: None,
                play_queue_index: Some(2),
                ..Default::default()
            },
            core_actions: vec![PluginCoreAction::RemoveQueue { index: 0 }],
            ..Default::default()
        };
        apply_plugin_dispatch(&mut app, &tx, dispatch);
        assert_eq!(app.queue.len(), 2);
        assert_eq!(app.selected_queue, 1);
        let cmd = rx.try_recv().expect("play command");
        assert!(matches!(cmd, CoreCmd::Play(_)));

        let dispatch = PluginDispatch {
            ui: PluginUiPatch {
                clear_queue: Some(true),
                ..Default::default()
            },
            ..Default::default()
        };
        apply_plugin_dispatch(&mut app, &tx, dispatch);
        assert!(app.queue.is_empty());
    }

    #[test]
    fn dispatch_player_patches_and_repeat() {
        let (mut app, _dir) = test_app();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let dispatch = PluginDispatch {
            ui: PluginUiPatch {
                set_volume: Some(33),
                set_muted: Some(true),
                set_repeat_mode: Some("one".to_owned()),
                set_speed: Some(1.5),
                set_position: Some(42.0),
                ..Default::default()
            },
            core_actions: vec![
                PluginCoreAction::Enqueue {
                    song: test_song("x"),
                },
                PluginCoreAction::Pause,
            ],
            ..Default::default()
        };
        apply_plugin_dispatch(&mut app, &tx, dispatch);
        assert_eq!(app.repeat_mode, RepeatMode::One);
        assert!((app.playback_speed - 1.5).abs() < f32::EPSILON);
        assert_eq!(app.queue.len(), 1);
        let mut seen_volume = false;
        let mut seen_muted = false;
        let mut seen_seek = false;
        let mut seen_pause = false;
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                CoreCmd::SetVolume(33) => seen_volume = true,
                CoreCmd::SetMuted(true) => seen_muted = true,
                CoreCmd::SeekTo(pos) => {
                    assert!((pos - 42.0).abs() < f64::EPSILON);
                    seen_seek = true;
                }
                CoreCmd::SetPaused(true) => seen_pause = true,
                CoreCmd::RawMpv(_) | CoreCmd::Play(_) => {}
                other => panic!("unexpected cmd: {other:?}"),
            }
        }
        assert!(seen_volume && seen_muted && seen_seek && seen_pause);
    }

    #[test]
    fn layout_config_applies_new_visibility_and_titles() {
        let (mut app, _dir) = test_app();
        app.plugin_ui.allow_lua_ui_changes = true;
        apply_layout_config(
            &mut app,
            PluginLayoutConfig {
                show_search_bar: Some(false),
                show_tabs: Some(false),
                show_now_playing: Some(false),
                show_borders: Some(false),
                tabs_title: Some("MUSIC".to_owned()),
                now_playing_title: Some("NP".to_owned()),
                progress_title: Some("PROG".to_owned()),
                statusbar_title: Some("STAT".to_owned()),
                visualizer_style: Some("wave".to_owned()),
                hide: vec!["search_bar".to_owned(), "borders".to_owned()],
                custom_sections: vec![crate::plugins::PluginCustomSection {
                    id: "topbar".to_owned(),
                    position: "top".to_owned(),
                    width: None,
                    height: Some(2),
                    title: Some("Top".to_owned()),
                    border: Some("info".to_owned()),
                    no_border: None,
                    content: None,
                }],
                ..Default::default()
            },
        );
        assert!(!app.ui_layout.show_search_bar);
        assert!(!app.ui_layout.show_tabs);
        assert!(!app.ui_layout.show_now_playing);
        assert!(!app.ui_layout.show_borders);
        assert_eq!(app.ui_layout.tabs_title.as_deref(), Some("MUSIC"));
        assert_eq!(app.visualizer_style, "wave");
        assert_eq!(app.plugin_ui.custom_sections.len(), 1);

        let (mut patched, _dir) = test_app();
        patched.plugin_ui.allow_lua_ui_changes = true;
        apply_layout_patch(
            &mut patched,
            PluginUiLayoutPatch {
                show_search_bar: Some(false),
                visualizer_style: Some("bars".to_owned()),
                ..Default::default()
            },
        );
        assert!(!patched.ui_layout.show_search_bar);
        assert_eq!(patched.visualizer_style, "bars");
    }

    #[test]
    fn map_plugin_action_covers_player_commands() {
        assert!(matches!(
            map_plugin_action(PluginCoreAction::Pause),
            Some(CoreCmd::SetPaused(true))
        ));
        assert!(matches!(
            map_plugin_action(PluginCoreAction::Resume),
            Some(CoreCmd::SetPaused(false))
        ));
        assert!(matches!(
            map_plugin_action(PluginCoreAction::Stop),
            Some(CoreCmd::Stop)
        ));
        assert!(matches!(
            map_plugin_action(PluginCoreAction::SeekTo { position: 1.0 }),
            Some(CoreCmd::SeekTo(_))
        ));
        assert!(matches!(
            map_plugin_action(PluginCoreAction::SetSpeed { speed: 1.0 }),
            Some(CoreCmd::SetSpeed(_))
        ));
        assert!(matches!(
            map_plugin_action(PluginCoreAction::SetMuted { muted: true }),
            Some(CoreCmd::SetMuted(_))
        ));
        for action in [
            PluginCoreAction::SpeedUp,
            PluginCoreAction::SpeedDown,
            PluginCoreAction::SpeedReset,
            PluginCoreAction::CycleRepeat,
            PluginCoreAction::SetRepeat {
                mode: "one".to_owned(),
            },
            PluginCoreAction::ShuffleQueue,
            PluginCoreAction::ClearQueue,
            PluginCoreAction::RemoveQueue { index: 0 },
            PluginCoreAction::PlayQueueIndex { index: 0 },
        ] {
            assert!(
                map_plugin_action(action).is_none(),
                "queue/repeat/speed-step actions apply to App directly"
            );
        }
    }

    #[test]
    fn parse_repeat_mode_accepts_case_and_rejects_unknown() {
        assert_eq!(parse_repeat_mode("off"), Some(RepeatMode::Off));
        assert_eq!(parse_repeat_mode(" ONE "), Some(RepeatMode::One));
        assert_eq!(parse_repeat_mode("All"), Some(RepeatMode::All));
        assert_eq!(parse_repeat_mode("everything"), None);
        assert_eq!(parse_repeat_mode(""), None);
    }

    #[test]
    fn layout_hide_new_names_and_unknown_warns() {
        let (mut app, _dir) = test_app();
        app.plugin_ui.allow_lua_ui_changes = true;
        apply_layout_hide(
            &mut app,
            vec![
                "search_bar".to_owned(),
                "tabs".to_owned(),
                "now_playing".to_owned(),
                "borders".to_owned(),
                "nope".to_owned(),
            ],
        );
        assert!(!app.ui_layout.show_search_bar);
        assert!(!app.ui_layout.show_tabs);
        assert!(!app.ui_layout.show_now_playing);
        assert!(!app.ui_layout.show_borders);
        assert!(
            app.plugin_ui
                .warnings
                .iter()
                .any(|w| w.contains("unknown UI element: nope"))
        );
    }

    #[test]
    fn visualizer_style_normalizes_and_rejects_unknown() {
        let (mut app, _dir) = test_app();
        app.plugin_ui.allow_lua_ui_changes = true;
        apply_layout_config(
            &mut app,
            PluginLayoutConfig {
                visualizer_style: Some("WAVE".to_owned()),
                ..Default::default()
            },
        );
        assert_eq!(app.visualizer_style, "wave");
        apply_layout_config(
            &mut app,
            PluginLayoutConfig {
                visualizer_style: Some("spin".to_owned()),
                ..Default::default()
            },
        );
        assert_eq!(app.visualizer_style, "bars");
    }

    #[test]
    fn custom_sections_top_bottom_ok_invalid_rejected() {
        let (mut app, _dir) = test_app();
        app.plugin_ui.allow_lua_ui_changes = true;
        apply_custom_sections(
            &mut app,
            vec![
                crate::plugins::PluginCustomSection {
                    id: "top".to_owned(),
                    position: "top".to_owned(),
                    width: None,
                    height: Some(1),
                    title: None,
                    border: None,
                    no_border: None,
                    content: None,
                },
                crate::plugins::PluginCustomSection {
                    id: "bottom".to_owned(),
                    position: "bottom".to_owned(),
                    width: None,
                    height: Some(1),
                    title: None,
                    border: None,
                    no_border: None,
                    content: None,
                },
                crate::plugins::PluginCustomSection {
                    id: "bad".to_owned(),
                    position: "middle".to_owned(),
                    width: None,
                    height: None,
                    title: None,
                    border: None,
                    no_border: None,
                    content: None,
                },
                crate::plugins::PluginCustomSection {
                    id: "".to_owned(),
                    position: "top".to_owned(),
                    width: None,
                    height: None,
                    title: None,
                    border: None,
                    no_border: None,
                    content: None,
                },
                crate::plugins::PluginCustomSection {
                    id: "top".to_owned(),
                    position: "top".to_owned(),
                    width: None,
                    height: None,
                    title: None,
                    border: None,
                    no_border: None,
                    content: None,
                },
            ],
        );
        let ids: Vec<_> = app
            .plugin_ui
            .custom_sections
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(ids, vec!["top", "bottom"]);
        assert_eq!(app.plugin_ui.warnings.len(), 3);
    }

    #[test]
    fn dispatch_invalid_repeat_warns_and_keeps_mode() {
        let (mut app, _dir) = test_app();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let before = app.repeat_mode;
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                ui: PluginUiPatch {
                    set_repeat_mode: Some("everything".to_owned()),
                    ..Default::default()
                },
                core_actions: vec![PluginCoreAction::SetRepeat {
                    mode: "everything".to_owned(),
                }],
                ..Default::default()
            },
        );
        assert_eq!(app.repeat_mode, before);
        assert!(
            app.plugin_ui
                .warnings
                .iter()
                .any(|w| w.contains("unknown repeat mode"))
        );
    }

    #[test]
    fn dispatch_enqueue_idle_plays_otherwise_queues() {
        let (mut app, _dir) = test_app();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                core_actions: vec![PluginCoreAction::Enqueue {
                    song: test_song("idle"),
                }],
                ..Default::default()
            },
        );
        assert_eq!(app.queue.len(), 1);
        assert!(matches!(rx.try_recv(), Ok(CoreCmd::Play(_))));

        let (mut busy, _dir) = test_app();
        busy.current_song = Some(test_song("now"));
        busy.queue.push_back(test_song("q"));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        apply_plugin_dispatch(
            &mut busy,
            &tx,
            PluginDispatch {
                core_actions: vec![PluginCoreAction::Enqueue {
                    song: test_song("later"),
                }],
                ..Default::default()
            },
        );
        assert_eq!(busy.queue.len(), 2);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn dispatch_play_and_remove_queue_index_bounds() {
        let (mut app, _dir) = test_app();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        app.queue.push_back(test_song("a"));
        app.queue.push_back(test_song("b"));
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                core_actions: vec![PluginCoreAction::PlayQueueIndex { index: 5 }],
                ..Default::default()
            },
        );
        assert!(rx.try_recv().is_err());
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                core_actions: vec![PluginCoreAction::PlayQueueIndex { index: 1 }],
                ..Default::default()
            },
        );
        assert_eq!(app.selected_queue, 1);
        assert!(matches!(rx.try_recv(), Ok(CoreCmd::Play(_))));

        let (mut app, _dir) = test_app();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        app.queue.push_back(test_song("a"));
        app.selected_queue = 0;
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                core_actions: vec![PluginCoreAction::RemoveQueue { index: 9 }],
                ..Default::default()
            },
        );
        assert_eq!(app.queue.len(), 1);
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                core_actions: vec![PluginCoreAction::RemoveQueue { index: 0 }],
                ..Default::default()
            },
        );
        assert!(app.queue.is_empty());
        assert_eq!(app.selected_queue, 0);
    }

    #[test]
    fn dispatch_shuffle_keeps_current_first_and_clears() {
        let (mut app, _dir) = test_app();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        for id in ["a", "b", "c", "d"] {
            app.queue.push_back(test_song(id));
        }
        app.current_song = Some(test_song("b"));
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                core_actions: vec![PluginCoreAction::ShuffleQueue],
                ..Default::default()
            },
        );
        assert_eq!(app.queue.len(), 4);
        assert_eq!(app.queue[0].id, "b");
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                ui: PluginUiPatch {
                    clear_queue: Some(true),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        assert!(app.queue.is_empty());
    }

    #[test]
    fn dispatch_speed_steps_and_reset_clamp() {
        let (mut app, _dir) = test_app();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        app.playback_speed = 1.0;
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                core_actions: vec![PluginCoreAction::SpeedUp],
                ..Default::default()
            },
        );
        assert!((app.playback_speed - 1.05).abs() < 0.001);
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                core_actions: vec![PluginCoreAction::SpeedDown],
                ..Default::default()
            },
        );
        assert!((app.playback_speed - 1.0).abs() < 0.001);
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                core_actions: vec![PluginCoreAction::SetSpeed { speed: 9.0 }],
                ..Default::default()
            },
        );
        assert!((app.playback_speed - 2.0).abs() < f32::EPSILON);
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                ui: PluginUiPatch {
                    set_speed: Some(0.01),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        assert!((app.playback_speed - 0.25).abs() < f32::EPSILON);
        apply_plugin_dispatch(
            &mut app,
            &tx,
            PluginDispatch {
                core_actions: vec![PluginCoreAction::SpeedReset],
                ..Default::default()
            },
        );
        assert!((app.playback_speed - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn plugin_events_carry_detail_and_payloads() {
        let song = test_song("s");
        let started = plugin_event_from_core_event(&CoreEvent::Started(song.clone()));
        assert_eq!(started.kind, "started");
        assert_eq!(started.detail.as_deref(), Some("started"));
        assert_eq!(started.song.unwrap().id, "s");
        assert_eq!(started.duration, None);

        let progress = plugin_event_from_core_event(&CoreEvent::Progress {
            position: 3.0,
            duration: 30.0,
        });
        assert_eq!(progress.detail.as_deref(), Some("progress"));
        assert_eq!(progress.position, Some(3.0));
        assert_eq!(progress.duration, Some(30.0));
        assert_eq!(progress.value, Some(3.0));

        let paused = plugin_event_from_core_event(&CoreEvent::Paused);
        assert_eq!(paused.kind, "event");
        assert_eq!(paused.detail.as_deref(), Some("paused"));

        let muted = plugin_event_from_core_event(&CoreEvent::MuteChanged(false));
        assert_eq!(muted.detail.as_deref(), Some("mute_changed"));
        assert_eq!(muted.value, Some(0.0));

        let fallback = plugin_event_from_core_event(&CoreEvent::YtFallback {
            old_id: "old".to_owned(),
            song: song.clone(),
            label: "SoundCloud".to_owned(),
        });
        assert_eq!(fallback.kind, "event");
        assert_eq!(fallback.detail.as_deref(), Some("fallback"));
        assert_eq!(fallback.song.unwrap().id, "s");
    }
}
