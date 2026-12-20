use crate::{
    config::{Palette, Theme},
    model::{App, Focus, PlayerState, RepeatMode, Song, Tab, eq_preset_name},
    plugins::PluginPanelItem,
    utils::natural_compare,
};
use ratatui::{
    prelude::*,
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, Gauge, List, ListItem, ListState, Padding, Paragraph,
    },
};
mod eq;
mod help;
mod library;
mod minimal;
mod overlays;
mod playback;
mod plugins_panel;
mod queue;
mod search;
mod tabs;
use help::{draw_custom_sections, draw_help, has_status_content};
use library::draw_content;
use minimal::draw_minimal;
use overlays::draw_overlays;
use playback::{draw_dock, draw_now_playing};
use search::draw_search;
use tabs::{draw_tabs, draw_tabs_vertical};
fn palette(theme: &Theme) -> Palette {
    crate::config::load_palette(theme)
}
fn panel_title(text: impl Into<String>, color: Color) -> Line<'static> {
    Line::from(Span::styled(
        text.into(),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    ))
}
fn panel_frame<'a>(app: &App, title: Line<'a>, border: Color) -> Block<'a> {
    Block::default()
        .title(title)
        .borders(block_borders(app))
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
}
fn panel_block<'a>(app: &App, title: Line<'a>, border: Color) -> Block<'a> {
    let block = panel_frame(app, title, border);
    if block_borders(app) == Borders::ALL {
        block.padding(Padding::horizontal(1))
    } else {
        block
    }
}
fn draw_centered_state(frame: &mut Frame, inner: Rect, title: &str, hint: &str, pal: &Palette) {
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let count = if hint.is_empty() { 1 } else { 2 };
    let y = inner.y + inner.height.saturating_sub(count) / 2;
    let mut rows = vec![Line::from(Span::styled(
        title.to_owned(),
        Style::default()
            .fg(pal.get_color("muted"))
            .add_modifier(Modifier::BOLD),
    ))];
    if !hint.is_empty() {
        rows.push(Line::from(Span::styled(
            hint.to_owned(),
            Style::default().fg(pal.get_color("dim")),
        )));
    }
    frame.render_widget(
        Paragraph::new(rows).alignment(Alignment::Center),
        Rect::new(inner.x, y, inner.width, count.min(inner.height)),
    );
}
fn selected_row_style(anim: Color) -> Style {
    Style::default()
        .fg(anim)
        .add_modifier(Modifier::BOLD | Modifier::REVERSED)
}
fn state_marker(state: PlayerState) -> &'static str {
    match state {
        PlayerState::Playing => ">",
        PlayerState::Paused => "||",
        PlayerState::Searching => "...",
        PlayerState::Idle => "-",
    }
}

// Cover area
pub fn minimal_cover_area(term_w: u16, term_h: u16) -> Rect {
    crate::tui::minimal::minimal_layout(Rect::new(0, 0, term_w, term_h), true).cover
}
fn search_source_label(
    source: &crate::config::SearchSource,
    customs: &[crate::config::CustomSource],
) -> String {
    crate::config::source_label(*source, customs)
}
pub fn draw(frame: &mut Frame, app: &mut App) {
    let pal = palette(&app.theme);
    let anim = pal.get_color("primary");
    let anim2 = pal.get_color("accent2");
    let size = frame.area();
    let track_id = app
        .current_song
        .as_ref()
        .map(|s| s.id.clone())
        .unwrap_or_default();
    let tab_id = app
        .plugin_ui
        .active_custom_tab
        .clone()
        .or(app.plugin_ui.active_tab.clone())
        .unwrap_or_else(|| format!("{:?}", app.active_tab));
    let fx_enabled = app.opt_ui_effects;
    let content_sig = (app.search.results.len(), app.queue.len());
    let play_state = app.player_state;
    let is_minimal = app.minimal;
    let notice_text = app.shown_message().to_owned();
    let notice_area = if notice_text.is_empty() {
        Rect::default()
    } else {
        notice_rect(&notice_text, size)
    };
    if app.minimal {
        draw_minimal(frame, app, &pal, anim, size);
        draw_overlays(frame, app, &pal, anim, size);
        let title_area = Rect::new(size.x, size.y, size.width, size.height.clamp(1, 4));
        app.fx.process(
            frame.buffer_mut(),
            size,
            crate::fx::FxTick {
                track: &track_id,
                tab: &tab_id,
                title_area,
                tab_area: Rect::default(),
                content_area: size,
                content: content_sig,
                state: play_state,
                minimal: is_minimal,
                notice: &notice_text,
                notice_area,
                enabled: fx_enabled,
            },
        );
        return;
    }
    let tab_position = app.ui_layout.tab_bar_position.as_str();
    let tabs_width = app
        .ui_layout
        .tabs_width
        .min(size.width.saturating_sub(20))
        .max(1)
        .min(size.width);
    let show_tabs = app.ui_layout.show_tabs;
    let (main_area, tab_area, vertical_tabs) = if !show_tabs {
        (size, Rect::default(), false)
    } else {
        match tab_position {
            "left" => {
                let cols =
                    Layout::horizontal([Constraint::Length(tabs_width), Constraint::Min(20)])
                        .split(size);
                (cols[1], cols[0], true)
            }
            "right" => {
                let cols =
                    Layout::horizontal([Constraint::Min(20), Constraint::Length(tabs_width)])
                        .split(size);
                (cols[0], cols[1], true)
            }
            "bottom" => {
                let rows =
                    Layout::vertical([Constraint::Min(8), Constraint::Length(2)]).split(size);
                (rows[0], rows[1], false)
            }
            _ => {
                let rows =
                    Layout::vertical([Constraint::Length(2), Constraint::Min(8)]).split(size);
                (rows[1], rows[0], false)
            }
        }
    };
    if show_tabs {
        if vertical_tabs {
            draw_tabs_vertical(frame, app, &pal, anim, tab_area);
        } else {
            draw_tabs(frame, app, &pal, anim, anim2, tab_area);
        }
    }
    let above_height = custom_sections_height(app, "above_player");
    let below_height = custom_sections_height(app, "below_player");
    let top_height = custom_sections_height(app, "top");
    let bottom_height = custom_sections_height(app, "bottom");
    let header_inject_height = inject_block_height(app, true);
    let footer_inject_height = inject_block_height(app, false);
    let show_now_playing = app.ui_layout.show_now_playing && app.ui_layout.visualizer_height > 0;
    let show_dock = app.ui_layout.show_progress_bar || app.ui_layout.show_volume_bar;
    let show_status = has_status_content(app);
    let mut constraints = Vec::new();
    if top_height > 0 {
        constraints.push(Constraint::Length(top_height));
    }
    if header_inject_height > 0 {
        constraints.push(Constraint::Length(header_inject_height));
    }
    if app.ui_layout.show_search_bar {
        constraints.push(Constraint::Length(1));
    }
    if above_height > 0 {
        constraints.push(Constraint::Length(above_height));
    }
    constraints.push(Constraint::Min(8));
    if show_now_playing {
        constraints.push(Constraint::Length(app.ui_layout.visualizer_height));
    }
    if below_height > 0 {
        constraints.push(Constraint::Length(below_height));
    }
    if show_dock {
        constraints.push(Constraint::Length(1));
    }
    if show_status {
        constraints.push(Constraint::Length(1));
    }
    if bottom_height > 0 {
        constraints.push(Constraint::Length(bottom_height));
    }
    if footer_inject_height > 0 {
        constraints.push(Constraint::Length(footer_inject_height));
    }
    let vertical = Layout::vertical(constraints).split(main_area);
    let mut row = 0;
    if top_height > 0 {
        draw_custom_sections(frame, app, &pal, anim, "top", vertical[row]);
        row += 1;
    }
    if header_inject_height > 0 {
        draw_inject_block(
            frame,
            app,
            &pal,
            anim,
            " PLUGIN HEADER ",
            &app.plugin_ui.inject.header_top,
            vertical[row],
        );
        row += 1;
    }
    if app.ui_layout.show_search_bar {
        draw_search(frame, app, &pal, vertical[row]);
        row += 1;
    }
    if above_height > 0 {
        draw_custom_sections(frame, app, &pal, anim, "above_player", vertical[row]);
        row += 1;
    }
    let content_area = vertical[row];
    draw_content(frame, app, &pal, anim, content_area);
    draw_custom_sections(frame, app, &pal, anim, "left", content_area);
    draw_custom_sections(frame, app, &pal, anim, "right", content_area);
    row += 1;
    let mut now_playing_area = Rect::default();
    if show_now_playing {
        draw_now_playing(frame, app, &pal, anim, vertical[row]);
        now_playing_area = vertical[row];
        row += 1;
    }
    if below_height > 0 {
        draw_custom_sections(frame, app, &pal, anim, "below_player", vertical[row]);
        row += 1;
    }
    if show_dock {
        draw_dock(frame, app, &pal, anim, vertical[row]);
        row += 1;
    }
    if show_status {
        draw_help(frame, app, &pal, vertical[row]);
        row += 1;
    }
    if bottom_height > 0 && row < vertical.len() {
        draw_custom_sections(frame, app, &pal, anim, "bottom", vertical[row]);
        row += 1;
    }
    if footer_inject_height > 0 && row < vertical.len() {
        draw_inject_block(
            frame,
            app,
            &pal,
            anim,
            " PLUGIN FOOTER ",
            &app.plugin_ui.inject.footer_bottom,
            vertical[row],
        );
    }
    draw_overlays(frame, app, &pal, anim, size);
    let header_area = Rect::new(
        now_playing_area.x,
        now_playing_area.y,
        now_playing_area.width,
        now_playing_area.height.min(2),
    );
    app.fx.process(
        frame.buffer_mut(),
        size,
        crate::fx::FxTick {
            track: &track_id,
            tab: &tab_id,
            title_area: header_area,
            tab_area,
            content_area,
            content: content_sig,
            state: play_state,
            minimal: is_minimal,
            notice: &notice_text,
            notice_area,
            enabled: fx_enabled,
        },
    );
}
fn custom_sections_height(app: &App, position: &str) -> u16 {
    if !app.plugin_ui.allow_lua_ui_changes {
        return 0;
    }
    app.plugin_ui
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
        .map(|section| section.height.unwrap_or(3))
        .max()
        .unwrap_or(0)
}
fn inject_block_height(app: &App, header: bool) -> u16 {
    if !app.plugin_ui.allow_lua_ui_changes {
        return 0;
    }
    let items = if header {
        &app.plugin_ui.inject.header_top
    } else {
        &app.plugin_ui.inject.footer_bottom
    };
    if items.is_empty() {
        return 0;
    }
    (items.len() as u16 + 2).clamp(3, 7)
}
fn draw_inject_block(
    frame: &mut Frame,
    app: &App,
    pal: &Palette,
    anim: Color,
    title: &str,
    items: &[PluginPanelItem],
    area: Rect,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let rows: Vec<Line> = items
        .iter()
        .map(|item| panel_item_line(item, pal))
        .collect();
    let borders = block_borders(app);
    let block = Block::default()
        .title(panel_title(title, anim))
        .borders(borders)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(anim));
    let block = if borders == Borders::ALL {
        block.padding(Padding::horizontal(1))
    } else {
        block
    };
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(rows).block(block), area);
}
fn tab_defs_and_active(app: &App) -> (Vec<(String, String)>, usize) {
    let defs = crate::ui_helpers::tab_entries(app);
    let active = if let Some(active_id) = &app.plugin_ui.active_tab {
        app.plugin_ui
            .tabs
            .iter()
            .position(|t| &t.id == active_id)
            .map(|i| i + app.main_tabs.len())
            .unwrap_or_else(|| app.active_tab_index().saturating_sub(1))
    } else {
        app.active_tab_index().saturating_sub(1)
    };
    (defs, active)
}
fn styled_span(
    text: String,
    fg: Option<&str>,
    bg: Option<&str>,
    bold: bool,
    pal: &Palette,
) -> Span<'static> {
    let mut style = Style::default().fg(pal.get_color(fg.unwrap_or("text")));
    if let Some(bg) = bg {
        style = style.bg(pal.get_color(bg));
    }
    if bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    Span::styled(text, style)
}
fn panel_item_line(item: &PluginPanelItem, pal: &Palette) -> Line<'static> {
    match item {
        PluginPanelItem::Text { text } => Line::from(Span::styled(
            text.clone(),
            Style::default().fg(pal.get_color("text")),
        )),
        PluginPanelItem::Info { text } => Line::from(Span::styled(
            text.clone(),
            Style::default().fg(pal.get_color("info")),
        )),
        PluginPanelItem::Warn { text } => Line::from(Span::styled(
            text.clone(),
            Style::default()
                .fg(pal.get_color("warn"))
                .add_modifier(Modifier::BOLD),
        )),
        PluginPanelItem::Error { text } => Line::from(Span::styled(
            text.clone(),
            Style::default()
                .fg(pal.get_color("warn"))
                .add_modifier(Modifier::BOLD | Modifier::REVERSED),
        )),
        PluginPanelItem::Success { text } => Line::from(Span::styled(
            text.clone(),
            Style::default()
                .fg(pal.get_color("ok"))
                .add_modifier(Modifier::BOLD),
        )),
        PluginPanelItem::Muted { text } => Line::from(Span::styled(
            text.clone(),
            Style::default().fg(pal.get_color("muted")),
        )),
        PluginPanelItem::Styled { text, fg, bg, bold } => Line::from(styled_span(
            text.clone(),
            fg.as_deref(),
            bg.as_deref(),
            bold.unwrap_or(false),
            pal,
        )),
        PluginPanelItem::Option { key, value } => Line::from(vec![
            Span::styled(
                format!("{}: ", key),
                Style::default().fg(pal.get_color("warn")),
            ),
            Span::styled(value.clone(), Style::default().fg(pal.get_color("text"))),
        ]),
        PluginPanelItem::Stat { label, value } => Line::from(vec![
            Span::styled(
                format!("{} ", label),
                Style::default().fg(pal.get_color("muted")),
            ),
            Span::styled(value.clone(), Style::default().fg(pal.get_color("ok"))),
        ]),
        PluginPanelItem::Separator => Line::from(Span::styled(
            "─".repeat(24),
            Style::default().fg(pal.get_color("dim")),
        )),
        PluginPanelItem::Header { text } => Line::from(Span::styled(
            text.clone(),
            Style::default()
                .fg(pal.get_color("accent2"))
                .add_modifier(Modifier::BOLD),
        )),
        PluginPanelItem::Keybind { key, action } => Line::from(vec![
            Span::styled(
                key.clone(),
                Style::default()
                    .fg(pal.get_color("warn"))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" -> ", Style::default().fg(pal.get_color("dim"))),
            Span::styled(action.clone(), Style::default().fg(pal.get_color("text"))),
        ]),
        PluginPanelItem::Progress { label, percent } => {
            let pct = percent.clamp(0.0, 100.0).round() as usize;
            let filled = pct / 10;
            let bar = format!("{}{}", "█".repeat(filled), "░".repeat(10 - filled));
            Line::from(vec![
                Span::styled(
                    label.clone().unwrap_or_else(|| "progress".to_owned()),
                    Style::default().fg(pal.get_color("muted")),
                ),
                Span::raw(" "),
                Span::styled(bar, Style::default().fg(pal.get_color("ok"))),
                Span::styled(
                    format!(" {pct}%"),
                    Style::default().fg(pal.get_color("text")),
                ),
            ])
        }
    }
}
fn block_borders(app: &App) -> Borders {
    if app.ui_layout.show_borders {
        Borders::ALL
    } else {
        Borders::NONE
    }
}
fn plugin_panel_lines(panel: &crate::plugins::PluginPanel, pal: &Palette) -> Vec<Line<'static>> {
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
fn dim_item(text: &'static str, pal: &Palette) -> ListItem<'static> {
    ListItem::new(Span::styled(
        text,
        Style::default().fg(pal.get_color("muted")),
    ))
}
fn notice_rect(msg: &str, size: Rect) -> Rect {
    let lines = msg.lines().count().max(1) as u16;
    let longest = msg.lines().map(|l| l.chars().count()).max().unwrap_or(0) as u16;
    let width = longest.saturating_add(6).max(38).min(size.width);
    let height = lines.saturating_add(2).max(3).min(size.height);
    Rect::new(
        size.x + (size.width - width) / 2,
        size.y + (size.height - height) / 2,
        width,
        height,
    )
}
fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup = Layout::vertical([
        Constraint::Percentage((100 - percent_y) / 2),
        Constraint::Percentage(percent_y),
        Constraint::Percentage((100 - percent_y) / 2),
    ])
    .split(r);
    Layout::horizontal([
        Constraint::Percentage((100 - percent_x) / 2),
        Constraint::Percentage(percent_x),
        Constraint::Percentage((100 - percent_x) / 2),
    ])
    .split(popup[1])[1]
}
fn format_time(seconds: f64) -> String {
    let secs = seconds.max(0.0).round() as u64;
    format!("{:02}:{:02}", secs / 60, secs % 60)
}
fn theme_label(theme: &Theme) -> String {
    match theme {
        Theme::Dark => "dark".to_string(),
        Theme::Light => "light".to_string(),
        Theme::Nord => "nord".to_string(),
        Theme::Gruvbox => "gruvbox".to_string(),
        Theme::Mono => "mono".to_string(),
        Theme::Custom(name) => name.clone(),
    }
}

#[cfg(test)]
mod ui_custom_tests {
    use super::*;
    use crate::plugins::PluginPanelItem;

    fn test_app() -> App {
        let file = tempfile::NamedTempFile::new().expect("tempfile");
        let db_path = file.path().to_path_buf();
        std::mem::forget(file);
        let storage = crate::storage::Storage::open_at(db_path).expect("open test db");
        App::new(storage)
    }

    fn line_text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn new_panel_items_render_their_text() {
        let pal = crate::config::load_palette(&crate::config::Theme::Dark);
        for (item, needle) in [
            (
                PluginPanelItem::Warn {
                    text: "careful".to_owned(),
                },
                "careful",
            ),
            (
                PluginPanelItem::Error {
                    text: "boom".to_owned(),
                },
                "boom",
            ),
            (
                PluginPanelItem::Success {
                    text: "great".to_owned(),
                },
                "great",
            ),
            (
                PluginPanelItem::Muted {
                    text: "quiet".to_owned(),
                },
                "quiet",
            ),
            (
                PluginPanelItem::Styled {
                    text: "fancy".to_owned(),
                    fg: Some("accent2".to_owned()),
                    bg: None,
                    bold: Some(true),
                },
                "fancy",
            ),
        ] {
            assert!(line_text(&panel_item_line(&item, &pal)).contains(needle));
        }
    }

    #[test]
    fn styled_unknown_colors_fall_back_to_defaults() {
        let pal = crate::config::load_palette(&crate::config::Theme::Dark);
        let line = panel_item_line(
            &PluginPanelItem::Styled {
                text: "x".to_owned(),
                fg: Some("nope".to_owned()),
                bg: Some("nope".to_owned()),
                bold: None,
            },
            &pal,
        );
        assert!(line_text(&line).contains('x'));
    }

    #[test]
    fn block_borders_follow_layout_flag() {
        let mut app = test_app();
        app.ui_layout.show_borders = true;
        assert_eq!(block_borders(&app), Borders::ALL);
        app.ui_layout.show_borders = false;
        assert_eq!(block_borders(&app), Borders::NONE);
    }

    #[test]
    fn default_ui_is_text_only_and_highlights_selection() {
        use ratatui::{Terminal, backend::TestBackend};
        let sample = crate::model::Song {
            id: "x".to_owned(),
            title: "Zamiana".to_owned(),
            webpage_url: "u".to_owned(),
            uploader: Some("Myslovitz".to_owned()),
            duration: Some(386.0),
            origin: None,
        };
        let banned = [
            '▶', '✓', '⊞', '◦', '↺', '✦', '⇪', '⇩', '◈', '✕', '▸', '▾', '◌', '↑', '↓', '▏', '•',
            '·',
        ];
        for (w, h) in [(80, 24), (110, 32), (150, 40)] {
            for theme in [
                crate::config::Theme::Dark,
                crate::config::Theme::Light,
                crate::config::Theme::Nord,
                crate::config::Theme::Gruvbox,
                crate::config::Theme::Mono,
            ] {
                for tab in [
                    Tab::Discover,
                    Tab::Albums,
                    Tab::Library,
                    Tab::Local,
                    Tab::Lyrics,
                    Tab::Options,
                ] {
                    let mut app = test_app();
                    app.flash_message.clear();
                    app.theme = theme.clone();
                    app.current_song = Some(sample.clone());
                    app.player_state = PlayerState::Playing;
                    app.playback_duration = 386.0;
                    app.playback_pos = 56.0;
                    app.queue.push_back(sample.clone());
                    app.search.results.push(sample.clone());
                    app.active_tab = tab;
                    app.options_index = 8;
                    let backend = TestBackend::new(w, h);
                    let mut terminal = Terminal::new(backend).unwrap();
                    terminal.draw(|frame| draw(frame, &mut app)).unwrap();
                    let buf = terminal.backend().buffer();
                    let out: String = buf.content().iter().map(|c| c.symbol()).collect::<String>();
                    assert!(out.contains("Zamiana"), "song title renders");
                    for glyph in banned {
                        assert!(
                            !out.contains(glyph),
                            "banned glyph {glyph:?} in {theme:?}/{tab:?} at {w}x{h}"
                        );
                    }
                    assert!(
                        !out.chars().any(|c| ('\u{e000}'..='\u{f8ff}').contains(&c)),
                        "no built-in Nerd Font privates in {theme:?}/{tab:?}"
                    );
                }
            }
        }
        let mut app = test_app();
        app.flash_message.clear();
        app.current_song = Some(sample.clone());
        app.search.results.push(sample.clone());
        let backend = TestBackend::new(110, 32);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buf = terminal.backend().buffer();
        let selected = buf
            .content()
            .iter()
            .find(|cell| cell.symbol() == "Z" && cell.modifier.contains(Modifier::REVERSED));
        assert!(
            selected.is_some(),
            "focused result row is highlighted with the reversed style"
        );
        app.minimal = true;
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let out: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        for glyph in banned {
            assert!(!out.contains(glyph), "banned glyph {glyph:?} in minimal");
        }
    }
}
