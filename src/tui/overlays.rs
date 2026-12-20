use super::plugins_panel::draw_plugin_panels;
use super::*;
use crate::actions;

fn dialog_block<'a>(title: Line<'a>, border: Color) -> Block<'a> {
    Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
        .padding(Padding::horizontal(1))
}

pub(super) fn draw_overlays(frame: &mut Frame, app: &App, pal: &Palette, anim: Color, size: Rect) {
    draw_plugin_panels(frame, app, pal, anim, size);
    let msg = app.shown_message();
    if !msg.is_empty() {
        let area = notice_rect(msg, size);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(msg)
                .block(dialog_block(panel_title(" Notice ", anim), anim))
                .style(Style::default().fg(pal.get_color("text")))
                .alignment(Alignment::Center),
            area,
        );
    }
    if app.local.tag_editor_open {
        let area = centered_rect(70, 32, size);
        frame.render_widget(Clear, area);
        let song = app.local.tag_editor_song.as_ref();
        let lines = vec![
            Line::from(vec![
                Span::styled("Field  ", Style::default().fg(pal.get_color("muted"))),
                Span::styled(
                    app.local.tag_editor_field.label(),
                    Style::default().fg(anim).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled("> ", Style::default().fg(anim)),
                Span::styled(
                    app.local.tag_edit_buffer.as_str(),
                    Style::default()
                        .fg(pal.get_color("text"))
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                song.map(|s| {
                    format!(
                        "{} - {} - {} - {} - {}",
                        s.title,
                        s.artist,
                        s.album,
                        s.genre,
                        s.year
                            .map(|y| y.to_string())
                            .unwrap_or_else(|| "----".to_owned())
                    )
                })
                .unwrap_or_default(),
                Style::default().fg(pal.get_color("muted")),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "Tab: next field   Enter: save and close   Esc: cancel",
                Style::default().fg(pal.get_color("dim")),
            )),
        ];
        frame.render_widget(
            Paragraph::new(lines).block(dialog_block(panel_title(" Tag Editor ", anim), anim)),
            area,
        );
    }
    if app.playlists.context_open {
        let menu_w = if app.active_tab == Tab::Library && app.focus == Focus::Results {
            74
        } else {
            44
        };
        let area = centered_rect(menu_w, 32, size);
        frame.render_widget(Clear, area);
        let options: &[&str] = if app.active_tab == Tab::Library && app.focus == Focus::Results {
            &[
                "Import playlist  (~/.config/rs-pug/import_playlist.json)",
                "Export selected playlist",
            ]
        } else if app.active_tab == Tab::Local {
            &[
                "Add to playlist",
                "Create new playlist",
                "Remove from queue",
            ]
        } else {
            &[
                "Add to selected playlist",
                "Create new playlist",
                "Download song",
                "Remove from queue",
                "Remove from playlist",
            ]
        };
        let items: Vec<ListItem> = options
            .iter()
            .map(|option| {
                ListItem::new(Line::from(Span::styled(
                    format!(" {option} "),
                    Style::default().fg(pal.get_color("text")),
                )))
            })
            .collect();
        let title = if app.playlists.adding_song {
            " Select Playlist "
        } else {
            " Song Menu "
        };
        let block =
            dialog_block(panel_title(title, anim), anim).title_bottom(Line::from(Span::styled(
                " Enter select   Esc close ",
                Style::default().fg(pal.get_color("dim")),
            )));
        let mut state = ListState::default();
        if !options.is_empty() {
            state.select(Some(
                app.playlists
                    .context_index
                    .min(options.len().saturating_sub(1)),
            ));
        }
        let menu = List::new(items)
            .block(block)
            .highlight_style(selected_row_style(anim));
        frame.render_stateful_widget(menu, area, &mut state);
    }
    if app.playlists.confirm_delete {
        let area = centered_rect(54, 26, size);
        frame.render_widget(Clear, area);
        let text = format!(
            "Delete playlist \"{}\"?\n\ny / Enter  confirm\nn / Esc    cancel",
            app.playlists.delete_name,
        );
        frame.render_widget(
            Paragraph::new(text)
                .block(dialog_block(
                    panel_title(" Confirm Delete ", pal.get_color("warn")),
                    pal.get_color("warn"),
                ))
                .style(Style::default().fg(pal.get_color("text")))
                .alignment(Alignment::Center),
            area,
        );
    }
    if app.local.scanning {
        let area = centered_rect(40, 14, size);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new("Scanning library...")
                .block(dialog_block(Line::default(), anim))
                .style(
                    Style::default()
                        .fg(pal.get_color("text"))
                        .add_modifier(Modifier::BOLD),
                )
                .alignment(Alignment::Center),
            area,
        );
    }
    if app.help_open {
        let area = centered_rect(74, 80, size);
        frame.render_widget(Clear, area);
        let commands = actions::all_commands();
        let items: Vec<ListItem> = commands
            .iter()
            .map(|cmd| {
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{:<20}", cmd.name),
                        Style::default().fg(pal.get_color("text")),
                    ),
                    Span::styled(cmd.hint, Style::default().fg(pal.get_color("muted"))),
                ]))
            })
            .collect();
        let block = dialog_block(panel_title(" Commands ", anim), anim).title_bottom(Line::from(
            Span::styled(
                " q / Esc / ? close   (or type after :) ",
                Style::default().fg(pal.get_color("dim")),
            ),
        ));
        frame.render_widget(List::new(items).block(block), area);
    }
    if app.palette_open {
        let area = centered_rect(60, 50, size);
        frame.render_widget(Clear, area);
        let matches = actions::filter_commands(&app.palette_query);
        let chunks = Layout::vertical([Constraint::Length(3), Constraint::Min(3)]).split(area);
        let query_line = Line::from(vec![
            Span::styled(":", Style::default().fg(anim).add_modifier(Modifier::BOLD)),
            Span::raw(" "),
            Span::styled(
                app.palette_query.as_str(),
                Style::default().fg(pal.get_color("text")),
            ),
            Span::styled("█", Style::default().fg(anim)),
        ]);
        frame.render_widget(
            Paragraph::new(query_line)
                .block(dialog_block(panel_title(" Command Palette ", anim), anim)),
            chunks[0],
        );
        let items: Vec<ListItem> = if matches.is_empty() {
            vec![dim_item("No matching commands", pal)]
        } else {
            matches
                .iter()
                .map(|cmd| {
                    ListItem::new(Line::from(vec![
                        Span::styled(cmd.name, Style::default().fg(pal.get_color("text"))),
                        Span::raw("  "),
                        Span::styled(cmd.hint, Style::default().fg(pal.get_color("muted"))),
                    ]))
                })
                .collect()
        };
        let mut state = ListState::default();
        if !matches.is_empty() {
            state.select(Some(
                app.palette_selected.min(matches.len().saturating_sub(1)),
            ));
        }
        let block = dialog_block(Line::default(), pal.get_color("dim")).title_bottom(Line::from(
            Span::styled(
                " Up/Down move   Enter run   Esc close ",
                Style::default().fg(pal.get_color("dim")),
            ),
        ));
        let list = List::new(items)
            .block(block)
            .highlight_style(selected_row_style(anim));
        frame.render_stateful_widget(list, chunks[1], &mut state);
    }
}
