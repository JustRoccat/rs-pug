use super::*;

pub(super) fn draw_tabs(
    frame: &mut Frame,
    app: &App,
    pal: &Palette,
    anim: Color,
    anim2: Color,
    area: Rect,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let (defs, active) = tab_defs_and_active(app);
    let brand = crate::ui_helpers::tabs_brand(app);
    let mut spans = vec![Span::styled(
        format!(" {brand} "),
        Style::default().fg(anim2).add_modifier(Modifier::BOLD),
    )];
    for (i, (icon, label)) in defs.iter().enumerate() {
        let text = crate::ui_helpers::tab_display_text(icon, label);
        let style = if i == active {
            Style::default()
                .fg(anim)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::default().fg(pal.get_color("muted"))
        };
        spans.push(Span::styled(format!(" {text} "), style));
    }
    let tabs_line = Line::from(spans);
    let rule = Line::from(Span::styled(
        "─".repeat(area.width as usize),
        Style::default().fg(pal.get_color("dim")),
    ));
    let rows = if app.ui_layout.tab_bar_position == "bottom" {
        vec![rule, tabs_line]
    } else {
        vec![tabs_line, rule]
    };
    let rect = Rect::new(area.x, area.y, area.width, area.height.min(2));
    frame.render_widget(Paragraph::new(rows), rect);
}

pub(super) fn draw_tabs_vertical(
    frame: &mut Frame,
    app: &App,
    pal: &Palette,
    anim: Color,
    area: Rect,
) {
    let (defs, active) = tab_defs_and_active(app);
    let items: Vec<ListItem> = defs
        .iter()
        .enumerate()
        .map(|(i, (icon, label))| {
            let number = i + 1;
            let shortcut = if number <= 8 {
                format!("{number:>2}  ")
            } else {
                "    ".to_owned()
            };
            let text = crate::ui_helpers::tab_display_text(icon, label);
            ListItem::new(Line::from(vec![
                Span::styled(shortcut, Style::default().fg(pal.get_color("dim"))),
                Span::styled(text, Style::default().fg(pal.get_color("muted"))),
            ]))
        })
        .collect();
    let title = app
        .ui_layout
        .tabs_title
        .clone()
        .unwrap_or_else(|| " Tabs ".to_owned());
    let list = List::new(items)
        .block(panel_frame(app, panel_title(title, anim), anim))
        .highlight_style(selected_row_style(anim));
    let mut state = ListState::default();
    if !defs.is_empty() {
        state.select(Some(active.min(defs.len() - 1)));
    }
    frame.render_stateful_widget(list, area, &mut state);
}
