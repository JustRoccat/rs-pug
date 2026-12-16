use crate::model::{App, PlayerState};
use ratatui::{
    prelude::*,
    text::{Line, Span},
};
use tachyonfx::{wave_cos, wave_sin};

const PARTS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

pub fn levels(app: &App, width: usize) -> Vec<f64> {
    if width == 0 {
        return vec![];
    }
    let style = app.visualizer_style.as_str();
    if let Some(bands) = fft_bands(app) {
        return shape_fft(map_bands(&bands, width), style);
    }
    simulated(app, width)
}

fn fft_bands(app: &App) -> Option<Vec<f64>> {
    if !app.show_fft {
        return None;
    }
    let state = app.fft_state.as_ref()?;
    let guard = state.lock().ok()?;
    if !guard.running || guard.bands.is_empty() {
        return None;
    }
    Some(guard.bands.clone())
}

fn map_bands(bands: &[f64], width: usize) -> Vec<f64> {
    (0..width)
        .map(|col| {
            let idx = (col * bands.len() / width).min(bands.len().saturating_sub(1));
            bands[idx].clamp(0.0, 1.0)
        })
        .collect()
}

fn shape_fft(mapped: Vec<f64>, style: &str) -> Vec<f64> {
    match style {
        "wave" => {
            let n = mapped.len();
            (0..n)
                .map(|i| {
                    let prev = mapped.get(i.saturating_sub(1)).copied().unwrap_or(0.0);
                    let next = mapped
                        .get((i + 1).min(n.saturating_sub(1)))
                        .copied()
                        .unwrap_or(0.0);
                    (prev + mapped[i] * 2.0 + next) / 4.0
                })
                .collect()
        }
        _ => mapped,
    }
}

fn tsin(cycles: f32) -> f64 {
    wave_sin(cycles) as f64 * 0.5 + 0.5
}

fn choppy_raw(t: f32, c: f32) -> f64 {
    let w1 = tsin(c * 0.025 + t) * 0.45;
    let w2 = tsin(c * 0.09 + t * 1.7 + 0.35) * 0.35;
    let w3 = tsin(c * 0.28 + t * 2.6 + 0.7) * 0.20;
    w1 + w2 + w3
}

fn scaled(app: &App, raw: f64) -> f64 {
    if app.player_state == PlayerState::Playing {
        let vol = (app.volume as f64 / 100.0).clamp(0.2, 1.0);
        (raw * vol).clamp(0.03, 1.0)
    } else {
        (raw * 0.22).clamp(0.02, 0.35)
    }
}

fn simulated(app: &App, width: usize) -> Vec<f64> {
    let tick = app.anim_tick as f32;
    let t = tick * 0.02;
    let style = app.visualizer_style.as_str();
    (0..width)
        .map(|col| {
            let c = col as f32;
            let raw = match style {
                "wave" => {
                    let a = tsin(c * 0.06 + t * 2.0);
                    let b = wave_cos(c * 0.023 + t) as f64 * 0.5 + 0.5;
                    a * 0.65 + b * 0.35
                }
                _ => choppy_raw(t, c),
            };
            scaled(app, raw)
        })
        .collect()
}

pub fn render_rows(
    app: &App,
    pal: &crate::config::Palette,
    width: usize,
    height: usize,
) -> Vec<Line<'static>> {
    if width == 0 || height == 0 {
        return vec![];
    }
    let lv = levels(app, width);
    bars_rows(&lv, width, height, pal)
}

fn column_color(pal: &crate::config::Palette, col: usize, width: usize) -> Color {
    let colors = pal.spectrum_colors();
    if colors.is_empty() {
        return pal.get_color("primary");
    }
    colors[(col * colors.len() / width.max(1)).min(colors.len() - 1)]
}

fn shade(color: Color, factor: f64) -> Color {
    let f = factor.clamp(0.15, 1.0) as f32;
    match color {
        Color::Rgb(r, g, b) => Color::Rgb(
            (r as f32 * f) as u8,
            (g as f32 * f) as u8,
            (b as f32 * f) as u8,
        ),
        other => other,
    }
}

fn bars_rows(
    lv: &[f64],
    width: usize,
    height: usize,
    pal: &crate::config::Palette,
) -> Vec<Line<'static>> {
    let h = height as f64;
    (0..height)
        .map(|row| {
            let from_bottom = (height - row) as f64;
            let spans = (0..width)
                .map(|col| {
                    let base = column_color(pal, col, width);
                    let bh = lv.get(col).copied().unwrap_or(0.0) * h;
                    let full = bh.floor();
                    if from_bottom <= full + f64::EPSILON && bh >= 0.99 {
                        Span::styled(
                            "█",
                            Style::default().fg(shade(base, row_factor(row, height))),
                        )
                    } else if from_bottom - 1.0 < bh && bh > 0.02 {
                        let frac = (bh - full).clamp(0.0, 0.999);
                        let glyph = PARTS[(frac * 8.0).round() as usize];
                        Span::styled(
                            glyph,
                            Style::default().fg(shade(base, row_factor(row, height))),
                        )
                    } else if row + 1 == height {
                        Span::styled("▁", Style::default().fg(pal.get_color("dim")))
                    } else {
                        Span::raw(" ")
                    }
                })
                .collect::<Vec<_>>();
            Line::from(spans)
        })
        .collect()
}

fn row_factor(row: usize, height: usize) -> f64 {
    0.55 + 0.45 * ((height - row) as f64 / height.max(1) as f64)
}

pub fn source_label(show_fft: bool) -> &'static str {
    if show_fft { "fft" } else { "simulated" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> App {
        let dir = tempfile::tempdir().unwrap();
        let storage = crate::storage::Storage::open_at(dir.path().join("pug.db")).unwrap();
        std::mem::forget(dir);
        App::new(storage)
    }

    #[test]
    fn levels_cover_width_and_range_for_every_style() {
        for style in crate::config::VISUALIZER_STYLES {
            let mut app = test_app();
            app.player_state = PlayerState::Playing;
            app.anim_tick = 42;
            app.visualizer_style = style.to_owned();
            let lv = levels(&app, 24);
            assert_eq!(lv.len(), 24);
            assert!(lv.iter().all(|v| (0.0..=1.0).contains(v)));
            let pal = crate::config::load_palette(&crate::config::Theme::Dark);
            let rows = render_rows(&app, &pal, 24, 4);
            assert_eq!(rows.len(), 4);
        }
    }

    #[test]
    fn styles_diverge_on_same_frame() {
        let mut bars = test_app();
        bars.player_state = PlayerState::Playing;
        bars.anim_tick = 60;
        bars.visualizer_style = "bars".to_owned();
        let mut wave = test_app();
        wave.player_state = PlayerState::Playing;
        wave.anim_tick = 60;
        wave.visualizer_style = "wave".to_owned();
        assert_ne!(levels(&bars, 32), levels(&wave, 32));
    }

    #[test]
    fn fft_wave_is_smoother_than_fft_bars() {
        use std::sync::{Arc, Mutex};
        fn fft_levels(style: &str) -> Vec<f64> {
            let mut app = test_app();
            app.player_state = PlayerState::Playing;
            app.visualizer_style = style.to_owned();
            app.show_fft = true;
            app.fft_state = Some(Arc::new(Mutex::new(crate::fft::FftState {
                bands: vec![0.1, 0.9, 0.1, 0.9],
                running: true,
                stopped: false,
            })));
            levels(&app, 8)
        }
        let bars = fft_levels("bars");
        let wave = fft_levels("wave");
        let rough = |lv: &[f64]| {
            lv.windows(2)
                .map(|w| (w[0] - w[1]).abs())
                .fold(0.0f64, f64::max)
        };
        assert!(rough(&wave) < rough(&bars));
    }
}
