use super::eq::draw_eq_panel;
use super::*;

fn control_hint(key: &str, action: &str, pal: &Palette) -> ListItem<'static> {
    ListItem::new(Line::from(vec![
        Span::styled(
            format!(" {key:<10}"),
            Style::default()
                .fg(pal.get_color("accent3"))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            action.to_owned(),
            Style::default().fg(pal.get_color("muted")),
        ),
    ]))
}

pub(super) fn draw_queue_panel(
    frame: &mut Frame,
    app: &App,
    pal: &Palette,
    anim: Color,
    area: Rect,
) {
    let focused = app.focus == Focus::Queue;
    let mut selected = None;
    let mut highlight = Style::default();
    let mut empty_state: Option<(String, String)> = None;
    let mut items: Vec<ListItem> =
        if app.plugin_ui.active_tab.is_some() || app.plugin_ui.active_custom_tab.is_some() {
            let plugin_items: Vec<ListItem> = app
                .plugin_ui
                .panels
                .iter()
                .filter(|p| p.target == Some(crate::plugins::PluginPanelTarget::Queue))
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
                    "No queue panels".to_owned(),
                    "Plugins can add content here with target queue".to_owned(),
                ));
                Vec::new()
            } else {
                plugin_items
            }
        } else if app.active_tab == Tab::Options {
            if app.options_index == 7 || app.options_index == 8 {
                draw_eq_panel(frame, app, pal, anim, area);
                return;
            }
            vec![
                control_hint("j / k", "navigate options", pal),
                control_hint("h / l", "change value", pal),
                control_hint("Enter", "run action", pal),
                ListItem::new(Line::from(Span::styled(
                    " On key rows, h / l cycle the key",
                    Style::default().fg(pal.get_color("muted")),
                ))),
                control_hint("s", "save config", pal),
                control_hint("r", "toggle repeat", pal),
                dim_item("", pal),
                dim_item(" Restart after socket changes.", pal),
            ]
        } else if app.active_tab == Tab::Library {
            let song_count = app
                .playlists
                .playlists
                .get(app.playlists.selected_playlist)
                .map(|p| p.songs.len())
                .unwrap_or(0);
            let mut rows: Vec<ListItem> = app
                .playlists
                .playlists
                .get(app.playlists.selected_playlist)
                .map(|p| {
                    p.songs
                        .iter()
                        .enumerate()
                        .map(|(idx, song)| {
                            ListItem::new(Line::from(vec![
                                Span::styled(
                                    format!("{:>2}  ", idx + 1),
                                    Style::default().fg(pal.get_color("dim")),
                                ),
                                Span::styled(
                                    song.title.as_str(),
                                    Style::default().fg(pal.get_color("text")),
                                ),
                            ]))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if rows.is_empty() {
                rows.push(dim_item(" Playlist is empty", pal));
            } else {
                selected = Some(
                    app.playlists
                        .selected_song
                        .min(song_count.saturating_sub(1)),
                );
                if focused {
                    highlight = selected_row_style(anim);
                }
            }
            rows.push(dim_item("", pal));
            rows.push(dim_item(" Enter play  d delete  c menu", pal));
            if !app.recently_played.is_empty() {
                rows.push(dim_item("", pal));
                rows.push(ListItem::new(Span::styled(
                    " Recently played",
                    Style::default()
                        .fg(pal.get_color("accent3"))
                        .add_modifier(Modifier::BOLD),
                )));
                rows.extend(app.recently_played.iter().take(5).map(|song| {
                    ListItem::new(Line::from(vec![
                        Span::raw("  "),
                        Span::styled(
                            song.title.as_str(),
                            Style::default().fg(pal.get_color("muted")),
                        ),
                    ]))
                }));
            }
            rows
        } else if app.active_tab == Tab::Albums {
            let needs_expand = app
                .albums
                .results
                .get(app.albums.selected_result)
                .map(|a| a.needs_expand())
                .unwrap_or(false);
            let expanding = app.albums.expanding_index.is_some();
            let song_count = app
                .albums
                .results
                .get(app.albums.selected_result)
                .map(|a| a.songs.len())
                .unwrap_or(0);
            let mut rows: Vec<ListItem> = app
                .albums
                .results
                .get(app.albums.selected_result)
                .map(|a| {
                    a.songs
                        .iter()
                        .enumerate()
                        .map(|(idx, song)| {
                            ListItem::new(Line::from(vec![
                                Span::styled(
                                    format!("{:>2}  ", idx + 1),
                                    Style::default().fg(pal.get_color("dim")),
                                ),
                                Span::styled(
                                    song.title.as_str(),
                                    Style::default().fg(pal.get_color("text")),
                                ),
                            ]))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !rows.is_empty() {
                selected = Some(app.albums.selected_song.min(song_count.saturating_sub(1)));
                if focused {
                    highlight = selected_row_style(anim);
                }
            }
            rows.push(dim_item("", pal));
            if expanding {
                rows.push(dim_item(" Expanding playlist...", pal));
            } else if needs_expand {
                rows.push(dim_item(" e expand playlist", pal));
            } else if song_count > 0 {
                rows.push(dim_item(" Enter play  c menu", pal));
            } else {
                rows.push(dim_item(" No songs in this album", pal));
            }
            rows
        } else if app.queue.is_empty() {
            empty_state = Some((
                "Queue is empty".to_owned(),
                "Press Enter to play".to_owned(),
            ));
            Vec::new()
        } else {
            selected = Some(app.selected_queue.min(app.queue.len() - 1));
            if focused {
                highlight = selected_row_style(anim);
            }
            app.queue
                .iter()
                .enumerate()
                .map(|(idx, song)| {
                    let num = format!("{:>2}  ", idx + 1);
                    ListItem::new(Line::from(vec![
                        Span::styled(num, Style::default().fg(pal.get_color("dim"))),
                        Span::styled(
                            song.title.as_str(),
                            Style::default().fg(pal.get_color("muted")),
                        ),
                    ]))
                })
                .collect()
        };
    let inject_top = if app.plugin_ui.allow_lua_ui_changes {
        app.plugin_ui.inject.queue_top.len()
    } else {
        0
    };
    if inject_top > 0 {
        let mut top: Vec<ListItem> = app
            .plugin_ui
            .inject
            .queue_top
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
                .queue_bottom
                .iter()
                .map(|item| ListItem::new(panel_item_line(item, pal))),
        );
    }
    let queue_title =
        if app.plugin_ui.active_tab.is_some() || app.plugin_ui.active_custom_tab.is_some() {
            " Queue "
        } else {
            match app.active_tab {
                Tab::Library => " Playlist Songs ",
                Tab::Albums => " Album Songs ",
                Tab::Options => " Help ",
                _ => " Queue ",
            }
        };
    let border_color = if focused { anim } else { pal.get_color("dim") };
    let title_color = if focused {
        anim
    } else {
        pal.get_color("muted")
    };
    let block = panel_block(app, panel_title(queue_title, title_color), border_color);
    if let Some((state_title, state_hint)) = empty_state
        && items.is_empty()
    {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        draw_centered_state(frame, inner, &state_title, &state_hint, pal);
        return;
    }
    let mut state = ListState::default();
    if let Some(idx) = selected {
        state.select(Some(idx + inject_top));
    }
    let list = List::new(items).block(block).highlight_style(highlight);
    frame.render_stateful_widget(list, area, &mut state);
}
