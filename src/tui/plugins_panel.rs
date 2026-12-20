use super::*;

pub(super) fn draw_plugin_panels(
    frame: &mut Frame,
    app: &App,
    pal: &Palette,
    anim: Color,
    size: Rect,
) {
    if app.plugin_ui.panels.is_empty() {
        return;
    }
    draw_overlay_panels(frame, app, pal, anim, size);
    draw_edge_panels(frame, app, pal, anim, size, true);
    draw_edge_panels(frame, app, pal, anim, size, false);
}
fn panel_rows(panel: &crate::plugins::PluginPanel, pal: &Palette) -> Vec<Line<'static>> {
    if !panel.items.is_empty() {
        panel
            .items
            .iter()
            .map(|item| panel_item_line(item, pal))
            .collect()
    } else {
        panel
            .lines
            .iter()
            .map(|line| {
                Line::from(Span::styled(
                    line.clone(),
                    Style::default().fg(pal.get_color("text")),
                ))
            })
            .collect()
    }
}
fn panel_chrome(
    panel: &crate::plugins::PluginPanel,
    app: &App,
    pal: &Palette,
    anim: Color,
) -> (Borders, Color, String) {
    let border_color = panel
        .border
        .as_deref()
        .map(|name| pal.get_color(name))
        .unwrap_or(anim);
    let borders = if panel.no_border.unwrap_or(false) || !app.ui_layout.show_borders {
        Borders::NONE
    } else {
        Borders::ALL
    };
    let title = match &panel.subtitle {
        Some(sub) => format!(" {} - {sub} ", panel.title),
        None => format!(" {} ", panel.title),
    };
    (borders, border_color, title)
}
fn overlay_area(
    panel: &crate::plugins::PluginPanel,
    lines: &[Line],
    size: Rect,
    y: u16,
    bottom_offset: u16,
) -> Option<Rect> {
    let max_lines = panel.height.unwrap_or(10).clamp(1, 20) as usize;
    let shown = lines.len().clamp(1, max_lines) as u16;
    let content_width = lines
        .iter()
        .map(|line| line.width() as u16)
        .max()
        .unwrap_or(0)
        .max(panel.title.chars().count() as u16)
        .min(size.width.saturating_sub(8));
    let default_w = (content_width + 4)
        .max(20)
        .min(size.width.saturating_sub(2));
    let w = panel
        .width
        .unwrap_or(default_w)
        .max(10)
        .min(size.width.saturating_sub(2));
    let h = (shown + 2).min(size.height.saturating_sub(y.saturating_sub(size.y) + 1));
    if h < 3 || w < 10 {
        return None;
    }
    let x = match panel.position.as_deref().unwrap_or("top_right") {
        "top_left" | "bottom_left" => size.x + 1,
        _ => size.x + size.width.saturating_sub(w + 1),
    };
    let y = match panel.position.as_deref().unwrap_or("top_right") {
        "bottom_right" | "bottom_left" => size
            .y
            .saturating_add(size.height.saturating_sub(h + 1 + bottom_offset)),
        _ => y,
    };
    Some(Rect::new(x, y, w, h))
}
fn draw_overlay_panels(frame: &mut Frame, app: &App, pal: &Palette, anim: Color, size: Rect) {
    let mut y = size.y + 1;
    let mut bottom_offset = 0u16;
    for panel in app
        .plugin_ui
        .panels
        .iter()
        .filter(|p| p.target == Some(crate::plugins::PluginPanelTarget::Overlay))
    {
        let item_lines = panel_rows(panel, pal);
        let Some(area) = overlay_area(panel, &item_lines, size, y, bottom_offset) else {
            continue;
        };
        let max_lines = panel.height.unwrap_or(10).clamp(1, 20) as usize;
        let rows: Vec<Line> = item_lines.into_iter().take(max_lines).collect();
        let (borders, border_color, title) = panel_chrome(panel, app, pal, anim);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(rows).block(
                Block::default()
                    .title(Span::styled(
                        title,
                        Style::default()
                            .fg(border_color)
                            .add_modifier(Modifier::BOLD),
                    ))
                    .borders(borders)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(border_color)),
            ),
            area,
        );
        if panel.position.as_deref() == Some("bottom_right")
            || panel.position.as_deref() == Some("bottom_left")
        {
            bottom_offset = bottom_offset.saturating_add(area.height + 1);
            continue;
        }
        y = y.saturating_add(area.height + 1);
        if y >= size.y + size.height.saturating_sub(3) {
            break;
        }
    }
}
fn draw_edge_panels(
    frame: &mut Frame,
    app: &App,
    pal: &Palette,
    anim: Color,
    size: Rect,
    header: bool,
) {
    let target = if header {
        crate::plugins::PluginPanelTarget::Header
    } else {
        crate::plugins::PluginPanelTarget::Footer
    };
    let panels: Vec<_> = app
        .plugin_ui
        .panels
        .iter()
        .filter(|p| p.target == Some(target.clone()))
        .collect();
    if panels.is_empty() || size.width < 10 {
        return;
    }
    let mut y = if header {
        size.y
    } else {
        size.y + size.height.saturating_sub(1)
    };
    for panel in panels {
        let item_lines = panel_rows(panel, pal);
        let h = (item_lines.len() as u16 + 2).clamp(3, 8);
        if h > size.height {
            continue;
        }
        let w = panel.width.unwrap_or(size.width).min(size.width);
        let area = if header {
            let area = Rect::new(size.x, y, w, h.min(size.height.saturating_sub(y - size.y)));
            y = y.saturating_add(h);
            area
        } else {
            y = y.saturating_sub(h);
            Rect::new(size.x, y, w, h)
        };
        if area.width < 10 || area.height < 3 {
            continue;
        }
        let (borders, border_color, title) = panel_chrome(panel, app, pal, anim);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(item_lines).block(
                Block::default()
                    .title(Span::styled(
                        title,
                        Style::default()
                            .fg(border_color)
                            .add_modifier(Modifier::BOLD),
                    ))
                    .borders(borders)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(border_color)),
            ),
            area,
        );
        if header && y >= size.y + size.height.saturating_sub(3) {
            break;
        }
        if !header && y <= size.y + 2 {
            break;
        }
    }
}
