use super::*;

pub(super) fn draw_search(frame: &mut Frame, app: &App, pal: &Palette, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let active_query = if app.active_tab == Tab::Albums {
        app.albums.search_query.as_str()
    } else {
        app.search.query.as_str()
    };
    let prompt = if app.active_tab == Tab::Lyrics {
        "current track lyrics...".to_owned()
    } else if app.active_tab == Tab::Local {
        "local files...".to_owned()
    } else {
        format!(
            "{}...",
            search_source_label(&app.opt_source, &app.opt_custom_sources)
        )
    };
    let label_color = if app.search_mode {
        pal.get_color("info")
    } else {
        pal.get_color("muted")
    };
    let mut spans = vec![Span::styled(
        "  Search ",
        Style::default()
            .fg(label_color)
            .add_modifier(Modifier::BOLD),
    )];
    if active_query.is_empty() && !app.search_mode {
        spans.push(Span::styled(
            prompt,
            Style::default()
                .fg(pal.get_color("dim"))
                .add_modifier(Modifier::ITALIC),
        ));
    } else {
        spans.push(Span::styled(
            active_query.to_owned(),
            Style::default()
                .fg(pal.get_color("info"))
                .add_modifier(Modifier::BOLD),
        ));
        if app.search_mode {
            spans.push(Span::styled(
                "█",
                Style::default().fg(pal.get_color("info")),
            ));
        }
    }
    let rect = Rect::new(area.x, area.y, area.width, 1);
    frame.render_widget(Paragraph::new(Line::from(spans)), rect);
}
