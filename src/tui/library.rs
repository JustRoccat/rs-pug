use super::queue::draw_queue_panel;
use super::*;

pub(super) fn draw_content(frame: &mut Frame, app: &App, pal: &Palette, anim: Color, area: Rect) {
    let queue = app.ui_layout.queue_width_percent.clamp(10, 90);
    let queue_width = Constraint::Ratio(queue as u32, 100);
    let results_width = Constraint::Ratio((100 - queue) as u32, 100);
    let split = if app.ui_layout.queue_position == "left" {
        [queue_width, results_width]
    } else {
        [results_width, queue_width]
    };
    let cols = Layout::horizontal(split).split(area);
    if app.ui_layout.queue_position == "left" {
        draw_queue_panel(frame, app, pal, anim, cols[0]);
        draw_results_panel(frame, app, pal, anim, cols[1]);
    } else {
        draw_results_panel(frame, app, pal, anim, cols[0]);
        draw_queue_panel(frame, app, pal, anim, cols[1]);
    }
}
fn draw_results_panel(frame: &mut Frame, app: &App, pal: &Palette, anim: Color, area: Rect) {
    let focused = app.focus == Focus::Results;
    let mut items: Vec<ListItem> = if app.plugin_ui.active_tab.is_some()
        || app.plugin_ui.active_custom_tab.is_some()
    {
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
                    Style::default().fg(anim).add_modifier(Modifier::BOLD),
                )))];
                lines.extend(plugin_panel_lines(p, pal).into_iter().map(ListItem::new));
                lines
            })
            .collect();
        if plugin_items.is_empty() {
            vec![dim_item(
                "Plugin/custom tab active. Provide on_ui_panels().",
                pal,
            )]
        } else {
            plugin_items
        }
    } else if app.active_tab == Tab::Options {
        let eq_label = if app.eq.enabled {
            format!(
                "Equalizer      ON  ·  band {}/10  ·  {:.0} dB",
                app.eq.focus_band + 1,
                app.eq.bands[app.eq.focus_band]
            )
        } else {
            "Equalizer      OFF  (Enter to enable)".to_owned()
        };
        let rows: Vec<(&str, String)> = vec![
            (
                "⊞",
                format!(
                    "Search source  {}",
                    search_source_label(&app.opt_source, &app.opt_custom_sources)
                ),
            ),
            ("⊞", format!("Search limit   {}", app.opt_search_limit)),
            ("⊞", format!("MPV socket     {}", app.opt_socket)),
            (
                "⊞",
                if app.opt_editing && app.options_index == 3 {
                    format!("Music Dir      {}", app.opt_edit_buffer)
                } else {
                    format!(
                        "Music Dir      {}",
                        app.opt_music_dirs
                            .first()
                            .map(|s| s.as_str())
                            .unwrap_or("none")
                    )
                },
            ),
            ("⊞", "Smart Queue    press Enter".to_owned()),
            (
                "⊞",
                format!("Theme          {}", theme_label(&app.opt_theme)),
            ),
            ("⊞", format!("Repeat mode    {}", app.repeat_mode.label())),
            ("⊞", eq_label),
            (
                "⊞",
                if app.opt_editing && app.options_index == 8 {
                    format!("EQ preset      {}", app.opt_edit_buffer)
                } else {
                    format!(
                        "EQ preset      {}",
                        eq_preset_name(app, app.eq.preset_index)
                    )
                },
            ),
            ("⊞", format!("Key next       {}", app.key_next)),
            ("⊞", format!("Key prev       {}", app.key_prev)),
            ("⊞", format!("Key mute       {}", app.key_mute)),
            (
                "⊞",
                format!(
                    "Speed          {:.2}x  (h/l adjust · Enter reset)",
                    app.playback_speed
                ),
            ),
            (
                "⊞",
                format!(
                    "Image background  {}  (Minimal tint · h/l toggle)",
                    if app.opt_image_background {
                        "ON"
                    } else {
                        "OFF"
                    }
                ),
            ),
            (
                "⊞",
                format!(
                    "Icons  {}  (nerdfonts · h/l toggle)",
                    if app.opt_icons { "ON" } else { "OFF" }
                ),
            ),
            (
                "⊞",
                format!("Download format  {}  (h/l cycle)", app.opt_download_format),
            ),
            (
                "⊞",
                if app.opt_editing
                    && app.options_index == crate::ui_helpers::DOWNLOAD_DIR_OPTIONS_INDEX
                {
                    format!("Download dir     {}", app.opt_edit_buffer)
                } else {
                    let custom = app
                        .opt_download_dir
                        .as_deref()
                        .is_some_and(|d| !d.trim().is_empty());
                    format!(
                        "Download dir     {}{}",
                        app.effective_download_dir()
                            .as_deref()
                            .map(crate::utils::expand_tilde)
                            .unwrap_or_else(|| "none".to_owned()),
                        if custom { "" } else { "  (music dir)" }
                    )
                },
            ),
            (
                "⊞",
                format!(
                    "Normalize audio  {}  (h/l toggle)",
                    if app.opt_audio_normalize { "ON" } else { "OFF" }
                ),
            ),
            (
                "⊞",
                format!(
                    "Replaygain  {}  (h/l cycle, restart for mpv flag)",
                    app.opt_replaygain_mode
                ),
            ),
            (
                "⊞",
                format!(
                    "Gapless  {}  (h/l toggle)",
                    if app.opt_gapless { "ON" } else { "OFF" }
                ),
            ),
            ("⊞", format!("Fade secs  {}  (h/l 0-10)", app.opt_fade_secs)),
            (
                "⊞",
                format!(
                    "Lyrics source  {}  (h/l cycle: lrc offline, fetched online)",
                    app.opt_lyrics_source.label()
                ),
            ),
            (
                "⊞",
                format!(
                    "UI effects  {}  (h/l toggle tachyonfx)",
                    if app.opt_ui_effects { "ON" } else { "OFF" }
                ),
            ),
            (
                "⊞",
                format!(
                    "Minimal visualizer  {}  (h/l toggle)",
                    if app.opt_minimal_visualizer {
                        "ON"
                    } else {
                        "OFF"
                    }
                ),
            ),
            (
                "⊞",
                format!(
                    "Visualizer source  {}  (h/l toggle fft/simulated)",
                    crate::visualizer::source_label(app.show_fft)
                ),
            ),
            (
                "⊞",
                format!(
                    "Visualizer style  {}  (h/l cycle bars/wave)",
                    app.visualizer_style
                ),
            ),
            (
                "⊞",
                format!(
                    "Cover art  {}  (h/l cycle halfblocks/gradient/kitty/sixel/auto)",
                    app.opt_cover_backend.label()
                ),
            ),
        ];
        rows.into_iter()
            .enumerate()
            .map(|(i, (icon, label))| {
                if i == app.options_index {
                    ListItem::new(Line::from(vec![
                        Span::styled("▶ ", Style::default().fg(anim)),
                        Span::styled(icon.to_string(), Style::default().fg(anim)),
                        Span::raw(" "),
                        Span::styled(
                            label,
                            Style::default()
                                .fg(pal.get_color("text"))
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]))
                } else {
                    ListItem::new(Line::from(vec![
                        Span::styled("  ", Style::default()),
                        Span::styled(icon.to_string(), Style::default().fg(pal.get_color("dim"))),
                        Span::raw(" "),
                        Span::styled(label, Style::default().fg(pal.get_color("muted"))),
                    ]))
                }
            })
            .collect()
    } else if app.active_tab == Tab::Library {
        app.playlists
            .playlists
            .iter()
            .enumerate()
            .flat_map(|(idx, p)| {
                let is_sel = idx == app.playlists.selected_playlist;
                let open = app.playlists.expanded.get(idx).copied().unwrap_or(false);
                let arrow = if open { "▾" } else { "▸" };
                let mut items = vec![if is_sel {
                    ListItem::new(Line::from(vec![
                        Span::styled("▶ ", Style::default().fg(anim)),
                        Span::styled(arrow.to_string(), Style::default().fg(anim)),
                        Span::raw(" "),
                        Span::styled(
                            p.name.as_str(),
                            Style::default()
                                .fg(pal.get_color("text"))
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!("  ·  {} tracks", p.songs.len()),
                            Style::default().fg(pal.get_color("muted")),
                        ),
                    ]))
                } else {
                    ListItem::new(Line::from(vec![
                        Span::raw("  "),
                        Span::styled(
                            arrow.to_string(),
                            Style::default().fg(pal.get_color("muted")),
                        ),
                        Span::raw(" "),
                        Span::styled(p.name.as_str(), Style::default().fg(pal.get_color("text"))),
                        Span::styled(
                            format!("  ·  {} tracks", p.songs.len()),
                            Style::default().fg(pal.get_color("dim")),
                        ),
                    ]))
                }];
                if open {
                    items.extend(p.songs.iter().map(|song| {
                        ListItem::new(Line::from(vec![
                            Span::styled(
                                format!("      {}  ", crate::icons::song_bullet(app.opt_icons)),
                                Style::default().fg(pal.get_color("accent2")),
                            ),
                            Span::styled(
                                song.title.as_str(),
                                Style::default().fg(pal.get_color("text")),
                            ),
                        ]))
                    }));
                }
                items
            })
            .collect()
    } else if app.active_tab == Tab::Albums {
        app.albums
            .results
            .iter()
            .enumerate()
            .flat_map(|(idx, album)| {
                let is_sel = idx == app.albums.selected_result;
                let open = app.albums.expanded.get(idx).copied().unwrap_or(false);
                let arrow = if open { "▾" } else { "▸" };
                let count = if album.needs_expand() {
                    "  ·  playlist".to_owned()
                } else {
                    format!("  ·  {} songs", album.songs.len())
                };
                let mut items = vec![if is_sel {
                    ListItem::new(Line::from(vec![
                        Span::styled("▶ ", Style::default().fg(anim)),
                        Span::styled(arrow.to_string(), Style::default().fg(anim)),
                        Span::raw(" "),
                        Span::styled(
                            album.name.as_str(),
                            Style::default()
                                .fg(pal.get_color("text"))
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(count.clone(), Style::default().fg(pal.get_color("muted"))),
                    ]))
                } else {
                    ListItem::new(Line::from(vec![
                        Span::raw("  "),
                        Span::styled(
                            arrow.to_string(),
                            Style::default().fg(pal.get_color("muted")),
                        ),
                        Span::raw(" "),
                        Span::styled(
                            album.name.as_str(),
                            Style::default().fg(pal.get_color("text")),
                        ),
                        Span::styled(count, Style::default().fg(pal.get_color("dim"))),
                    ]))
                }];
                if open {
                    items.extend(album.songs.iter().map(|song| {
                        ListItem::new(Line::from(vec![
                            Span::styled(
                                format!("      {}  ", crate::icons::song_bullet(app.opt_icons)),
                                Style::default().fg(pal.get_color("accent2")),
                            ),
                            Span::styled(
                                song.title.as_str(),
                                Style::default().fg(pal.get_color("text")),
                            ),
                        ]))
                    }));
                }
                items
            })
            .collect()
    } else if app.active_tab == Tab::Local {
        if app.local.view_mode == crate::model::LocalViewMode::Flat {
            build_local_song_list(
                &app.local.window,
                app.local.selected_song.saturating_sub(app.local.offset),
                focused,
                pal,
                anim,
                &app.multi_select,
            )
        } else {
            let (list, _) = build_organized_local_list(app, focused, pal, anim);
            list
        }
    } else if app.active_tab == Tab::Lyrics {
        build_lyrics_list(app, focused, pal, anim)
    } else {
        build_song_list(
            &app.search.results,
            app.search.selected_result,
            focused,
            pal,
            anim,
            &app.multi_select,
        )
    };
    if app.plugin_ui.allow_lua_ui_changes {
        let mut top: Vec<ListItem> = app
            .plugin_ui
            .inject
            .results_top
            .iter()
            .map(|item| ListItem::new(panel_item_line(item, pal)))
            .collect();
        if !top.is_empty() {
            top.extend(items);
            items = top;
        }
        items.extend(
            app.plugin_ui
                .inject
                .results_bottom
                .iter()
                .map(|item| ListItem::new(panel_item_line(item, pal))),
        );
    }
    let custom_title = app.plugin_ui.active_custom_tab.as_ref().and_then(|id| {
        app.main_tabs.iter().find(|tab| &tab.id == id).map(|tab| {
            let icon = crate::icons::tab(&tab.icon, app.opt_icons);
            if icon.is_empty() {
                format!(" {} ", tab.title)
            } else {
                format!(" ✦  {icon} {} ", tab.title)
            }
        })
    });
    let title = if let Some(title) = custom_title {
        title
    } else {
        let on = app.opt_icons;
        match app.active_tab {
            Tab::Discover => crate::icons::section("RESULTS", crate::icons::nf::MUSIC, on),
            Tab::Albums => crate::icons::section("ALBUM RESULTS", crate::icons::nf::GRID, on),
            Tab::Library => crate::icons::section("PLAYLISTS", crate::icons::nf::LIST, on),
            Tab::Lyrics => crate::icons::section("LYRICS", crate::icons::nf::LIST, on),
            Tab::Options => {
                if let Some(active_id) = &app.plugin_ui.active_tab {
                    if let Some(tab) = app.plugin_ui.tabs.iter().find(|t| &t.id == active_id) {
                        let icon = tab.icon.as_deref().unwrap_or("◌");
                        let icon = crate::icons::tab(icon, on);
                        let icon = if icon.is_empty() {
                            String::new()
                        } else {
                            format!("{icon} ")
                        };
                        format!(" SETTINGS - {icon}{} ", tab.title.to_uppercase())
                    } else {
                        crate::icons::section("SETTINGS", crate::icons::nf::GEAR, on)
                    }
                } else {
                    crate::icons::section("SETTINGS", crate::icons::nf::GEAR, on)
                }
            }
            Tab::Local => {
                let mut t = format!(
                    "{} LOCAL LIBRARY - sort: {} ",
                    if on {
                        format!(" {} ", crate::icons::nf::FOLDER)
                    } else {
                        String::new()
                    },
                    app.local.sort_mode.label()
                );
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
                    t.push_str(&format!(" - filters: {}", filters.join(", ")));
                }
                if app.local.view_mode == crate::model::LocalViewMode::Organized {
                    let folder = if on {
                        format!(" {}  ", crate::icons::nf::FOLDER)
                    } else {
                        " ".to_string()
                    };
                    match app.local.nav_level {
                        crate::model::LocalNavLevel::Artists => t.push_str(" ❯ Artists"),
                        crate::model::LocalNavLevel::Albums => {
                            if let Some(artist) = &app.local.nav_artist {
                                t = format!("{folder}LOCAL LIBRARY ❯ {} ❯ Albums", artist);
                            }
                        }
                        crate::model::LocalNavLevel::Songs => {
                            if let Some(artist) = &app.local.nav_artist {
                                if let Some(album) = &app.local.nav_album {
                                    t = format!(
                                        "{folder}LOCAL LIBRARY ❯ {} ❯ {} ❯ Songs",
                                        artist, album
                                    );
                                }
                            }
                        }
                    }
                }
                t
            }
        }
    };
    let border_color = match app.active_tab {
        Tab::Options => pal.get_color("accent2"),
        _ => {
            if focused {
                anim
            } else {
                pal.get_color("dim")
            }
        }
    };
    let mut state = ListState::default();
    // injected rows sit above the real items, expanded children between headers:
    // the widget index must count rendered rows, not logical ordinals
    let inject_top = if app.plugin_ui.allow_lua_ui_changes {
        app.plugin_ui.inject.results_top.len()
    } else {
        0
    };
    let selected_idx = match app.active_tab {
        Tab::Options => inject_top + app.options_index,
        Tab::Library => {
            inject_top
                + app
                    .playlists
                    .playlists
                    .iter()
                    .enumerate()
                    .take(app.playlists.selected_playlist)
                    .map(|(idx, playlist)| {
                        1 + if app.playlists.expanded.get(idx).copied().unwrap_or(false) {
                            playlist.songs.len()
                        } else {
                            0
                        }
                    })
                    .sum::<usize>()
        }
        Tab::Albums => {
            inject_top
                + app
                    .albums
                    .results
                    .iter()
                    .enumerate()
                    .take(app.albums.selected_result)
                    .map(|(idx, album)| {
                        1 + if app.albums.expanded.get(idx).copied().unwrap_or(false) {
                            album.songs.len()
                        } else {
                            0
                        }
                    })
                    .sum::<usize>()
        }
        Tab::Lyrics => {
            inject_top
                + crate::lyrics::current_line_index(&app.lyrics.lines, app.playback_pos)
                    .unwrap_or(0)
        }
        Tab::Local => {
            inject_top
                + if app.local.view_mode == crate::model::LocalViewMode::Flat {
                    app.local.selected_song.saturating_sub(app.local.offset)
                } else {
                    app.local.selected_nav_idx
                }
        }
        _ => inject_top + app.search.selected_result,
    };
    state.select(Some(selected_idx));
    let list = List::new(items)
        .block(
            Block::default()
                .title(Span::styled(
                    title,
                    Style::default()
                        .fg(border_color)
                        .add_modifier(Modifier::BOLD),
                ))
                .borders(block_borders(app))
                .border_style(Style::default().fg(border_color)),
        )
        .highlight_spacing(ratatui::widgets::HighlightSpacing::Always);
    frame.render_stateful_widget(list, area, &mut state);
}
fn build_song_list(
    songs: &[Song],
    selected: usize,
    focused: bool,
    pal: &Palette,
    anim: Color,
    marked: &std::collections::HashSet<String>,
) -> Vec<ListItem<'static>> {
    songs
        .iter()
        .enumerate()
        .map(|(idx, song)| {
            let is_sel = idx == selected && focused;
            let is_marked = marked.contains(&song.id);
            let cursor = if is_sel { "▶ " } else { "  " };
            let mark = if is_marked { "✓" } else { " " };
            let mark_color = if is_marked {
                pal.get_color("ok")
            } else {
                pal.get_color("dim")
            };
            let title_line = if is_sel {
                Line::from(vec![
                    Span::styled(cursor, Style::default().fg(anim)),
                    Span::styled(
                        mark,
                        Style::default().fg(mark_color).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        song.title.clone(),
                        Style::default().fg(anim).add_modifier(Modifier::BOLD),
                    ),
                ])
            } else {
                Line::from(vec![
                    Span::styled(cursor, Style::default()),
                    Span::styled(
                        mark,
                        Style::default().fg(mark_color).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        song.title.clone(),
                        Style::default().fg(if is_marked {
                            pal.get_color("ok")
                        } else {
                            pal.get_color("text")
                        }),
                    ),
                ])
            };
            let sub_color = if is_sel {
                pal.get_color("accent3")
            } else {
                pal.get_color("muted")
            };
            let sub_line = Line::from(vec![
                Span::styled(
                    "    ◦ ".to_string(),
                    Style::default().fg(pal.get_color("dim")),
                ),
                Span::styled(song.subtitle(), Style::default().fg(sub_color)),
            ]);
            ListItem::new(vec![title_line, sub_line])
        })
        .collect()
}
fn build_local_song_list<'a>(
    songs: &'a [crate::model::LocalSong],
    selected: usize,
    focused: bool,
    pal: &'a Palette,
    anim: Color,
    marked: &std::collections::HashSet<String>,
) -> Vec<ListItem<'a>> {
    songs
        .iter()
        .enumerate()
        .map(|(idx, song)| {
            let is_sel = idx == selected && focused;
            let is_marked = marked.contains(&song.path);
            let cursor = if is_sel { "▶ " } else { "  " };
            let mark = if is_marked { "✓" } else { " " };
            let mark_color = if is_marked {
                pal.get_color("ok")
            } else {
                pal.get_color("dim")
            };
            let title_line = if is_sel {
                Line::from(vec![
                    Span::styled(cursor, Style::default().fg(anim)),
                    Span::styled(
                        mark,
                        Style::default().fg(mark_color).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        song.title.as_str(),
                        Style::default().fg(anim).add_modifier(Modifier::BOLD),
                    ),
                ])
            } else {
                Line::from(vec![
                    Span::styled(cursor, Style::default()),
                    Span::styled(
                        mark,
                        Style::default().fg(mark_color).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        song.title.as_str(),
                        Style::default().fg(if is_marked {
                            pal.get_color("ok")
                        } else {
                            pal.get_color("text")
                        }),
                    ),
                ])
            };
            let sub_color = if is_sel {
                pal.get_color("accent3")
            } else {
                pal.get_color("muted")
            };
            let subtitle = format!(
                "{} • {} • {} • {} • {}",
                song.artist,
                song.album,
                song.genre,
                song.year
                    .map(|y| y.to_string())
                    .unwrap_or_else(|| "----".to_owned()),
                format_time(song.duration)
            );
            let sub_line = Line::from(vec![
                Span::styled(
                    "    ◦ ".to_string(),
                    Style::default().fg(pal.get_color("dim")),
                ),
                Span::styled(subtitle, Style::default().fg(sub_color)),
            ]);
            ListItem::new(vec![title_line, sub_line])
        })
        .collect()
}
fn build_organized_local_list<'a>(
    app: &'a App,
    focused: bool,
    pal: &'a Palette,
    anim: Color,
) -> (Vec<ListItem<'a>>, Option<usize>) {
    match app.local.nav_level {
        crate::model::LocalNavLevel::Artists => {
            let mut artists: Vec<String> =
                app.local.window.iter().map(|s| s.artist.clone()).collect();
            artists.sort_by(|a, b| natural_compare(a, b));
            artists.dedup();
            let items = artists
                .into_iter()
                .enumerate()
                .map(|(idx, artist)| {
                    let is_sel = idx == app.local.selected_nav_idx && focused;
                    let line = if is_sel {
                        Line::from(vec![
                            Span::styled("▶ ", Style::default().fg(anim)),
                            Span::styled(
                                artist,
                                Style::default().fg(anim).add_modifier(Modifier::BOLD),
                            ),
                        ])
                    } else {
                        Line::from(vec![
                            Span::raw("  "),
                            Span::styled(artist, Style::default().fg(pal.get_color("text"))),
                        ])
                    };
                    ListItem::new(line)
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
                .enumerate()
                .map(|(idx, album)| {
                    let is_sel = idx == app.local.selected_nav_idx && focused;
                    let line = if is_sel {
                        Line::from(vec![
                            Span::styled("▶ ", Style::default().fg(anim)),
                            Span::styled(
                                album,
                                Style::default().fg(anim).add_modifier(Modifier::BOLD),
                            ),
                        ])
                    } else {
                        Line::from(vec![
                            Span::raw("  "),
                            Span::styled(album, Style::default().fg(pal.get_color("text"))),
                        ])
                    };
                    ListItem::new(line)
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
                .enumerate()
                .map(|(idx, song)| {
                    let is_sel = idx == app.local.selected_nav_idx && focused;
                    let title_line = if is_sel {
                        Line::from(vec![
                            Span::styled("▶ ", Style::default().fg(anim)),
                            Span::styled(
                                song.title.as_str(),
                                Style::default().fg(anim).add_modifier(Modifier::BOLD),
                            ),
                        ])
                    } else {
                        Line::from(vec![
                            Span::raw("  "),
                            Span::styled(
                                song.title.as_str(),
                                Style::default().fg(pal.get_color("text")),
                            ),
                        ])
                    };
                    let sub_color = if is_sel {
                        pal.get_color("accent3")
                    } else {
                        pal.get_color("dim")
                    };
                    let subtitle = format!(
                        "{} • {} • {}",
                        song.artist,
                        song.album,
                        format_time(song.duration)
                    );
                    let sub_line = Line::from(vec![
                        Span::styled(
                            "    ◦ ".to_string(),
                            Style::default().fg(pal.get_color("dim")),
                        ),
                        Span::styled(subtitle, Style::default().fg(sub_color)),
                    ]);
                    ListItem::new(vec![title_line, sub_line])
                })
                .collect();
            (items, Some(app.local.selected_nav_idx))
        }
    }
}
fn build_lyrics_list(
    app: &App,
    focused: bool,
    pal: &Palette,
    anim: Color,
) -> Vec<ListItem<'static>> {
    if app.lyrics.loading {
        return vec![dim_item("Loading lyrics...", pal)];
    }
    if app.current_song.is_none() {
        return vec![dim_item("Nothing playing", pal)];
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
                let is_sel = is_current && focused;
                let style = if is_current {
                    Style::default().fg(anim).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(pal.get_color("text"))
                };
                let prefix = if is_sel { "▶ " } else { "  " };
                let prefix_style = if is_current {
                    Style::default().fg(anim)
                } else {
                    Style::default().fg(pal.get_color("dim"))
                };
                ListItem::new(Line::from(vec![
                    Span::styled(prefix, prefix_style),
                    Span::styled(text.clone(), style),
                ]))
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
    vec![dim_item("No lyrics found", pal)]
}
