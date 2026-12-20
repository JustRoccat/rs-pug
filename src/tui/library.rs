use super::queue::draw_queue_panel;
use super::*;

pub(super) fn draw_content(frame: &mut Frame, app: &App, pal: &Palette, anim: Color, area: Rect) {
    let queue = app.ui_layout.queue_width_percent.clamp(10, 90);
    let usable = area.width.saturating_sub(1);
    let queue_width = ((usable as u32 * queue as u32) / 100).min(usable as u32) as u16;
    if app.ui_layout.queue_position == "left" {
        let cols = Layout::horizontal([
            Constraint::Length(queue_width),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(area);
        draw_queue_panel(frame, app, pal, anim, cols[0]);
        draw_results_panel(frame, app, pal, anim, cols[2]);
    } else {
        let cols = Layout::horizontal([
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(queue_width),
        ])
        .split(area);
        draw_results_panel(frame, app, pal, anim, cols[0]);
        draw_queue_panel(frame, app, pal, anim, cols[2]);
    }
}

fn on_off(value: bool) -> &'static str {
    if value { "ON" } else { "OFF" }
}

fn option_rows(app: &App) -> Vec<(&'static str, String)> {
    let eq_label = if app.eq.enabled {
        format!(
            "ON  -  band {}/10  -  {:+.0} dB",
            app.eq.focus_band + 1,
            app.eq.bands[app.eq.focus_band]
        )
    } else {
        "OFF  (Enter to enable)".to_owned()
    };
    let download_dir =
        if app.opt_editing && app.options_index == crate::ui_helpers::DOWNLOAD_DIR_OPTIONS_INDEX {
            app.opt_edit_buffer.clone()
        } else {
            let custom = app
                .opt_download_dir
                .as_deref()
                .is_some_and(|d| !d.trim().is_empty());
            format!(
                "{}{}",
                app.effective_download_dir()
                    .as_deref()
                    .map(crate::utils::expand_tilde)
                    .unwrap_or_else(|| "none".to_owned()),
                if custom { "" } else { "  (music dir)" }
            )
        };
    vec![
        (
            "Search source",
            search_source_label(&app.opt_source, &app.opt_custom_sources),
        ),
        ("Search limit", app.opt_search_limit.to_string()),
        ("MPV socket", app.opt_socket.clone()),
        (
            "Music directory",
            if app.opt_editing && app.options_index == 3 {
                app.opt_edit_buffer.clone()
            } else {
                app.opt_music_dirs
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "none".to_owned())
            },
        ),
        ("Smart queue", "press Enter".to_owned()),
        ("Theme", theme_label(&app.opt_theme)),
        ("Repeat mode", app.repeat_mode.label().to_owned()),
        ("Equalizer", eq_label),
        (
            "EQ preset",
            if app.opt_editing && app.options_index == 8 {
                app.opt_edit_buffer.clone()
            } else {
                eq_preset_name(app, app.eq.preset_index)
            },
        ),
        ("Key next", app.key_next.clone()),
        ("Key prev", app.key_prev.clone()),
        ("Key mute", app.key_mute.clone()),
        (
            "Speed",
            format!("{:.2}x  (h/l adjust, Enter reset)", app.playback_speed),
        ),
        (
            "Image background",
            format!("{}  (h/l toggle)", on_off(app.opt_image_background)),
        ),
        (
            "Icons",
            format!("{}  (plugin tab icons, h/l toggle)", on_off(app.opt_icons)),
        ),
        (
            "Download format",
            format!("{}  (h/l cycle)", app.opt_download_format),
        ),
        ("Download dir", download_dir),
        (
            "Normalize audio",
            format!("{}  (h/l toggle)", on_off(app.opt_audio_normalize)),
        ),
        (
            "Replaygain",
            format!(
                "{}  (h/l cycle, restart for mpv flag)",
                app.opt_replaygain_mode
            ),
        ),
        (
            "Gapless",
            format!("{}  (h/l toggle)", on_off(app.opt_gapless)),
        ),
        ("Fade seconds", format!("{}  (h/l 0-10)", app.opt_fade_secs)),
        (
            "Lyrics source",
            format!(
                "{}  (h/l cycle: lrc / fetched)",
                app.opt_lyrics_source.label()
            ),
        ),
        (
            "UI effects",
            format!("{}  (h/l toggle)", on_off(app.opt_ui_effects)),
        ),
        (
            "Minimal visualizer",
            format!("{}  (h/l toggle)", on_off(app.opt_minimal_visualizer)),
        ),
        (
            "Visualizer source",
            format!(
                "{}  (h/l fft / simulated)",
                crate::visualizer::source_label(app.show_fft)
            ),
        ),
        (
            "Visualizer style",
            format!("{}  (h/l bars / wave)", app.visualizer_style),
        ),
        (
            "Cover art",
            format!("{}  (h/l cycle)", app.opt_cover_backend.label()),
        ),
    ]
}

fn tab_title(title: &str, icon: &str, opt_icons: bool, color: Color) -> Line<'static> {
    let icon = crate::icons::tab(icon, opt_icons);
    if icon.is_empty() {
        panel_title(format!(" {title} "), color)
    } else {
        Line::from(vec![
            Span::styled(
                format!(" {icon}  "),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{title} "),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
        ])
    }
}

fn local_results_title(app: &App, pal: &Palette, color: Color) -> Line<'static> {
    let mut suffix = String::new();
    if app.local.view_mode == crate::model::LocalViewMode::Organized {
        match app.local.nav_level {
            crate::model::LocalNavLevel::Artists => suffix.push_str(" / Artists"),
            crate::model::LocalNavLevel::Albums => {
                if let Some(artist) = &app.local.nav_artist {
                    suffix.push_str(&format!(" / {artist} / Albums"));
                }
            }
            crate::model::LocalNavLevel::Songs => {
                if let Some(artist) = &app.local.nav_artist
                    && let Some(album) = &app.local.nav_album
                {
                    suffix.push_str(&format!(" / {artist} / {album} / Songs"));
                }
            }
        }
    }
    suffix.push_str(&format!("  sort: {}", app.local.sort_mode.label()));
    let filters: Vec<String> = [
        app.local
            .filter_genre
            .as_ref()
            .map(|v| format!("genre={v}")),
        app.local
            .filter_artist
            .as_ref()
            .map(|v| format!("artist={v}")),
        app.local
            .filter_album
            .as_ref()
            .map(|v| format!("album={v}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !filters.is_empty() {
        suffix.push_str(&format!("  filters: {}", filters.join(", ")));
    }
    suffix.push(' ');
    Line::from(vec![
        Span::styled(
            " Local Library",
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(suffix, Style::default().fg(pal.get_color("muted"))),
    ])
}

fn results_title(app: &App, pal: &Palette, color: Color) -> Line<'static> {
    if let Some(id) = &app.plugin_ui.active_custom_tab
        && let Some(tab) = app.main_tabs.iter().find(|tab| &tab.id == id)
    {
        return tab_title(&tab.title, &tab.icon, app.opt_icons, color);
    }
    match app.active_tab {
        Tab::Discover => panel_title(" Results ", color),
        Tab::Albums => panel_title(" Album Results ", color),
        Tab::Library => panel_title(" Playlists ", color),
        Tab::Lyrics => panel_title(" Lyrics ", color),
        Tab::Options => {
            if let Some(active_id) = &app.plugin_ui.active_tab
                && let Some(tab) = app.plugin_ui.tabs.iter().find(|t| &t.id == active_id)
            {
                return tab_title(
                    &tab.title.to_uppercase(),
                    tab.icon.as_deref().unwrap_or_default(),
                    app.opt_icons,
                    color,
                );
            }
            panel_title(" Settings ", color)
        }
        Tab::Local => local_results_title(app, pal, color),
    }
}

fn draw_results_panel(frame: &mut Frame, app: &App, pal: &Palette, anim: Color, area: Rect) {
    let focused = app.focus == Focus::Results;
    let mut selected: Option<usize> = None;
    let mut always_highlight = false;
    let mut empty_state: Option<(String, String)> = None;
    let mut items: Vec<ListItem<'static>> =
        if app.plugin_ui.active_tab.is_some() || app.plugin_ui.active_custom_tab.is_some() {
            let plugin_items: Vec<ListItem> = app
                .plugin_ui
                .panels
                .iter()
                .filter(|p| {
                    matches!(
                        p.target,
                        None | Some(crate::plugins::PluginPanelTarget::Main)
                            | Some(crate::plugins::PluginPanelTarget::Results)
                    )
                })
                .flat_map(|p| {
                    let mut lines = vec![ListItem::new(Line::from(Span::styled(
                        format!("[{}]", p.title),
                        Style::default()
                            .fg(pal.get_color("accent2"))
                            .add_modifier(Modifier::BOLD),
                    )))];
                    lines.extend(plugin_panel_lines(p, pal).into_iter().map(ListItem::new));
                    lines
                })
                .collect();
            if plugin_items.is_empty() {
                empty_state = Some((
                    "No plugin panels".to_owned(),
                    "Add on_ui_panels() to fill this tab".to_owned(),
                ));
                Vec::new()
            } else {
                plugin_items
            }
        } else if app.active_tab == Tab::Options {
            always_highlight = true;
            selected = Some(app.options_index);
            option_rows(app)
                .into_iter()
                .enumerate()
                .map(|(idx, (label, value))| {
                    let editing = app.opt_editing && matches!(idx, 3 | 8 | 16);
                    let value_style = if editing {
                        Style::default()
                            .fg(pal.get_color("accent2"))
                            .add_modifier(Modifier::BOLD)
                    } else if value.starts_with("ON") {
                        Style::default().fg(pal.get_color("ok"))
                    } else if value.starts_with("OFF") {
                        Style::default().fg(pal.get_color("muted"))
                    } else {
                        Style::default().fg(pal.get_color("text"))
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            format!("{label:<20}"),
                            Style::default().fg(pal.get_color("muted")),
                        ),
                        Span::styled(value, value_style),
                    ]))
                })
                .collect()
        } else if app.active_tab == Tab::Library {
            let mut rows = Vec::new();
            for (idx, playlist) in app.playlists.playlists.iter().enumerate() {
                let is_sel = idx == app.playlists.selected_playlist;
                let open = app.playlists.expanded.get(idx).copied().unwrap_or(false);
                if is_sel {
                    selected = Some(rows.len());
                }
                let arrow = if open { "v" } else { ">" };
                rows.push(ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{arrow} "),
                        Style::default().fg(pal.get_color("dim")),
                    ),
                    Span::styled(
                        playlist.name.clone(),
                        Style::default().fg(pal.get_color("text")),
                    ),
                    Span::styled(
                        format!("  ({} tracks)", playlist.songs.len()),
                        Style::default().fg(pal.get_color("muted")),
                    ),
                ])));
                if open {
                    rows.extend(playlist.songs.iter().map(|song| {
                        ListItem::new(Line::from(vec![
                            Span::raw("    "),
                            Span::styled(
                                song.title.clone(),
                                Style::default().fg(pal.get_color("muted")),
                            ),
                        ]))
                    }));
                }
            }
            rows
        } else if app.active_tab == Tab::Albums {
            let mut rows = Vec::new();
            for (idx, album) in app.albums.results.iter().enumerate() {
                let is_sel = idx == app.albums.selected_result;
                let open = app.albums.expanded.get(idx).copied().unwrap_or(false);
                if is_sel {
                    selected = Some(rows.len());
                }
                let arrow = if open { "v" } else { ">" };
                let count = if album.needs_expand() {
                    "  (playlist)".to_owned()
                } else {
                    format!("  ({} songs)", album.songs.len())
                };
                rows.push(ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{arrow} "),
                        Style::default().fg(pal.get_color("dim")),
                    ),
                    Span::styled(
                        album.name.clone(),
                        Style::default().fg(pal.get_color("text")),
                    ),
                    Span::styled(count, Style::default().fg(pal.get_color("muted"))),
                ])));
                if open {
                    rows.extend(album.songs.iter().map(|song| {
                        ListItem::new(Line::from(vec![
                            Span::raw("    "),
                            Span::styled(
                                song.title.clone(),
                                Style::default().fg(pal.get_color("muted")),
                            ),
                        ]))
                    }));
                }
            }
            rows
        } else if app.active_tab == Tab::Local {
            if app.local.view_mode == crate::model::LocalViewMode::Flat {
                let rows = build_local_song_list(&app.local.window, pal, &app.multi_select);
                if !rows.is_empty() {
                    selected = Some(
                        app.local
                            .selected_song
                            .saturating_sub(app.local.offset)
                            .min(rows.len() - 1),
                    );
                }
                rows
            } else {
                let (rows, sel) = build_organized_local_list(app, pal);
                if !rows.is_empty() {
                    selected = sel.map(|i| i.min(rows.len() - 1));
                }
                rows
            }
        } else if app.active_tab == Tab::Lyrics {
            if app.lyrics.loading {
                empty_state = Some(("Loading lyrics...".to_owned(), String::new()));
                Vec::new()
            } else if app.current_song.is_none() {
                empty_state = Some((
                    "Nothing playing".to_owned(),
                    "Press / to search for music".to_owned(),
                ));
                Vec::new()
            } else if app.lyrics.lines.is_empty() && app.lyrics.text.is_none() {
                empty_state = Some((
                    "No lyrics found".to_owned(),
                    "Try fetching lyrics in Options".to_owned(),
                ));
                Vec::new()
            } else {
                let rows = build_lyrics_list(app, pal, anim);
                if !app.lyrics.lines.is_empty() {
                    selected = Some(
                        crate::lyrics::current_line_index(&app.lyrics.lines, app.playback_pos)
                            .unwrap_or(0),
                    );
                }
                rows
            }
        } else {
            let rows = build_song_list(&app.search.results, pal, &app.multi_select);
            if !rows.is_empty() {
                selected = Some(app.search.selected_result.min(rows.len().saturating_sub(1)));
            }
            rows
        };
    let inject_top = if app.plugin_ui.allow_lua_ui_changes {
        app.plugin_ui.inject.results_top.len()
    } else {
        0
    };
    if inject_top > 0 {
        let mut top: Vec<ListItem<'static>> = app
            .plugin_ui
            .inject
            .results_top
            .iter()
            .map(|item| ListItem::new(panel_item_line(item, pal)))
            .collect();
        top.extend(items);
        items = top;
    }
    if app.plugin_ui.allow_lua_ui_changes {
        items.extend(
            app.plugin_ui
                .inject
                .results_bottom
                .iter()
                .map(|item| ListItem::new(panel_item_line(item, pal))),
        );
    }
    if items.is_empty() && empty_state.is_none() {
        empty_state = Some(match app.active_tab {
            Tab::Discover => (
                "No results yet".to_owned(),
                format!(
                    "Press / to search {}",
                    search_source_label(&app.opt_source, &app.opt_custom_sources)
                ),
            ),
            Tab::Albums => (
                "No albums yet".to_owned(),
                "Press / to search for albums".to_owned(),
            ),
            Tab::Library => (
                "No playlists yet".to_owned(),
                "Press a to create one".to_owned(),
            ),
            Tab::Local => (
                "No local songs".to_owned(),
                "Add music folders in Options".to_owned(),
            ),
            Tab::Lyrics => (
                "No lyrics found".to_owned(),
                "Try fetching lyrics in Options".to_owned(),
            ),
            Tab::Options => ("No settings".to_owned(), String::new()),
        });
        selected = None;
    }
    let (border_color, title_color) = match app.active_tab {
        Tab::Options => {
            let accent = pal.get_color("accent2");
            (accent, accent)
        }
        _ => {
            if focused {
                (anim, anim)
            } else {
                (pal.get_color("dim"), pal.get_color("muted"))
            }
        }
    };
    let title = results_title(app, pal, title_color);
    let block = panel_block(app, title, border_color);
    if let Some((state_title, state_hint)) = empty_state {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        draw_centered_state(frame, inner, &state_title, &state_hint, pal);
        return;
    }
    let highlight = if selected.is_none() {
        Style::default()
    } else if app.active_tab == Tab::Lyrics {
        if focused {
            Style::default().fg(anim).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        }
    } else if always_highlight || focused {
        selected_row_style(anim)
    } else {
        Style::default()
    };
    let mut state = ListState::default();
    if let Some(idx) = selected {
        state.select(Some(idx + inject_top));
    }
    let list = List::new(items).block(block).highlight_style(highlight);
    frame.render_stateful_widget(list, area, &mut state);
}

fn build_song_list(
    songs: &[Song],
    pal: &Palette,
    marked: &std::collections::HashSet<String>,
) -> Vec<ListItem<'static>> {
    songs
        .iter()
        .map(|song| {
            let is_marked = marked.contains(&song.id);
            let mark = if is_marked { "* " } else { "  " };
            let mark_style = if is_marked {
                Style::default()
                    .fg(pal.get_color("ok"))
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(pal.get_color("dim"))
            };
            let title_line = Line::from(vec![
                Span::styled(mark, mark_style),
                Span::styled(
                    song.title.clone(),
                    Style::default().fg(if is_marked {
                        pal.get_color("ok")
                    } else {
                        pal.get_color("text")
                    }),
                ),
            ]);
            let sub_line = Line::from(vec![
                Span::raw("  "),
                Span::styled(song.subtitle(), Style::default().fg(pal.get_color("muted"))),
            ]);
            ListItem::new(vec![title_line, sub_line])
        })
        .collect()
}

fn build_local_song_list(
    songs: &[crate::model::LocalSong],
    pal: &Palette,
    marked: &std::collections::HashSet<String>,
) -> Vec<ListItem<'static>> {
    songs
        .iter()
        .map(|song| {
            let is_marked = marked.contains(&song.path);
            let mark = if is_marked { "* " } else { "  " };
            let mark_style = if is_marked {
                Style::default()
                    .fg(pal.get_color("ok"))
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(pal.get_color("dim"))
            };
            let title_line = Line::from(vec![
                Span::styled(mark, mark_style),
                Span::styled(
                    song.title.clone(),
                    Style::default().fg(if is_marked {
                        pal.get_color("ok")
                    } else {
                        pal.get_color("text")
                    }),
                ),
            ]);
            let subtitle = format!(
                "{} - {} - {} - {} - {}",
                song.artist,
                song.album,
                song.genre,
                song.year
                    .map(|y| y.to_string())
                    .unwrap_or_else(|| "----".to_owned()),
                format_time(song.duration)
            );
            let sub_line = Line::from(vec![
                Span::raw("  "),
                Span::styled(subtitle, Style::default().fg(pal.get_color("muted"))),
            ]);
            ListItem::new(vec![title_line, sub_line])
        })
        .collect()
}

fn build_organized_local_list(app: &App, pal: &Palette) -> (Vec<ListItem<'static>>, Option<usize>) {
    match app.local.nav_level {
        crate::model::LocalNavLevel::Artists => {
            let mut artists: Vec<String> =
                app.local.window.iter().map(|s| s.artist.clone()).collect();
            artists.sort_by(|a, b| natural_compare(a, b));
            artists.dedup();
            let items = artists
                .into_iter()
                .map(|artist| {
                    ListItem::new(Line::from(Span::styled(
                        artist,
                        Style::default().fg(pal.get_color("text")),
                    )))
                })
                .collect();
            (items, Some(app.local.selected_nav_idx))
        }
        crate::model::LocalNavLevel::Albums => {
            let artist = app.local.nav_artist.as_deref().unwrap_or("Unknown");
            let mut albums: Vec<String> = app
                .local
                .window
                .iter()
                .filter(|s| s.artist == artist)
                .map(|s| s.album.clone())
                .collect();
            albums.sort_by(|a, b| natural_compare(a, b));
            albums.dedup();
            let items = albums
                .into_iter()
                .map(|album| {
                    ListItem::new(Line::from(Span::styled(
                        album,
                        Style::default().fg(pal.get_color("text")),
                    )))
                })
                .collect();
            (items, Some(app.local.selected_nav_idx))
        }
        crate::model::LocalNavLevel::Songs => {
            let artist = app.local.nav_artist.as_deref().unwrap_or("Unknown");
            let album = app.local.nav_album.as_deref().unwrap_or("Unknown");
            let mut songs: Vec<&crate::model::LocalSong> = app
                .local
                .window
                .iter()
                .filter(|s| s.artist == artist && s.album == album)
                .collect();
            songs.sort_by(|a, b| natural_compare(&a.title, &b.title));
            let items = songs
                .iter()
                .map(|song| {
                    let title_line = Line::from(Span::styled(
                        song.title.clone(),
                        Style::default().fg(pal.get_color("text")),
                    ));
                    let subtitle = format!(
                        "{} - {} - {}",
                        song.artist,
                        song.album,
                        format_time(song.duration)
                    );
                    let sub_line = Line::from(vec![
                        Span::raw("  "),
                        Span::styled(subtitle, Style::default().fg(pal.get_color("muted"))),
                    ]);
                    ListItem::new(vec![title_line, sub_line])
                })
                .collect();
            (items, Some(app.local.selected_nav_idx))
        }
    }
}

fn build_lyrics_list(app: &App, pal: &Palette, anim: Color) -> Vec<ListItem<'static>> {
    if app.lyrics.loading {
        return vec![dim_item(" Loading lyrics...", pal)];
    }
    if app.current_song.is_none() {
        return vec![dim_item(" Nothing playing", pal)];
    }
    if !app.lyrics.lines.is_empty() {
        let current = crate::lyrics::current_line_index(&app.lyrics.lines, app.playback_pos);
        return app
            .lyrics
            .lines
            .iter()
            .enumerate()
            .map(|(idx, (_, text))| {
                let is_current = Some(idx) == current;
                let style = if is_current {
                    Style::default().fg(anim).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(pal.get_color("text"))
                };
                ListItem::new(Line::from(Span::styled(text.clone(), style)))
            })
            .collect();
    }
    if let Some(text) = &app.lyrics.text {
        return text
            .lines()
            .map(|line| {
                ListItem::new(Line::from(Span::styled(
                    line.to_owned(),
                    Style::default().fg(pal.get_color("text")),
                )))
            })
            .collect();
    }
    vec![dim_item(" No lyrics found", pal)]
}
