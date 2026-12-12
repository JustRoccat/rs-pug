use crate::model::PlayerState;
use ratatui::{buffer::Buffer, layout::Rect, style::Color};
use tachyonfx::{CellFilter, EffectManager, EffectTimer, Interpolation, fx};

#[derive(Debug, Default)]
pub struct Fx {
    manager: EffectManager<String>,
    last_track: String,
    last_tab: String,
    last_content: (usize, usize),
    last_state: Option<PlayerState>,
    last_minimal: bool,
    last_notice: String,
    started: bool,
}

#[derive(Debug)]
pub struct FxTick<'a> {
    pub track: &'a str,
    pub tab: &'a str,
    pub title_area: Rect,
    pub tab_area: Rect,
    pub content_area: Rect,
    pub content: (usize, usize),
    pub state: PlayerState,
    pub minimal: bool,
    pub notice: &'a str,
    pub notice_area: Rect,
    pub enabled: bool,
}

fn appear(area: Rect, millis: u32) -> tachyonfx::Effect {
    let timer = (millis, Interpolation::CircOut);
    fx::parallel(&[
        fx::fade_from_fg(Color::Black, timer).with_filter(CellFilter::Text),
        fx::coalesce((millis, Interpolation::SineOut)).with_filter(CellFilter::Text),
    ])
    .with_area(area)
    .with_filter(CellFilter::Text)
}

fn blink(area: Rect) -> tachyonfx::Effect {
    fx::fade_from_fg(Color::White, (180, Interpolation::SineOut))
        .with_area(area)
        .with_filter(CellFilter::Text)
}

fn shimmer(area: Rect) -> tachyonfx::Effect {
    fx::coalesce((200, Interpolation::SineIn))
        .with_area(area)
        .with_filter(CellFilter::Text)
}

fn fade_in(area: Rect, millis: u32) -> tachyonfx::Effect {
    fx::fade_from_fg(Color::Black, (millis, Interpolation::CircOut))
        .with_area(area)
        .with_filter(CellFilter::Text)
}

fn assemble(area: Rect) -> tachyonfx::Effect {
    let timer = EffectTimer::from_ms(280, Interpolation::SineOut).reversed();
    fx::dissolve(timer)
        .with_area(area)
        .with_filter(CellFilter::Text)
}

impl Fx {
    fn sync(&mut self, tick: &FxTick) {
        self.last_track = tick.track.to_owned();
        self.last_tab = tick.tab.to_owned();
        self.last_content = tick.content;
        self.last_state = Some(tick.state);
        self.last_minimal = tick.minimal;
        self.last_notice = tick.notice.to_owned();
        self.started = true;
    }

    pub fn process(&mut self, buf: &mut Buffer, full: Rect, tick: FxTick) {
        if !tick.enabled {
            self.sync(&tick);
            return;
        }
        if !self.started {
            self.sync(&tick);
            let effect = fx::fade_from_fg(Color::Black, (600, Interpolation::CircOut));
            self.manager.add_unique_effect("start", effect);
        } else {
            if !tick.track.is_empty() && tick.track != self.last_track {
                self.last_track = tick.track.to_owned();
                if tick.title_area.width > 6 && tick.title_area.height > 0 {
                    self.manager
                        .add_unique_effect("track", appear(tick.title_area, 400));
                }
            }
            if tick.tab != self.last_tab {
                self.last_tab = tick.tab.to_owned();
                if tick.tab_area.width > 8 && tick.tab_area.height > 0 {
                    self.manager.add_unique_effect("tab", blink(tick.tab_area));
                }
            }
            if Some(tick.state) != self.last_state {
                self.last_state = Some(tick.state);
                if tick.title_area.width > 6 && tick.title_area.height > 0 {
                    self.manager
                        .add_unique_effect("state", shimmer(tick.title_area));
                }
            }
            if tick.content != self.last_content {
                self.last_content = tick.content;
                if tick.content_area.width > 12 && tick.content_area.height > 2 {
                    self.manager
                        .add_unique_effect("content", fade_in(tick.content_area, 300));
                }
            }
            if tick.minimal != self.last_minimal {
                self.last_minimal = tick.minimal;
                let effect = fx::fade_from_fg(Color::Black, (300, Interpolation::CircOut));
                self.manager.add_unique_effect("mode", effect);
            }
            if !tick.notice.is_empty() && tick.notice != self.last_notice {
                self.last_notice = tick.notice.to_owned();
                if tick.notice_area.width > 8 && tick.notice_area.height > 1 {
                    self.manager
                        .add_unique_effect("notice", assemble(tick.notice_area));
                }
            } else if tick.notice.is_empty() {
                self.last_notice.clear();
            }
        }
        if self.manager.is_running() {
            self.manager
                .process_effects(tachyonfx::Duration::from_millis(33), buf, full);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tick<'a>(
        track: &'a str,
        tab: &'a str,
        content: (usize, usize),
        state: PlayerState,
        minimal: bool,
        notice: &'a str,
        enabled: bool,
    ) -> FxTick<'a> {
        let area = Rect::new(0, 0, 40, 10);
        FxTick {
            track,
            tab,
            title_area: area,
            tab_area: area,
            content_area: area,
            content,
            state,
            minimal,
            notice,
            notice_area: area,
            enabled,
        }
    }

    #[test]
    fn disabled_effects_leave_buffer_untouched() {
        use ratatui::{Terminal, backend::TestBackend, widgets::Paragraph};
        let backend = TestBackend::new(20, 5);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(Paragraph::new("hello"), frame.area());
                let area = frame.area();
                let mut fx = Fx::default();
                fx.process(
                    frame.buffer_mut(),
                    area,
                    tick("track", "tab", (0, 0), PlayerState::Idle, false, "", false),
                );
            })
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("hello"));
    }

    #[test]
    fn enabled_process_remembers_latest_signatures() {
        use ratatui::{Terminal, backend::TestBackend, widgets::Paragraph};
        let backend = TestBackend::new(40, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut fx = Fx::default();
        terminal
            .draw(|frame| {
                frame.render_widget(Paragraph::new("hello"), frame.area());
                let area = frame.area();
                fx.process(
                    frame.buffer_mut(),
                    area,
                    tick("a", "tab", (1, 0), PlayerState::Playing, false, "hi", true),
                );
            })
            .unwrap();
        assert_eq!(fx.last_track, "a");
        assert_eq!(fx.last_content, (1, 0));
        assert_eq!(fx.last_state, Some(PlayerState::Playing));
        assert_eq!(fx.last_notice, "hi");
        terminal
            .draw(|frame| {
                frame.render_widget(Paragraph::new("hello"), frame.area());
                let area = frame.area();
                fx.process(
                    frame.buffer_mut(),
                    area,
                    tick(
                        "b",
                        "tab",
                        (2, 3),
                        PlayerState::Paused,
                        true,
                        "hi again",
                        true,
                    ),
                );
            })
            .unwrap();
        assert_eq!(fx.last_track, "b");
        assert_eq!(fx.last_content, (2, 3));
        assert_eq!(fx.last_state, Some(PlayerState::Paused));
        assert!(fx.last_minimal);
        assert_eq!(fx.last_notice, "hi again");
    }
}
