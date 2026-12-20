use super::*;

fn playing_text(
    app: &App,
    pal: &Palette,
    anim: Color,
) -> (Line<'static>, Line<'static>, Vec<Span<'static>>) {
    let (song_str, artist_str) = if let Some(song) = &app.current_song {
        (song.title.clone(), song.subtitle())
    } else {
        (
            "Nothing playing".to_owned(),
            "Press / to search, Tab to move focus".to_owned(),
        )
    };
    let marker_color = match app.player_state {
        PlayerState::Playing => anim,
        PlayerState::Paused => pal.get_color("warn"),
        PlayerState::Searching => pal.get_color("info"),
        PlayerState::Idle => pal.get_color("dim"),
    };
    let title = Line::from(vec![
        Span::styled(
            format!("{}  ", state_marker(app.player_state)),
            Style::default()
                .fg(marker_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            song_str,
            Style::default()
                .fg(pal.get_color("text"))
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    let artist = Line::from(vec![
        Span::raw("   "),
        Span::styled(artist_str, Style::default().fg(pal.get_color("accent3"))),
    ]);
    let mut badges = Vec::new();
    match app.repeat_mode {
        RepeatMode::Off => {}
        RepeatMode::One => {
            if !badges.is_empty() {
                badges.push(Span::raw("  "));
            }
            badges.push(Span::styled(
                "REPEAT ONE",
                Style::default()
                    .fg(pal.get_color("warn"))
                    .add_modifier(Modifier::BOLD),
            ));
        }
        RepeatMode::All => {
            if !badges.is_empty() {
                badges.push(Span::raw("  "));
            }
            badges.push(Span::styled(
                "REPEAT ALL",
                Style::default()
                    .fg(pal.get_color("warn"))
                    .add_modifier(Modifier::BOLD),
            ));
        }
    }
    if app.muted {
        if !badges.is_empty() {
            badges.push(Span::raw("  "));
        }
        badges.push(Span::styled(
            "MUTED",
            Style::default()
                .fg(pal.get_color("warn"))
                .add_modifier(Modifier::BOLD),
        ));
    }
    if (app.playback_speed - 1.0).abs() > 0.001 {
        if !badges.is_empty() {
            badges.push(Span::raw("  "));
        }
        badges.push(Span::styled(
            format!("{:.2}x", app.playback_speed),
            Style::default()
                .fg(pal.get_color("accent3"))
                .add_modifier(Modifier::BOLD),
        ));
    }
    (title, artist, badges)
}

pub(super) fn draw_now_playing(
    frame: &mut Frame,
    app: &App,
    pal: &Palette,
    anim: Color,
    area: Rect,
) {
    let playing = app.player_state == PlayerState::Playing;
    let border_color = if playing { anim } else { pal.get_color("dim") };
    let title_color = if playing {
        anim
    } else {
        pal.get_color("muted")
    };
    let title = app
        .ui_layout
        .now_playing_title
        .clone()
        .unwrap_or_else(|| " Now Playing ".to_owned());
    let block = panel_block(app, panel_title(title, title_color), border_color);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let (title_line, artist_line, badges) = playing_text(app, pal, anim);
    let mut first = title_line;
    if !badges.is_empty() {
        first.spans.push(Span::raw("  "));
        first.spans.extend(badges);
    }
    let mut rows = vec![first, artist_line];
    let inject_top = if app.plugin_ui.allow_lua_ui_changes {
        &app.plugin_ui.inject.player_top
    } else {
        &[][..]
    };
    let inject_bottom = if app.plugin_ui.allow_lua_ui_changes {
        &app.plugin_ui.inject.player_bottom
    } else {
        &[][..]
    };
    for item in inject_top {
        rows.push(panel_item_line(item, pal));
    }
    let reserved = (inject_top.len() + inject_bottom.len()).min(6) as u16;
    let spectrum_rows = inner.height.saturating_sub(2 + reserved) as usize;
    if spectrum_rows > 0 {
        rows.extend(crate::visualizer::render_rows(
            app,
            pal,
            inner.width as usize,
            spectrum_rows,
        ));
    }
    for item in inject_bottom {
        rows.push(panel_item_line(item, pal));
    }
    frame.render_widget(Paragraph::new(rows), inner);
}

fn dock_title(text: &str, color: Color) -> Span<'static> {
    Span::styled(
        text.to_owned(),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )
}

fn draw_bar(frame: &mut Frame, area: Rect, ratio: f64, color: Color) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let width = area.width as usize;
    let filled = ((width as f64) * ratio.clamp(0.0, 1.0)).round() as usize;
    let filled = filled.min(width);
    let spans = vec![
        Span::styled("█".repeat(filled), Style::default().fg(color)),
        Span::raw(" ".repeat(width - filled)),
    ];
    frame.render_widget(
        Paragraph::new(Line::from(spans)),
        Rect::new(area.x, area.y, area.width, 1),
    );
}

fn draw_progress(frame: &mut Frame, app: &App, pal: &Palette, anim: Color, area: Rect) {
    let ratio = if app.playback_duration > 0.0 {
        let raw = app.playback_pos / app.playback_duration;
        if raw.is_finite() {
            raw.clamp(0.0, 1.0)
        } else {
            0.0
        }
    } else {
        0.0
    };
    let times = if app.playback_duration > 0.0 {
        format!(
            "{} / {} ({:.0}%)",
            format_time(app.playback_pos),
            format_time(app.playback_duration),
            ratio * 100.0,
        )
    } else if app.current_song.is_some() {
        format!("{} / loading...", format_time(app.playback_pos))
    } else {
        "no track loaded".to_owned()
    };
    let gauge_color = match app.player_state {
        PlayerState::Playing => anim,
        PlayerState::Paused => pal.get_color("warn"),
        _ => pal.get_color("dim"),
    };
    let title = app
        .ui_layout
        .progress_title
        .clone()
        .unwrap_or_else(|| " Progress ".to_owned());
    let title_w = (title.chars().count() as u16).min(area.width);
    let time_w =
        (times.chars().count() as u16).min(area.width.saturating_sub(title_w).saturating_sub(8));
    let cols = Layout::horizontal([
        Constraint::Length(title_w),
        Constraint::Length(time_w),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .split(area);
    frame.render_widget(
        Paragraph::new(dock_title(&title, pal.get_color("muted"))),
        cols[0],
    );
    frame.render_widget(
        Paragraph::new(Span::styled(
            times,
            Style::default().fg(pal.get_color("text")),
        )),
        cols[1],
    );
    draw_bar(frame, cols[3], ratio, gauge_color);
}

fn draw_volume(frame: &mut Frame, app: &App, pal: &Palette, area: Rect) {
    let ratio = (app.volume as f64 / 100.0).min(1.0);
    let value = format!("{}%", app.volume);
    let vol_color = if app.muted {
        pal.get_color("muted")
    } else {
        pal.get_color("ok")
    };
    let title = if app.muted {
        " Volume  muted "
    } else {
        " Volume "
    };
    let title_w = (title.chars().count() as u16).min(area.width);
    let value_w =
        (value.chars().count() as u16).min(area.width.saturating_sub(title_w).saturating_sub(6));
    let cols = Layout::horizontal([
        Constraint::Length(title_w),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(value_w),
    ])
    .split(area);
    frame.render_widget(
        Paragraph::new(dock_title(
            title,
            if app.muted {
                pal.get_color("warn")
            } else {
                pal.get_color("muted")
            },
        )),
        cols[0],
    );
    draw_bar(frame, cols[1], ratio, vol_color);
    frame.render_widget(
        Paragraph::new(Span::styled(
            value,
            Style::default()
                .fg(pal.get_color("text"))
                .add_modifier(Modifier::BOLD),
        )),
        cols[3],
    );
}

pub(super) fn draw_dock(frame: &mut Frame, app: &App, pal: &Palette, anim: Color, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let line = Rect::new(area.x, area.y, area.width, 1);
    match (
        app.ui_layout.show_progress_bar,
        app.ui_layout.show_volume_bar,
    ) {
        (true, true) => {
            let vol_w = 30
                .min(area.width.saturating_sub(30))
                .max(16)
                .min(area.width);
            let cols = Layout::horizontal([
                Constraint::Min(0),
                Constraint::Length(2),
                Constraint::Length(vol_w),
            ])
            .split(line);
            draw_progress(frame, app, pal, anim, cols[0]);
            draw_volume(frame, app, pal, cols[2]);
        }
        (true, false) => draw_progress(frame, app, pal, anim, line),
        (false, true) => draw_volume(frame, app, pal, line),
        (false, false) => {}
    }
}
