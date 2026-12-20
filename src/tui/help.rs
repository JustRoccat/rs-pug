use super::*;

// Status row
pub(super) fn has_status_content(app: &App) -> bool {
    app.ui_layout.show_statusbar
        && (!app.plugin_ui.warnings.is_empty() || !app.plugin_ui.inject.statusbar_extra.is_empty())
}

pub(super) fn draw_help(frame: &mut Frame, app: &App, pal: &Palette, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let warn = !app.plugin_ui.warnings.is_empty();
    let title = app
        .ui_layout
        .statusbar_title
        .clone()
        .unwrap_or_else(|| " Status ".to_owned());
    let title_color = if warn {
        pal.get_color("warn")
    } else {
        pal.get_color("muted")
    };
    let mut spans = vec![Span::styled(
        title,
        Style::default()
            .fg(title_color)
            .add_modifier(Modifier::BOLD),
    )];
    let mut has_content = false;
    if let Some(warning) = app.plugin_ui.warnings.back() {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            "WARN",
            Style::default()
                .fg(pal.get_color("warn"))
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::raw("  "));
        spans.push(Span::styled(
            warning.as_str(),
            Style::default().fg(pal.get_color("warn")),
        ));
        has_content = true;
    }
    for item in &app.plugin_ui.inject.statusbar_extra {
        if has_content {
            spans.push(Span::raw("  "));
        }
        spans.extend(panel_item_line(item, pal).spans);
        has_content = true;
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

pub(super) fn draw_custom_sections(
    frame: &mut Frame,
    app: &App,
    pal: &Palette,
    anim: Color,
    position: &str,
    area: Rect,
) {
    if !app.plugin_ui.allow_lua_ui_changes {
        return;
    }
    let sections: Vec<_> = app
        .plugin_ui
        .custom_sections
        .iter()
        .filter(|section| {
            section.position == position
                && !app
                    .plugin_ui
                    .hidden_sections
                    .iter()
                    .any(|id| id == &section.id)
        })
        .collect();
    if sections.is_empty() {
        return;
    }
    let height = sections
        .iter()
        .map(|section| section.height.unwrap_or(3))
        .max()
        .unwrap_or(3)
        .min(area.height);
    if height == 0 {
        return;
    }
    let y = match position {
        "above_player" => area.y,
        "below_player" => area.y + area.height.saturating_sub(height),
        _ => area.y,
    };
    let count = sections.len() as u16;
    let each_width = (area.width / count.max(1)).max(1);
    let mut left_x = area.x;
    let mut right_end = area.x + area.width;
    for (idx, section) in sections.iter().enumerate() {
        let width = section.width.unwrap_or(each_width).min(area.width);
        let x = match position {
            "right" => {
                right_end = right_end.saturating_sub(width);
                right_end.max(area.x)
            }
            "left" => {
                let x = left_x;
                left_x = left_x.saturating_add(width);
                x
            }
            _ => area.x + (idx as u16).saturating_mul(each_width),
        };
        let section_area = Rect::new(
            x,
            y,
            width.min(area.width.saturating_sub(x.saturating_sub(area.x))),
            height,
        );
        if section_area.width == 0 || section_area.height == 0 {
            continue;
        }
        let rows: Vec<Line> = app
            .plugin_ui
            .section_items
            .get(&section.id)
            .map(|items| {
                items
                    .iter()
                    .map(|item| panel_item_line(item, pal))
                    .collect()
            })
            .unwrap_or_default();
        let title = section.title.as_deref().unwrap_or(&section.id);
        let border_color = section
            .border
            .as_deref()
            .map(|name| pal.get_color(name))
            .unwrap_or(anim);
        let borders = if section.no_border.unwrap_or(false) || !app.ui_layout.show_borders {
            Borders::NONE
        } else {
            Borders::ALL
        };
        let block = Block::default()
            .title(panel_title(format!(" {title} "), anim))
            .borders(borders)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_color));
        frame.render_widget(Clear, section_area);
        frame.render_widget(Paragraph::new(rows).block(block), section_area);
    }
}
