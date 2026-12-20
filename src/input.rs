use crate::actions;
use crate::config::{EqPreset, save_config};
use crate::core::CoreCmd;
use crate::eq;
use crate::events;
use crate::extras;
use crate::model::{
    App, Focus, LocalNavLevel, LocalTagField, LocalViewMode, MainTabKind, PlayerState, Song, Tab,
};
use crate::playlist;
use crate::ui_helpers;
use crossterm::{
    event::{
        KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    },
    terminal,
};
use tokio::sync::mpsc;
pub enum KeyPluginAction {
    Handled(bool),
    Dispatch { labels: Vec<String> },
}
pub fn handle_mouse_event(app: &mut App, mouse: MouseEvent) {
    if app.minimal {
        return;
    }
    match mouse.kind {
        MouseEventKind::ScrollDown => {
            let local_nav_len = get_local_nav_len(app);
            ui_helpers::scroll_selection(app, 3, local_nav_len)
        }
        MouseEventKind::ScrollUp => {
            let local_nav_len = get_local_nav_len(app);
            ui_helpers::scroll_selection(app, -3, local_nav_len)
        }
        MouseEventKind::Down(MouseButton::Left) => {
            if let Some(tab_idx) = tab_index_from_mouse(app, mouse) {
                activate_tab_by_render_index(app, tab_idx);
            }
        }
        _ => {}
    }
}
fn format_key(key: KeyEvent) -> String {
    let mut s = String::new();
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        s.push_str("C-");
    }
    if key.modifiers.contains(KeyModifiers::ALT) {
        s.push_str("M-");
    }
    if key.modifiers.contains(KeyModifiers::SHIFT) {
        s.push_str("S-");
    }
    match key.code {
        KeyCode::Char(' ') => s.push_str("Space"),
        KeyCode::Char(c) => s.push(c),
        KeyCode::Enter => s.push_str("Enter"),
        KeyCode::Esc => s.push_str("Esc"),
        KeyCode::Tab => s.push_str("Tab"),
        KeyCode::Up => s.push_str("Up"),
        KeyCode::Down => s.push_str("Down"),
        KeyCode::Left => s.push_str("Left"),
        KeyCode::Right => s.push_str("Right"),
        KeyCode::Backspace => s.push_str("Backspace"),
        KeyCode::Delete => s.push_str("Delete"),
        KeyCode::Home => s.push_str("Home"),
        KeyCode::End => s.push_str("End"),
        KeyCode::PageUp => s.push_str("PageUp"),
        KeyCode::PageDown => s.push_str("PageDown"),
        KeyCode::F(n) => s.push_str(&format!("F{}", n)),
        _ => s.push_str("Unknown"),
    }
    s
}
pub fn handle_key_event_pre_plugin(
    app: &mut App,
    key: KeyEvent,
    cmd_tx: &mpsc::UnboundedSender<CoreCmd>,
) -> KeyPluginAction {
    if key.kind != KeyEventKind::Press {
        return KeyPluginAction::Handled(true);
    }
    if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
        return KeyPluginAction::Handled(false);
    }
    if app.local.tag_editor_open {
        match key.code {
            KeyCode::Esc => {
                app.local.tag_editor_open = false;
                app.local.tag_editor_song = None;
            }
            KeyCode::Tab => cycle_tag_field(app),
            KeyCode::Backspace => {
                app.local.tag_edit_buffer.pop();
            }
            KeyCode::Enter => save_tag_field_or_close(app),
            KeyCode::Char(c) => app.local.tag_edit_buffer.push(c),
            _ => {}
        }
        return KeyPluginAction::Handled(true);
    }
    if app.opt_editing {
        if let KeyCode::Char(c) = key.code {
            app.opt_edit_buffer.push(c);
            return KeyPluginAction::Handled(true);
        } else if key.code == KeyCode::Backspace {
            app.opt_edit_buffer.pop();
            return KeyPluginAction::Handled(true);
        } else if key.code == KeyCode::Enter {
        } else {
            return KeyPluginAction::Handled(true);
        }
    }
    if app.playlists.context_open {
        match key.code {
            KeyCode::Esc => app.playlists.context_open = false,
            KeyCode::Char('j') | KeyCode::Down => {
                app.playlists.context_index =
                    (app.playlists.context_index + 1).min(context_menu_len(app).saturating_sub(1));
            }
            KeyCode::Char('k') | KeyCode::Up => {
                app.playlists.context_index = app.playlists.context_index.saturating_sub(1);
            }
            KeyCode::Enter => {
                let idx = app.playlists.context_index;
                playlist::execute_context_action(app, idx, cmd_tx);
                playlist::ensure_playlist_state(app);
                app.playlists.context_open = false;
            }
            _ => {}
        }
        return KeyPluginAction::Handled(true);
    }
    if app.playlists.confirm_delete {
        match key.code {
            KeyCode::Char('y') | KeyCode::Enter => {
                if app.playlists.selected_playlist < app.playlists.playlists.len() {
                    let deleted = app
                        .playlists
                        .playlists
                        .remove(app.playlists.selected_playlist);
                    if app.playlists.selected_playlist < app.playlists.expanded.len() {
                        app.playlists
                            .expanded
                            .remove(app.playlists.selected_playlist);
                    }
                    app.playlists.selected_playlist = app
                        .playlists
                        .selected_playlist
                        .min(app.playlists.playlists.len().saturating_sub(1));
                    playlist::save_playlists(app);
                    app.set_flash(format!("Deleted {}", deleted.name), 3);
                    playlist::ensure_playlist_state(app);
                }
                app.playlists.confirm_delete = false;
            }
            KeyCode::Char('n') | KeyCode::Esc => {
                app.playlists.confirm_delete = false;
                app.set_flash("Delete canceled", 2);
            }
            _ => {}
        }
        return KeyPluginAction::Handled(true);
    }
    if app.help_open {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') => {
                app.help_open = false;
            }
            _ => {}
        }
        return KeyPluginAction::Handled(true);
    }
    if app.palette_open {
        match key.code {
            KeyCode::Esc => {
                app.palette_open = false;
                app.palette_query.clear();
            }
            KeyCode::Up => {
                app.palette_selected = app.palette_selected.saturating_sub(1);
            }
            KeyCode::Down => {
                let len = actions::filter_commands(&app.palette_query).len();
                app.palette_selected = (app.palette_selected + 1).min(len.saturating_sub(1));
            }
            KeyCode::Backspace => {
                app.palette_query.pop();
                app.palette_selected = 0;
            }
            KeyCode::Enter => {
                let matches = actions::filter_commands(&app.palette_query);
                if let Some(cmd) = matches.get(app.palette_selected) {
                    let action = cmd.action;
                    app.palette_open = false;
                    app.palette_query.clear();
                    app.palette_selected = 0;
                    if !actions::dispatch(app, cmd_tx, action) {
                        return KeyPluginAction::Handled(false);
                    }
                }
            }
            KeyCode::Char(c) => {
                app.palette_query.push(c);
                app.palette_selected = 0;
            }
            _ => {}
        }
        return KeyPluginAction::Handled(true);
    }
    if app.search_mode {
        match key.code {
            KeyCode::Esc => app.search_mode = false,
            KeyCode::Enter => {
                let q = if app.active_tab == Tab::Albums {
                    app.albums.search_query.trim().to_owned()
                } else {
                    app.search.query.trim().to_owned()
                };
                if !q.is_empty() && !matches!(app.active_tab, Tab::Local | Tab::Lyrics) {
                    app.player_state = PlayerState::Searching;
                    let _ = if app.active_tab == Tab::Albums {
                        cmd_tx.send(CoreCmd::SearchAlbums(q))
                    } else {
                        cmd_tx.send(CoreCmd::Search(q))
                    };
                }
                app.search_mode = false;
                if app.active_tab == Tab::Local {
                    if let Some((window, offset, total)) =
                        ui_helpers::fetch_local_window(app, app.local.selected_song)
                    {
                        app.local.window = window;
                        app.local.offset = offset;
                        app.local.total = total;
                    }
                }
            }
            KeyCode::Backspace => {
                if app.active_tab == Tab::Albums {
                    app.albums.search_query.pop();
                } else {
                    app.search.query.pop();
                }
                if app.active_tab == Tab::Local {
                    ui_helpers::refresh_local_visible_window(app);
                }
            }
            KeyCode::Char(c) => {
                if app.active_tab == Tab::Albums {
                    app.albums.search_query.push(c);
                } else {
                    app.search.query.push(c);
                }
                if app.active_tab == Tab::Local {
                    ui_helpers::refresh_local_visible_window(app);
                }
            }
            _ => {}
        }
        return KeyPluginAction::Handled(true);
    }
    KeyPluginAction::Dispatch {
        labels: ui_helpers::describe_key_event_labels(&key.code, key.modifiers),
    }
}
pub fn handle_native_key_event(
    app: &mut App,
    key: KeyEvent,
    cmd_tx: &mpsc::UnboundedSender<CoreCmd>,
) -> bool {
    let is_core_options =
        |app: &App| app.active_tab == Tab::Options && app.plugin_ui.active_tab.is_none();
    const KEY_SEQUENCE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(1500);
    if !app.key_sequence.is_empty() {
        if let Some(started) = app.key_sequence_started {
            if started.elapsed() > KEY_SEQUENCE_TIMEOUT {
                app.key_sequence.clear();
                app.key_sequence_started = None;
            }
        }
    }
    let key_str = format_key(key);
    if app.key_sequence.is_empty() {
        app.key_sequence = key_str.clone();
        app.key_sequence_started = Some(std::time::Instant::now());
    } else {
        app.key_sequence.push(' ');
        app.key_sequence.push_str(&key_str);
    }
    let seq = app.key_sequence.clone();
    let clear_sequence = |app: &mut App| {
        app.key_sequence.clear();
        app.key_sequence_started = None;
    };
    // Shift+Z toggle
    let minimal_configured = app.key_minimal_toggle.clone();
    let is_minimal_toggle = seq.eq_ignore_ascii_case(&minimal_configured)
        || (seq == "Z" && minimal_configured.eq_ignore_ascii_case("S-Z"));
    if is_minimal_toggle {
        clear_sequence(app);
        app.toggle_minimal();
        return true;
    }
    if seq == app.key_next {
        clear_sequence(app);
        if app.queue.len() > 1 {
            if let Some(song) = app.queue.pop_front() {
                app.queue.push_back(song);
            }
            if let Some(next_song) = app.queue.front().cloned() {
                let _ = cmd_tx.send(CoreCmd::Play(next_song));
            }
        } else {
            let _ = cmd_tx.send(CoreCmd::Next);
        }
        return true;
    } else if seq == app.key_prev {
        clear_sequence(app);
        if app.queue.len() > 1 {
            if let Some(song) = app.queue.pop_back() {
                app.queue.push_front(song);
            }
            if let Some(song) = app.queue.front().cloned() {
                let _ = cmd_tx.send(CoreCmd::Play(song));
            }
        } else {
            let _ = cmd_tx.send(CoreCmd::Prev);
        }
        return true;
    } else if seq == app.key_mute {
        clear_sequence(app);
        let _ = cmd_tx.send(CoreCmd::ToggleMute);
        return true;
    } else if seq == app.key_repeat {
        clear_sequence(app);
        app.repeat_mode = app.repeat_mode.next();
        app.set_flash(format!("Repeat mode: {}", app.repeat_mode.label()), 2);
        return true;
    } else if seq == app.key_shuffle {
        clear_sequence(app);
        ui_helpers::shuffle_queue_keep_current(app);
        return true;
    } else if seq == app.key_seek_back {
        clear_sequence(app);
        let _ = cmd_tx.send(CoreCmd::SeekBy(-10));
        return true;
    } else if seq == app.key_seek_forward {
        clear_sequence(app);
        let _ = cmd_tx.send(CoreCmd::SeekBy(10));
        return true;
    } else if seq == app.key_fft_toggle {
        clear_sequence(app);
        app.toggle_visualizer_source();
        return true;
    }
    let is_prefix = |s: &str, p: &str| s.starts_with(p) && s.len() > p.len();
    let is_minimal_prefix = {
        let s = minimal_configured.to_ascii_lowercase();
        let p = seq.to_ascii_lowercase();
        s.starts_with(&p) && s.len() > p.len()
    };
    if is_prefix(&app.key_next, &seq)
        || is_prefix(&app.key_prev, &seq)
        || is_prefix(&app.key_mute, &seq)
        || is_prefix(&app.key_repeat, &seq)
        || is_prefix(&app.key_shuffle, &seq)
        || is_prefix(&app.key_seek_back, &seq)
        || is_prefix(&app.key_seek_forward, &seq)
        || is_prefix(&app.key_fft_toggle, &seq)
        || is_minimal_prefix
    {
        return true;
    }
    app.key_sequence.clear();
    app.key_sequence_started = None;
    // Minimal keys
    if app.minimal {
        match key.code {
            KeyCode::Esc => {
                app.toggle_minimal();
            }
            KeyCode::Char(' ') => {
                let _ = cmd_tx.send(CoreCmd::TogglePause);
            }
            KeyCode::Char('q') | KeyCode::Char('Q') => {
                return false;
            }
            KeyCode::Char(':') => {
                app.palette_open = true;
                app.palette_query.clear();
                app.palette_selected = 0;
            }
            KeyCode::Char('?') => {
                app.help_open = true;
            }
            KeyCode::Char('9') => {
                let _ = cmd_tx.send(CoreCmd::VolumeDown);
            }
            KeyCode::Char('0') => {
                let _ = cmd_tx.send(CoreCmd::VolumeUp);
            }
            KeyCode::Left => {
                let _ = cmd_tx.send(CoreCmd::SeekBy(-10));
            }
            KeyCode::Right => {
                let _ = cmd_tx.send(CoreCmd::SeekBy(10));
            }
            _ => {}
        }
        return true;
    }
    match key.code {
        KeyCode::Char(c @ '1'..='8') => {
            activate_numbered_tab(app, c);
        }
        KeyCode::Char('9') => {
            let _ = cmd_tx.send(CoreCmd::VolumeDown);
        }
        KeyCode::Char('0') => {
            let _ = cmd_tx.send(CoreCmd::VolumeUp);
        }
        KeyCode::Char('a') if app.active_tab == Tab::Library => {
            let name = playlist::fresh_playlist_name(app);
            playlist::create_empty_playlist(app, &name);
            playlist::save_playlists(app);
            app.set_flash(format!("Created {name}"), 3);
            playlist::ensure_playlist_state(app);
        }
        KeyCode::Char('x')
            if app.active_tab == Tab::Library
                && app.playlists.selected_playlist < app.playlists.playlists.len() =>
        {
            app.playlists.confirm_delete = true;
            app.playlists.delete_name = app.playlists.playlists[app.playlists.selected_playlist]
                .name
                .clone();
        }
        KeyCode::Char('e') if app.active_tab == Tab::Library => {
            if let Some(open) = app
                .playlists
                .expanded
                .get_mut(app.playlists.selected_playlist)
            {
                *open = !*open;
            }
        }
        KeyCode::Char('e') if app.active_tab == Tab::Albums => {
            if request_album_expand(app, cmd_tx, false) {
                return true;
            }
            if let Some(open) = app.albums.expanded.get_mut(app.albums.selected_result) {
                *open = !*open;
            }
        }
        KeyCode::Char('c') => {
            let can_open = if app.active_tab == Tab::Library && app.focus == Focus::Results {
                true
            } else {
                app.selected_song_for_context().is_some()
            };
            if can_open {
                app.playlists.context_open = true;
                app.playlists.context_index = 0;
            }
        }
        KeyCode::Char('w') if app.focus == Focus::Results => {
            if let Some(song) = app.selected_song_for_context() {
                extras::queue_play_next(app, cmd_tx, song);
            }
        }
        KeyCode::Char('J') if app.focus == Focus::Queue => {
            extras::move_queue_item(app, 1);
        }
        KeyCode::Char('K') if app.focus == Focus::Queue => {
            extras::move_queue_item(app, -1);
        }
        KeyCode::Char('S') if app.focus == Focus::Queue => {
            extras::save_queue_as_playlist(app);
        }
        KeyCode::Char('?') => {
            app.help_open = true;
        }
        KeyCode::Char(':') => {
            app.palette_open = true;
            app.palette_query.clear();
            app.palette_selected = 0;
        }
        KeyCode::Char('/') => {
            if !matches!(app.active_tab, Tab::Discover | Tab::Albums | Tab::Local) {
                return true;
            }
            app.search_mode = true;
            app.focus = Focus::Search;
        }
        KeyCode::Esc
            if app.focus == Focus::Results
                && !app.multi_select.is_empty()
                && (app.active_tab == Tab::Discover
                    || (app.active_tab == Tab::Local
                        && app.local.view_mode == LocalViewMode::Flat)) =>
        {
            app.multi_select.clear();
            app.set_flash("Selection cleared", 2);
        }
        KeyCode::Backspace | KeyCode::Esc
            if app.active_tab == Tab::Local
                && app.local.view_mode == LocalViewMode::Organized
                && app.focus == Focus::Results =>
        {
            local_nav_back(app);
        }
        KeyCode::Char('v') if app.active_tab == Tab::Local => {
            app.local.view_mode = match app.local.view_mode {
                LocalViewMode::Flat => LocalViewMode::Organized,
                LocalViewMode::Organized => LocalViewMode::Flat,
            };
            app.set_flash(
                format!(
                    "View mode: {}",
                    match app.local.view_mode {
                        LocalViewMode::Flat => "Flat",
                        LocalViewMode::Organized => "Organized",
                    }
                ),
                2,
            );
        }
        KeyCode::Char('s') if app.active_tab == Tab::Local => {
            app.local.sort_mode = app.local.sort_mode.next();
            ui_helpers::refresh_local_visible_window(app);
            app.set_flash(format!("Local sort: {}", app.local.sort_mode.label()), 2);
        }
        KeyCode::Char('f')
            if app.active_tab == Tab::Local && key.modifiers.contains(KeyModifiers::CONTROL) =>
        {
            clear_local_filters(app);
        }
        KeyCode::Char('F') if app.active_tab == Tab::Local => {
            clear_local_filters(app);
        }
        KeyCode::Char('g') if app.active_tab == Tab::Local => set_filter_from_selected(app, 'g'),
        KeyCode::Char('a') if app.active_tab == Tab::Local => set_filter_from_selected(app, 'a'),
        KeyCode::Char('b')
            if app.active_tab == Tab::Local && app.local.view_mode == LocalViewMode::Organized =>
        {
            set_filter_from_selected(app, 'b')
        }
        KeyCode::Char('e')
            if app.active_tab == Tab::Local && app.local.view_mode == LocalViewMode::Flat =>
        {
            open_tag_editor(app)
        }
        KeyCode::Char('f') if is_core_options(app) && app.options_index == 8 => {
            app.opt_editing = true;
            app.opt_edit_buffer = "New Preset".to_string();
            app.set_flash("Editing EQ Preset Name... (Enter to save)", 3);
        }
        KeyCode::Char('j') | KeyCode::Down => match app.focus {
            Focus::Results => {
                if is_core_options(app) {
                    app.options_index = (app.options_index + 1).min(ui_helpers::MAX_OPTIONS_INDEX);
                } else if app.active_tab == Tab::Library {
                    if !app.playlists.playlists.is_empty() {
                        app.playlists.selected_playlist = (app.playlists.selected_playlist + 1)
                            .min(app.playlists.playlists.len().saturating_sub(1));
                        app.playlists.selected_song = 0;
                        playlist::ensure_playlist_state(app);
                    }
                } else if app.active_tab == Tab::Albums {
                    if !app.albums.results.is_empty() {
                        app.albums.selected_result = (app.albums.selected_result + 1)
                            .min(app.albums.results.len().saturating_sub(1));
                        app.albums.selected_song = 0;
                        playlist::ensure_album_state(app);
                    }
                } else if app.active_tab == Tab::Local {
                    if app.local.view_mode == LocalViewMode::Flat {
                        if app.local.total > 0 {
                            app.local.selected_song = (app.local.selected_song + 1)
                                .min(app.local.total.saturating_sub(1));
                        }
                    } else {
                        let local_nav_len = get_local_nav_len(app);
                        if local_nav_len > 0 {
                            app.local.selected_nav_idx = (app.local.selected_nav_idx + 1)
                                .min(local_nav_len.saturating_sub(1));
                        }
                    }
                } else if app.active_tab == Tab::Lyrics {
                } else if !app.search.results.is_empty() {
                    app.search.selected_result = (app.search.selected_result + 1)
                        .min(app.search.results.len().saturating_sub(1));
                }
            }
            Focus::Queue => {
                if app.active_tab == Tab::Library {
                    if let Some(playlist) =
                        app.playlists.playlists.get(app.playlists.selected_playlist)
                    {
                        if !playlist.songs.is_empty() {
                            app.playlists.selected_song = (app.playlists.selected_song + 1)
                                .min(playlist.songs.len().saturating_sub(1));
                            playlist::ensure_playlist_state(app);
                        }
                    }
                } else if app.active_tab == Tab::Albums {
                    if let Some(album) = app.albums.results.get(app.albums.selected_result) {
                        if !album.songs.is_empty() {
                            app.albums.selected_song = (app.albums.selected_song + 1)
                                .min(album.songs.len().saturating_sub(1));
                            playlist::ensure_album_state(app);
                        }
                    }
                } else if !app.queue.is_empty() {
                    app.selected_queue =
                        (app.selected_queue + 1).min(app.queue.len().saturating_sub(1));
                }
            }
            Focus::Search => app.focus = Focus::Results,
        },
        KeyCode::Char('k') | KeyCode::Up => match app.focus {
            Focus::Results => {
                if is_core_options(app) {
                    app.options_index = app.options_index.saturating_sub(1);
                } else if app.active_tab == Tab::Library {
                    app.playlists.selected_playlist =
                        app.playlists.selected_playlist.saturating_sub(1);
                    app.playlists.selected_song = 0;
                    playlist::ensure_playlist_state(app);
                } else if app.active_tab == Tab::Albums {
                    app.albums.selected_result = app.albums.selected_result.saturating_sub(1);
                    app.albums.selected_song = 0;
                    playlist::ensure_album_state(app);
                } else if app.active_tab == Tab::Local {
                    if app.local.view_mode == LocalViewMode::Flat {
                        app.local.selected_song = app.local.selected_song.saturating_sub(1);
                    } else {
                        app.local.selected_nav_idx = app.local.selected_nav_idx.saturating_sub(1);
                    }
                } else if app.active_tab == Tab::Lyrics {
                } else {
                    app.search.selected_result = app.search.selected_result.saturating_sub(1);
                }
            }
            Focus::Queue => {
                if app.active_tab == Tab::Library {
                    app.playlists.selected_song = app.playlists.selected_song.saturating_sub(1);
                    playlist::ensure_playlist_state(app);
                } else if app.active_tab == Tab::Albums {
                    app.albums.selected_song = app.albums.selected_song.saturating_sub(1);
                    playlist::ensure_album_state(app);
                } else {
                    app.selected_queue = app.selected_queue.saturating_sub(1);
                }
            }
            Focus::Search => app.focus = Focus::Results,
        },
        KeyCode::PageDown => {
            let local_nav_len = get_local_nav_len(app);
            ui_helpers::scroll_selection(app, 10, local_nav_len)
        }
        KeyCode::PageUp => {
            let local_nav_len = get_local_nav_len(app);
            ui_helpers::scroll_selection(app, -10, local_nav_len)
        }
        KeyCode::Tab => {
            if is_core_options(app) {
                return true;
            }
            app.focus = match app.focus {
                Focus::Search | Focus::Results => Focus::Queue,
                Focus::Queue => Focus::Results,
            };
            if app.active_tab == Tab::Albums && app.focus == Focus::Queue {
                request_album_expand(app, cmd_tx, false);
            }
        }
        KeyCode::Enter => {
            if is_core_options(app) {
                if app.options_index == 3 {
                    if app.opt_editing {
                        let new_dir = app.opt_edit_buffer.clone();
                        app.opt_music_dirs = vec![new_dir];
                        save_config(&app.build_config());
                        app.opt_editing = false;
                        app.set_flash("Music directory updated", 3);
                    } else {
                        app.opt_editing = true;
                        app.opt_edit_buffer =
                            app.opt_music_dirs.first().cloned().unwrap_or_default();
                        app.set_flash("Editing Music Directory... (Enter to save)", 3);
                    }
                } else if app.options_index == ui_helpers::DOWNLOAD_DIR_OPTIONS_INDEX {
                    if app.opt_editing {
                        let trimmed = app.opt_edit_buffer.trim().to_owned();
                        app.opt_download_dir = if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed)
                        };
                        save_config(&app.build_config());
                        app.opt_editing = false;
                        app.set_flash("Download directory updated", 3);
                    } else {
                        app.opt_editing = true;
                        app.opt_edit_buffer = app.opt_download_dir.clone().unwrap_or_default();
                        app.set_flash(
                            "Editing Download Directory... (empty clears it, Enter to save)",
                            3,
                        );
                    }
                } else if app.options_index == ui_helpers::DOWNLOAD_FORMAT_OPTIONS_INDEX {
                    app.opt_download_format =
                        crate::config::cycle_download_format(&app.opt_download_format, 1);
                    save_config(&app.build_config());
                    app.set_flash(format!("Download format: {}", app.opt_download_format), 2);
                } else if app.options_index == 8 && app.opt_editing {
                    let name = app.opt_edit_buffer.clone();
                    let preset = EqPreset {
                        name: name.clone(),
                        bands: app.eq.bands,
                    };
                    if let Err(e) = crate::config::save_eq_preset(&preset) {
                        app.set_flash(format!("Error saving preset: {e}"), 4);
                    } else {
                        app.eq.custom_presets.push(preset);
                        app.set_flash(format!("Saved preset: {name}"), 3);
                    }
                    app.opt_editing = false;
                } else if app.options_index == 4 {
                    if let Some(current) = app.current_song.clone() {
                        app.player_state = PlayerState::Searching;
                        app.set_flash("Smart Queue: searching similar song...", 3);
                        let _ = cmd_tx.send(CoreCmd::SmartQueue(current));
                    } else {
                        app.set_flash("Smart Queue needs a currently playing song", 3);
                    }
                } else if app.options_index == 7 {
                    app.eq.enabled = !app.eq.enabled;
                    eq::send_audio_update(app, cmd_tx);
                    app.set_flash(
                        if app.eq.enabled {
                            "Equalizer ON"
                        } else {
                            "Equalizer OFF"
                        },
                        2,
                    );
                } else if app.options_index == 8 {
                    eq::cycle_eq_preset(app, cmd_tx, 1);
                } else if app.options_index == ui_helpers::SPEED_OPTIONS_INDEX {
                    extras::reset_speed(app, cmd_tx);
                } else if app.options_index == ui_helpers::IMAGE_BG_OPTIONS_INDEX {
                    toggle_image_background(app);
                } else if app.options_index == ui_helpers::COVER_BACKEND_OPTIONS_INDEX {
                    cycle_cover_backend(app, 1);
                } else if app.options_index == ui_helpers::ICONS_OPTIONS_INDEX {
                    toggle_icons(app);
                } else if app.options_index == ui_helpers::NORMALIZE_OPTIONS_INDEX {
                    app.opt_audio_normalize = !app.opt_audio_normalize;
                    eq::send_audio_update(app, cmd_tx);
                    save_config(&app.build_config());
                    app.set_flash(
                        format!(
                            "Normalize: {}",
                            if app.opt_audio_normalize { "ON" } else { "OFF" }
                        ),
                        2,
                    );
                } else if app.options_index == ui_helpers::REPLAYGAIN_OPTIONS_INDEX {
                    app.opt_replaygain_mode =
                        crate::config::cycle_replaygain(&app.opt_replaygain_mode, 1);
                    save_config(&app.build_config());
                    app.set_flash(format!("Replaygain: {}", app.opt_replaygain_mode), 3);
                } else if app.options_index == ui_helpers::GAPLESS_OPTIONS_INDEX {
                    app.opt_gapless = !app.opt_gapless;
                    save_config(&app.build_config());
                    app.set_flash(
                        format!("Gapless: {}", if app.opt_gapless { "ON" } else { "OFF" }),
                        2,
                    );
                } else if app.options_index == ui_helpers::FADE_OPTIONS_INDEX {
                    app.opt_fade_secs = (app.opt_fade_secs + 1).min(10);
                    eq::send_audio_update(app, cmd_tx);
                    save_config(&app.build_config());
                } else if app.options_index == ui_helpers::LYRICS_SOURCE_OPTIONS_INDEX {
                    cycle_lyrics_source(app);
                } else if app.options_index == ui_helpers::UI_EFFECTS_OPTIONS_INDEX {
                    app.opt_ui_effects = !app.opt_ui_effects;
                    save_config(&app.build_config());
                    app.set_flash(
                        format!(
                            "UI effects: {}",
                            if app.opt_ui_effects { "ON" } else { "OFF" }
                        ),
                        2,
                    );
                } else if app.options_index == ui_helpers::MINIMAL_VISUALIZER_OPTIONS_INDEX {
                    app.opt_minimal_visualizer = !app.opt_minimal_visualizer;
                    save_config(&app.build_config());
                    app.set_flash(
                        format!(
                            "Minimal visualizer: {}",
                            if app.opt_minimal_visualizer {
                                "ON"
                            } else {
                                "OFF"
                            }
                        ),
                        2,
                    );
                } else if app.options_index == ui_helpers::VISUALIZER_SOURCE_OPTIONS_INDEX {
                    app.toggle_visualizer_source();
                    save_config(&app.build_config());
                } else if app.options_index == ui_helpers::VISUALIZER_STYLE_OPTIONS_INDEX {
                    app.cycle_visualizer_style(1);
                    save_config(&app.build_config());
                }
                return true;
            }
            match app.focus {
                Focus::Results
                    if app.active_tab == Tab::Discover && !app.multi_select.is_empty() =>
                {
                    extras::bulk_queue_marked_discover(app, cmd_tx);
                }
                Focus::Results if app.active_tab == Tab::Discover => {
                    if let Some(song) = app.current_selection().cloned() {
                        let pos = extras::insert_after_current(app, song.clone());
                        app.selected_queue = pos;
                        app.current_queue_pos = Some(pos);
                        let _ = cmd_tx.send(CoreCmd::Play(song));
                    }
                }
                Focus::Results if app.active_tab == Tab::Albums => {
                    if request_album_expand(app, cmd_tx, true) {
                        return true;
                    }
                    if let Some(album) = app.albums.results.get(app.albums.selected_result) {
                        app.queue.clear();
                        for s in &album.songs {
                            app.queue.push_back(s.clone());
                        }
                        if let Some(first) = app.queue.front().cloned() {
                            app.current_queue_pos = Some(0);
                            let _ = cmd_tx.send(CoreCmd::Play(first));
                        }
                    }
                }
                Focus::Results if app.active_tab == Tab::Library => {
                    if let Some(playlist) =
                        app.playlists.playlists.get(app.playlists.selected_playlist)
                    {
                        app.queue.clear();
                        for s in &playlist.songs {
                            app.queue.push_back(s.clone());
                        }
                        if let Some(first) = app.queue.front().cloned() {
                            app.current_queue_pos = Some(0);
                            let _ = cmd_tx.send(CoreCmd::Play(first));
                        }
                    }
                }
                Focus::Queue => {
                    if app.active_tab == Tab::Library {
                        if let Some(playlist) =
                            app.playlists.playlists.get(app.playlists.selected_playlist)
                        {
                            if !playlist.songs.is_empty() {
                                app.queue.clear();
                                let start = app
                                    .playlists
                                    .selected_song
                                    .min(playlist.songs.len().saturating_sub(1));
                                for s in playlist.songs.iter().skip(start) {
                                    app.queue.push_back(s.clone());
                                }
                                if let Some(song) = app.queue.front().cloned() {
                                    app.selected_queue = 0;
                                    app.current_queue_pos = Some(0);
                                    let _ = cmd_tx.send(CoreCmd::Play(song));
                                }
                            }
                        }
                    } else if app.active_tab == Tab::Albums {
                        if let Some(album) = app.albums.results.get(app.albums.selected_result) {
                            if !album.songs.is_empty() {
                                app.queue.clear();
                                let start = app
                                    .albums
                                    .selected_song
                                    .min(album.songs.len().saturating_sub(1));
                                for s in album.songs.iter().skip(start) {
                                    app.queue.push_back(s.clone());
                                }
                                if let Some(song) = app.queue.front().cloned() {
                                    app.selected_queue = 0;
                                    app.current_queue_pos = Some(0);
                                    let _ = cmd_tx.send(CoreCmd::Play(song));
                                }
                            }
                        }
                    } else if let Some(song) = app.queue_selection().cloned() {
                        if app.selected_queue < app.queue.len() {
                            app.queue.rotate_left(app.selected_queue);
                            app.selected_queue = 0;
                            app.current_queue_pos = Some(0);
                        }
                        let _ = cmd_tx.send(CoreCmd::Play(song));
                    }
                }
                Focus::Results
                    if app.active_tab == Tab::Local
                        && app.local.view_mode == LocalViewMode::Flat
                        && !app.multi_select.is_empty() =>
                {
                    extras::bulk_queue_marked_local(app, cmd_tx);
                }
                Focus::Results => {
                    if app.active_tab == Tab::Local {
                        if app.local.view_mode == LocalViewMode::Flat {
                            if let Some(ls) = app
                                .local
                                .window
                                .get(app.local.selected_song.saturating_sub(app.local.offset))
                            {
                                let song = Song::from(ls);
                                let pos = extras::insert_after_current(app, song.clone());
                                app.selected_queue = pos;
                                app.current_queue_pos = Some(pos);
                                let _ = cmd_tx.send(CoreCmd::Play(song));
                            }
                        } else {
                            let items = ui_helpers::get_local_nav_items(app);
                            match items {
                                ui_helpers::LocalNavItems::Artists(artists) => {
                                    if let Some(artist) = artists.get(app.local.selected_nav_idx) {
                                        app.local.nav_artist = Some(artist.clone());
                                        app.local.nav_level = LocalNavLevel::Albums;
                                        app.local.selected_nav_idx = 0;
                                    }
                                }
                                ui_helpers::LocalNavItems::Albums(albums) => {
                                    if let Some(album) = albums.get(app.local.selected_nav_idx) {
                                        app.local.nav_album = Some(album.clone());
                                        app.local.nav_level = LocalNavLevel::Songs;
                                        app.local.selected_nav_idx = 0;
                                    }
                                }
                                ui_helpers::LocalNavItems::Songs(songs) => {
                                    if let Some(ls) = songs.get(app.local.selected_nav_idx) {
                                        let song = Song::from(*ls);
                                        let pos = extras::insert_after_current(app, song.clone());
                                        app.selected_queue = pos;
                                        app.current_queue_pos = Some(pos);
                                        let _ = cmd_tx.send(CoreCmd::Play(song));
                                    }
                                }
                            }
                        }
                    }
                }
                Focus::Search => {}
            }
        }
        KeyCode::Char(' ') => {
            let _ = cmd_tx.send(CoreCmd::TogglePause);
        }
        KeyCode::Char('b')
            if (app.active_tab == Tab::Discover && app.focus == Focus::Results)
                || (app.active_tab == Tab::Local
                    && app.local.view_mode == LocalViewMode::Flat
                    && app.focus == Focus::Results) =>
        {
            let key = if app.active_tab == Tab::Discover {
                app.current_selection().map(|s| s.id.clone())
            } else {
                app.local
                    .window
                    .get(app.local.selected_song.saturating_sub(app.local.offset))
                    .map(|s| s.path.clone())
            };
            if let Some(key) = key {
                extras::toggle_mark(app, key);
            }
        }
        KeyCode::Left if !is_core_options(app) => {
            let _ = cmd_tx.send(CoreCmd::SeekBy(-10));
        }
        KeyCode::Right if !is_core_options(app) => {
            let _ = cmd_tx.send(CoreCmd::SeekBy(10));
        }
        KeyCode::Char('q') => {
            return false;
        }
        KeyCode::Char('d') => {
            if app.active_tab == Tab::Library && app.focus == Focus::Queue {
                playlist::remove_selected_playlist_song(app);
                playlist::ensure_playlist_state(app);
                playlist::save_playlists(app);
            } else if app.focus == Focus::Queue && app.active_tab != Tab::Albums {
                playlist::remove_selected_queue_song(app);
            }
        }
        KeyCode::Char('i') if app.active_tab == Tab::Library && app.focus == Focus::Results => {
            playlist::import_playlist_action(app);
            playlist::ensure_playlist_state(app);
        }
        KeyCode::Char('h') | KeyCode::Left if is_core_options(app) => match app.options_index {
            0 => {
                toggle_search_source(app, cmd_tx);
            }
            1 => {
                app.opt_search_limit = app.opt_search_limit.saturating_sub(1).max(1);
            }
            2 => app.opt_socket = crate::config::MpvConfig::default().socket,
            5 => {
                app.opt_theme = ui_helpers::prev_theme(app.opt_theme.clone());
            }
            6 => {
                app.repeat_mode = ui_helpers::prev_repeat_mode(app.repeat_mode);
                app.set_flash(format!("Repeat mode: {}", app.repeat_mode.label()), 2);
            }
            7 if app.eq.focus_band > 0 => {
                app.eq.focus_band -= 1;
            }
            8 => eq::cycle_eq_preset(app, cmd_tx, -1),
            9 => app.key_next = ui_helpers::cycle_keybind_char(&app.key_next, -1),
            10 => app.key_prev = ui_helpers::cycle_keybind_char(&app.key_prev, -1),
            ui_helpers::KEY_MUTE_OPTIONS_INDEX => {
                app.key_mute = ui_helpers::cycle_keybind_char(&app.key_mute, -1);
            }
            ui_helpers::SPEED_OPTIONS_INDEX => extras::nudge_speed(app, cmd_tx, -1),
            ui_helpers::IMAGE_BG_OPTIONS_INDEX => toggle_image_background(app),
            ui_helpers::ICONS_OPTIONS_INDEX => toggle_icons(app),
            ui_helpers::DOWNLOAD_FORMAT_OPTIONS_INDEX => {
                app.opt_download_format =
                    crate::config::cycle_download_format(&app.opt_download_format, -1);
                save_config(&app.build_config());
            }
            ui_helpers::NORMALIZE_OPTIONS_INDEX => {
                app.opt_audio_normalize = !app.opt_audio_normalize;
                eq::send_audio_update(app, cmd_tx);
                save_config(&app.build_config());
            }
            ui_helpers::REPLAYGAIN_OPTIONS_INDEX => {
                app.opt_replaygain_mode =
                    crate::config::cycle_replaygain(&app.opt_replaygain_mode, -1);
                save_config(&app.build_config());
            }
            ui_helpers::GAPLESS_OPTIONS_INDEX => {
                app.opt_gapless = !app.opt_gapless;
                save_config(&app.build_config());
            }
            ui_helpers::FADE_OPTIONS_INDEX => {
                app.opt_fade_secs = app.opt_fade_secs.saturating_sub(1);
                eq::send_audio_update(app, cmd_tx);
                save_config(&app.build_config());
            }
            ui_helpers::LYRICS_SOURCE_OPTIONS_INDEX => cycle_lyrics_source(app),
            ui_helpers::UI_EFFECTS_OPTIONS_INDEX => {
                app.opt_ui_effects = !app.opt_ui_effects;
                save_config(&app.build_config());
            }
            ui_helpers::MINIMAL_VISUALIZER_OPTIONS_INDEX => {
                app.opt_minimal_visualizer = !app.opt_minimal_visualizer;
                save_config(&app.build_config());
            }
            ui_helpers::VISUALIZER_SOURCE_OPTIONS_INDEX => {
                app.toggle_visualizer_source();
                save_config(&app.build_config());
            }
            ui_helpers::VISUALIZER_STYLE_OPTIONS_INDEX => {
                app.cycle_visualizer_style(-1);
                save_config(&app.build_config());
            }
            ui_helpers::COVER_BACKEND_OPTIONS_INDEX => cycle_cover_backend(app, -1),
            _ => {}
        },
        KeyCode::Char('l') | KeyCode::Right if is_core_options(app) => match app.options_index {
            0 => {
                toggle_search_source(app, cmd_tx);
            }
            1 => app.opt_search_limit = app.opt_search_limit.saturating_add(1).min(50),
            2 => app.opt_socket = crate::config::MpvConfig::default().socket,
            5 => {
                app.opt_theme = ui_helpers::next_theme(app.opt_theme.clone());
            }
            6 => {
                app.repeat_mode = app.repeat_mode.next();
                app.set_flash(format!("Repeat mode: {}", app.repeat_mode.label()), 2);
            }
            7 if app.eq.focus_band < 9 => {
                app.eq.focus_band += 1;
            }
            8 => eq::cycle_eq_preset(app, cmd_tx, 1),
            9 => app.key_next = ui_helpers::cycle_keybind_char(&app.key_next, 1),
            10 => app.key_prev = ui_helpers::cycle_keybind_char(&app.key_prev, 1),
            ui_helpers::KEY_MUTE_OPTIONS_INDEX => {
                app.key_mute = ui_helpers::cycle_keybind_char(&app.key_mute, 1);
            }
            ui_helpers::SPEED_OPTIONS_INDEX => extras::nudge_speed(app, cmd_tx, 1),
            ui_helpers::IMAGE_BG_OPTIONS_INDEX => toggle_image_background(app),
            ui_helpers::ICONS_OPTIONS_INDEX => toggle_icons(app),
            ui_helpers::DOWNLOAD_FORMAT_OPTIONS_INDEX => {
                app.opt_download_format =
                    crate::config::cycle_download_format(&app.opt_download_format, 1);
                save_config(&app.build_config());
            }
            ui_helpers::NORMALIZE_OPTIONS_INDEX => {
                app.opt_audio_normalize = !app.opt_audio_normalize;
                eq::send_audio_update(app, cmd_tx);
                save_config(&app.build_config());
            }
            ui_helpers::REPLAYGAIN_OPTIONS_INDEX => {
                app.opt_replaygain_mode =
                    crate::config::cycle_replaygain(&app.opt_replaygain_mode, 1);
                save_config(&app.build_config());
            }
            ui_helpers::GAPLESS_OPTIONS_INDEX => {
                app.opt_gapless = !app.opt_gapless;
                save_config(&app.build_config());
            }
            ui_helpers::FADE_OPTIONS_INDEX => {
                app.opt_fade_secs = (app.opt_fade_secs + 1).min(10);
                eq::send_audio_update(app, cmd_tx);
                save_config(&app.build_config());
            }
            ui_helpers::LYRICS_SOURCE_OPTIONS_INDEX => cycle_lyrics_source(app),
            ui_helpers::UI_EFFECTS_OPTIONS_INDEX => {
                app.opt_ui_effects = !app.opt_ui_effects;
                save_config(&app.build_config());
            }
            ui_helpers::MINIMAL_VISUALIZER_OPTIONS_INDEX => {
                app.opt_minimal_visualizer = !app.opt_minimal_visualizer;
                save_config(&app.build_config());
            }
            ui_helpers::VISUALIZER_SOURCE_OPTIONS_INDEX => {
                app.toggle_visualizer_source();
                save_config(&app.build_config());
            }
            ui_helpers::VISUALIZER_STYLE_OPTIONS_INDEX => {
                app.cycle_visualizer_style(1);
                save_config(&app.build_config());
            }
            ui_helpers::COVER_BACKEND_OPTIONS_INDEX => cycle_cover_backend(app, 1),
            _ => {}
        },
        KeyCode::Char('p') if is_core_options(app) => {
            eq::cycle_eq_preset(app, cmd_tx, 1);
        }
        KeyCode::Char('s') if is_core_options(app) => {
            save_config(&app.build_config());
            app.theme = app.opt_theme.clone();
            app.set_flash(
                format!(
                    "Saved settings to {}",
                    crate::paths::rs_pug_dir().join("config.toml").display()
                ),
                4,
            );
        }
        KeyCode::Char('+') | KeyCode::Char('=')
            if is_core_options(app) && app.options_index == 7 =>
        {
            let b = app.eq.focus_band;
            app.eq.bands[b] = (app.eq.bands[b] + 1.0).min(12.0);
            eq::send_audio_update(app, cmd_tx);
        }
        KeyCode::Char('-') if is_core_options(app) && app.options_index == 7 => {
            let b = app.eq.focus_band;
            app.eq.bands[b] = (app.eq.bands[b] - 1.0).max(-12.0);
            eq::send_audio_update(app, cmd_tx);
        }
        _ => {}
    }
    true
}
fn activate_numbered_tab(app: &mut App, key: char) {
    let Some(digit) = key.to_digit(10).map(|value| value as usize) else {
        return;
    };
    if !(1..=8).contains(&digit) {
        return;
    }
    if digit <= 6 {
        let target = match digit {
            1 => Tab::Discover,
            2 => Tab::Albums,
            3 => Tab::Library,
            4 => Tab::Local,
            5 => Tab::Lyrics,
            6 => Tab::Options,
            _ => return,
        };
        if let Some(index) = app
            .main_tabs
            .iter()
            .position(|tab| matches!(&tab.kind, MainTabKind::Stock(stock) if *stock == target))
        {
            events::activate_main_tab(app, index);
        }
        return;
    }
    activate_extra_tab(app, digit - 7);
}

fn activate_extra_tab(app: &mut App, extra_index: usize) {
    let custom_indices: Vec<usize> = app
        .main_tabs
        .iter()
        .enumerate()
        .filter_map(|(idx, tab)| matches!(tab.kind, MainTabKind::Custom(_)).then_some(idx))
        .collect();
    if let Some(&idx) = custom_indices.get(extra_index) {
        events::activate_main_tab(app, idx);
        return;
    }
    let plugin_index = extra_index.saturating_sub(custom_indices.len());
    if let Some(tab) = app.plugin_ui.tabs.get(plugin_index) {
        app.plugin_ui.pending_plugin_tab = Some(tab.id.clone());
        app.plugin_ui.active_tab = None;
        app.plugin_ui.active_custom_tab = None;
    }
}
fn activate_tab_by_render_index(app: &mut App, tab_index: usize) {
    if tab_index < app.main_tabs.len() {
        events::activate_main_tab(app, tab_index);
        return;
    }
    let plugin_index = tab_index.saturating_sub(app.main_tabs.len());
    if let Some(tab) = app.plugin_ui.tabs.get(plugin_index) {
        app.plugin_ui.pending_plugin_tab = Some(tab.id.clone());
    }
}
fn tab_index_from_mouse(app: &App, mouse: MouseEvent) -> Option<usize> {
    if !app.ui_layout.show_tabs {
        return None;
    }
    let tab_count = app.main_tabs.len() + app.plugin_ui.tabs.len();
    if tab_count == 0 {
        return None;
    }
    let (terminal_width, terminal_height) = terminal::size().unwrap_or((0, 0));
    if terminal_width == 0 || terminal_height == 0 {
        return None;
    }
    match app.ui_layout.tab_bar_position.as_str() {
        "left" => {
            let tabs_width = side_tabs_width(app, terminal_width);
            if mouse.column >= tabs_width {
                return None;
            }
            vertical_tab_index(mouse.row, tab_count, app.ui_layout.show_borders)
        }
        "right" => {
            let tabs_width = side_tabs_width(app, terminal_width);
            let start_col = terminal_width.saturating_sub(tabs_width);
            if mouse.column < start_col {
                return None;
            }
            vertical_tab_index(mouse.row, tab_count, app.ui_layout.show_borders)
        }
        "bottom" => {
            if mouse.row < terminal_height.saturating_sub(2) || mouse.row >= terminal_height {
                return None;
            }
            horizontal_tab_index(app, mouse.column, terminal_width)
        }
        _ => {
            if mouse.row >= 2 {
                return None;
            }
            horizontal_tab_index(app, mouse.column, terminal_width)
        }
    }
}
fn side_tabs_width(app: &App, terminal_width: u16) -> u16 {
    app.ui_layout
        .tabs_width
        .min(terminal_width.saturating_sub(20))
        .max(1)
        .min(terminal_width)
}
fn vertical_tab_index(row: u16, tab_count: usize, bordered: bool) -> Option<usize> {
    let idx = if bordered { row.checked_sub(1)? } else { row } as usize;
    (idx < tab_count).then_some(idx)
}
fn horizontal_tab_index(app: &App, column: u16, terminal_width: u16) -> Option<usize> {
    if column >= terminal_width {
        return None;
    }
    let col = column as usize;
    let brand = ratatui::text::Line::from(format!(" {} ", ui_helpers::tabs_brand(app)));
    let mut start = brand.width();
    for (idx, (icon, label)) in ui_helpers::tab_entries(app).into_iter().enumerate() {
        let text = ui_helpers::tab_display_text(&icon, &label);
        let width = ratatui::text::Line::from(format!(" {text} ")).width();
        if col >= start && col < start + width {
            return Some(idx);
        }
        start += width;
    }
    None
}
fn local_nav_back(app: &mut App) {
    match app.local.nav_level {
        LocalNavLevel::Artists => {}
        LocalNavLevel::Albums => {
            app.local.nav_level = LocalNavLevel::Artists;
            app.local.nav_artist = None;
            app.local.nav_album = None;
            app.local.selected_nav_idx = 0;
        }
        LocalNavLevel::Songs => {
            app.local.nav_level = LocalNavLevel::Albums;
            app.local.nav_album = None;
            app.local.selected_nav_idx = 0;
        }
    }
}
fn get_local_nav_len(app: &App) -> usize {
    if app.active_tab == Tab::Local && app.local.view_mode == LocalViewMode::Organized {
        ui_helpers::get_local_nav_items(app).len()
    } else {
        0
    }
}
fn toggle_image_background(app: &mut App) {
    app.opt_image_background = !app.opt_image_background;
    app.set_flash(
        format!(
            "Image background: {}",
            if app.opt_image_background {
                "ON"
            } else {
                "OFF"
            }
        ),
        2,
    );
}
fn cycle_cover_backend(app: &mut App, delta: isize) {
    app.opt_cover_backend = app.opt_cover_backend.cycle(delta);
    app.cover_protocol = None;
    crate::config::save_config(&app.build_config());
    app.set_flash(format!("Cover art: {}", app.opt_cover_backend.label()), 2);
}
fn toggle_icons(app: &mut App) {
    app.opt_icons = !app.opt_icons;
    app.set_flash(
        format!(
            "Icons: {}",
            if app.opt_icons {
                "ON (plugin tabs)"
            } else {
                "OFF (plain text)"
            }
        ),
        2,
    );
}
fn toggle_search_source(app: &mut App, cmd_tx: &mpsc::UnboundedSender<CoreCmd>) {
    app.opt_source = crate::config::next_source(app.opt_source, app.opt_custom_sources.len());
    app.sync_albums_tab();
    let _ = cmd_tx.send(CoreCmd::UpdateSearchSource(
        app.opt_source,
        std::sync::Arc::clone(&app.opt_custom_sources),
    ));
    save_config(&app.build_config());
    app.set_flash(
        format!(
            "Search source: {}",
            crate::config::source_label(app.opt_source, &app.opt_custom_sources)
        ),
        2,
    );
}
fn cycle_lyrics_source(app: &mut App) {
    app.opt_lyrics_source = app.opt_lyrics_source.cycle();
    save_config(&app.build_config());
    app.lyrics.key.clear();
    app.set_flash(
        format!("Lyrics source: {}", app.opt_lyrics_source.label()),
        2,
    );
}
fn request_album_expand(
    app: &mut App,
    cmd_tx: &mpsc::UnboundedSender<CoreCmd>,
    autoplay: bool,
) -> bool {
    if app.albums.expanding_index.is_some() {
        app.set_flash("Expanding playlist...", 3);
        return true;
    }
    let Some(album) = app.albums.results.get(app.albums.selected_result) else {
        return false;
    };
    if !album.songs.is_empty() {
        return false;
    }
    let Some(url) = album.playlist_url.clone() else {
        return false;
    };
    app.albums.expanding_index = Some(app.albums.selected_result);
    app.albums.play_after_expand = autoplay;
    let _ = cmd_tx.send(CoreCmd::ExpandAlbum {
        index: app.albums.selected_result,
        url,
        artist: album.artist.clone(),
    });
    app.set_flash("Expanding playlist...", 3);
    true
}
fn context_menu_len(app: &App) -> usize {
    if app.active_tab == Tab::Library && app.focus == Focus::Results {
        2
    } else if app.active_tab == Tab::Local {
        3
    } else {
        5
    }
}
fn selected_local_song_clone(app: &App) -> Option<crate::model::LocalSong> {
    app.local
        .window
        .get(app.local.selected_song.saturating_sub(app.local.offset))
        .cloned()
}
fn tag_value(song: &crate::model::LocalSong, field: LocalTagField) -> String {
    match field {
        LocalTagField::Title => song.title.clone(),
        LocalTagField::Artist => song.artist.clone(),
        LocalTagField::Album => song.album.clone(),
        LocalTagField::Genre => song.genre.clone(),
        LocalTagField::Year => song.year.map(|y| y.to_string()).unwrap_or_default(),
    }
}
fn apply_tag_value(
    song: &mut crate::model::LocalSong,
    field: LocalTagField,
    value: String,
) -> Result<(), String> {
    match field {
        LocalTagField::Title => song.title = value,
        LocalTagField::Artist => song.artist = value,
        LocalTagField::Album => song.album = value,
        LocalTagField::Genre => song.genre = value,
        LocalTagField::Year => {
            song.year = if value.trim().is_empty() {
                None
            } else {
                Some(
                    value
                        .trim()
                        .parse::<u32>()
                        .map_err(|_| "year must be a number".to_string())?,
                )
            };
        }
    }
    Ok(())
}
fn open_tag_editor(app: &mut App) {
    if let Some(song) = selected_local_song_clone(app) {
        app.local.tag_editor_field = LocalTagField::Title;
        app.local.tag_edit_buffer = tag_value(&song, app.local.tag_editor_field);
        app.local.tag_editor_song = Some(song);
        app.local.tag_editor_open = true;
        app.set_flash(
            "Editing local tags: Tab next field, Enter saves all and closes, Esc cancels",
            3,
        );
    }
}
fn cycle_tag_field(app: &mut App) {
    if let Some(mut song) = app.local.tag_editor_song.take() {
        if let Err(err) = apply_tag_value(
            &mut song,
            app.local.tag_editor_field,
            app.local.tag_edit_buffer.clone(),
        ) {
            app.set_flash(err, 3);
            app.local.tag_editor_song = Some(song);
            return;
        }
        app.local.tag_editor_field = app.local.tag_editor_field.next();
        app.local.tag_edit_buffer = tag_value(&song, app.local.tag_editor_field);
        app.local.tag_editor_song = Some(song);
    }
}
fn save_tag_field_or_close(app: &mut App) {
    let Some(mut song) = app.local.tag_editor_song.take() else {
        return;
    };
    if let Err(err) = apply_tag_value(
        &mut song,
        app.local.tag_editor_field,
        app.local.tag_edit_buffer.clone(),
    ) {
        app.set_flash(err, 3);
        app.local.tag_editor_song = Some(song);
        return;
    }
    match crate::core::write_local_tags(&song)
        .map_err(|e| format!("{e:#}"))
        .and_then(|_| app.storage.update_local_song(&song))
    {
        Ok(()) => {
            app.local.tag_editor_open = false;
            app.set_flash("Local tags saved", 3);
            ui_helpers::refresh_local_visible_window(app);
        }
        Err(err) => {
            app.set_flash(format!("Tag save failed: {err}"), 5);
            app.local.tag_editor_song = Some(song);
        }
    }
}
fn clear_local_filters(app: &mut App) {
    app.local.filter_genre = None;
    app.local.filter_artist = None;
    app.local.filter_album = None;
    ui_helpers::refresh_local_visible_window(app);
    app.set_flash("Local filters cleared", 2);
}
fn selected_local_filter_value(app: &App, kind: char) -> Option<String> {
    if app.local.view_mode == LocalViewMode::Flat {
        let song = selected_local_song_clone(app)?;
        return match kind {
            'g' => Some(song.genre),
            'a' => Some(song.artist),
            'b' => Some(song.album),
            _ => None,
        };
    }
    match ui_helpers::get_local_nav_items(app) {
        ui_helpers::LocalNavItems::Artists(artists) => match kind {
            'a' => artists.get(app.local.selected_nav_idx).cloned(),
            _ => None,
        },
        ui_helpers::LocalNavItems::Albums(albums) => match kind {
            'a' => app.local.nav_artist.clone(),
            'b' => albums.get(app.local.selected_nav_idx).cloned(),
            _ => None,
        },
        ui_helpers::LocalNavItems::Songs(songs) => {
            let song = songs.get(app.local.selected_nav_idx)?;
            match kind {
                'g' => Some(song.genre.clone()),
                'a' => Some(song.artist.clone()),
                'b' => Some(song.album.clone()),
                _ => None,
            }
        }
    }
}
fn set_filter_from_selected(app: &mut App, kind: char) {
    if let Some(value) = selected_local_filter_value(app, kind) {
        match kind {
            'g' => app.local.filter_genre = Some(value),
            'a' => app.local.filter_artist = Some(value),
            'b' => app.local.filter_album = Some(value),
            _ => {}
        }
        ui_helpers::refresh_local_visible_window(app);
        app.set_flash("Local filter applied (Ctrl+F or Shift+F clears)", 2);
    } else {
        app.set_flash("No matching selected field to filter", 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> App {
        let dir = tempfile::tempdir().expect("tempdir");
        let storage = crate::storage::Storage::open_at(dir.path().join("pug.db")).expect("db");
        std::mem::forget(dir);
        App::new(storage)
    }

    fn press(app: &mut App, key: char) {
        let (tx, _rx) = mpsc::unbounded_channel();
        let event = KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE);
        assert!(handle_native_key_event(app, event, &tx));
    }

    #[test]
    fn number_keys_open_options_even_when_tabs_change() {
        let mut app = test_app();
        app.main_tabs
            .retain(|tab| !matches!(&tab.kind, MainTabKind::Stock(Tab::Albums)));
        app.plugin_ui.tabs.push(crate::plugins::PluginTab {
            id: "lastfm".to_owned(),
            title: "Last.fm".to_owned(),
            icon: None,
        });
        press(&mut app, '6');
        assert_eq!(app.active_tab, Tab::Options);
        assert_eq!(app.plugin_ui.active_tab, None);
        press(&mut app, '1');
        assert_eq!(app.active_tab, Tab::Discover);
        press(&mut app, '7');
        assert_eq!(app.plugin_ui.pending_plugin_tab.as_deref(), Some("lastfm"));
        press(&mut app, '6');
        assert_eq!(app.active_tab, Tab::Options);
        assert_eq!(app.plugin_ui.pending_plugin_tab, None);
    }

    #[test]
    fn tab_hit_test_reaches_options() {
        let mut app = test_app();
        app.plugin_ui.tabs.push(crate::plugins::PluginTab {
            id: "lastfm".to_owned(),
            title: "Last.fm".to_owned(),
            icon: None,
        });
        let mut start =
            ratatui::text::Line::from(format!(" {} ", ui_helpers::tabs_brand(&app))).width();
        let entries = ui_helpers::tab_entries(&app);
        for (idx, (icon, label)) in entries.iter().enumerate() {
            let text = ui_helpers::tab_display_text(icon, label);
            let width = ratatui::text::Line::from(format!(" {text} ")).width();
            if label == "OPTIONS" {
                let middle = (start + width / 2) as u16;
                assert_eq!(horizontal_tab_index(&app, middle, 200), Some(idx));
            }
            start += width;
        }
    }
}
