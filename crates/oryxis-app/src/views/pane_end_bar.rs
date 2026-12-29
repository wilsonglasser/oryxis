//! The bar under a pane whose session is over: what happened, what is
//! being done about it, and the ways on (issue #208, and the reconnect
//! that used to run without a word).
//!
//! Under the grid and not over it, so the last lines before the drop
//! stay readable, scrollable and selectable. A remote desktop wears it
//! over its foot instead: taking height from the pane would resize the
//! desktop it is about to go back to.

use iced::Widget as _;
use std::time::Instant;

use iced::border::Radius;
use iced::widget::button::Status as BtnStatus;
use iced::widget::{button, column, container, text, Space};
use iced::{Background, Border, Color, Element, Length, Padding};

use crate::app::{Message, Oryxis, TabsMessage, TerminalMessage};
use crate::i18n::t;
use crate::reconnect::{LinkLoss, Wait};
use crate::state::{Pane, PaneContent, PaneEndVerdict, PaneOrigin, RemoteDesktopStatus};
use crate::theme::OryxisColors;
use crate::widgets::dir_row;

/// The bar's height, the countdown strip on its edge included.
const HEIGHT: f32 = 44.0;

/// Which of its parts fit, by the pane's width. The title and the way
/// back are never dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fits {
    keys: bool,
    all: bool,
    second: bool,
}

impl Fits {
    fn in_width(width: f32) -> Self {
        // A pane not laid out yet reports no width; the next frame knows.
        let width = if width > 0.0 { width } else { f32::MAX };
        Self { keys: width >= 620.0, all: width >= 760.0, second: width >= 380.0 }
    }
}

/// What the bar is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    /// Something is being tried.
    Trying,
    /// The link is gone and it is the user's move.
    Lost,
    /// Over because somebody ended it.
    Over,
}

/// The account of a lost link, as the bar puts it.
fn lost_detail(loss: &LinkLoss, limit: u32, now: Instant) -> String {
    if let Some(wait) = loss.wait {
        return if loss.waiting_for_network {
            t("pane_lost_after_sleep").to_string()
        } else {
            t("pane_lost_countdown")
                .replace("{secs}", &wait.seconds_left(now).to_string())
                .replace("{attempt}", &(loss.tries + 1).min(limit.max(1)).to_string())
                .replace("{of}", &limit.max(1).to_string())
        };
    }
    match &loss.reason {
        Some(reason) if loss.tries > 1 => t("pane_lost_gave_up")
            .replace("{count}", &loss.tries.to_string())
            // Last, so a server's words are never read as a template.
            .replacen("{reason}", &one_line(reason), 1),
        Some(reason) => one_line(reason),
        None => String::new(),
    }
}

/// A reason as one line of the bar: a server can send several. Without
/// the engine's own "Connection failed", which the title already says.
fn one_line(reason: &str) -> String {
    let reason = reason.strip_prefix("Connection failed: ").unwrap_or(reason);
    reason.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Oryxis {
    /// The bar for `pane`, or `None` while there is nothing to say.
    pub(super) fn pane_end_bar<'a>(&self, pane: &'a Pane, is_focused: bool) -> Option<Element<'a, Message>> {
        let tab_idx = self.pane_tab_index(pane.id)?;
        let tab = self.tabs.get(tab_idx)?;
        let alone = tab.pane_grid.panes.len() == 1;
        let now = Instant::now();
        let colors = OryxisColors::t();
        // A shell of this machine is started again, not connected to.
        // Both are read: a saved Local host has a host's origin.
        let local = matches!(pane.origin, PaneOrigin::Local(_))
            || pane.term().is_some_and(|t| matches!(t.end_verdict, Some(PaneEndVerdict::Exited(_))));
        let fits = Fits::in_width(pane.bounds.get().width);

        let mut wait: Option<Wait> = None;
        let mut dialing = false;
        let (tone, title, detail) = match &pane.content {
            PaneContent::Blank => return None,
            PaneContent::RemoteDesktop(desktop) => match &desktop.status {
                RemoteDesktopStatus::Ended(reason) => (Tone::Over, t("pane_ended"), one_line(reason)),
                _ => return None,
            },
            PaneContent::Terminal(term) => match (&term.link_loss, &term.end_verdict) {
                (Some(loss), _) if term.connecting => {
                    dialing = true;
                    let limit = self.reconnect_limit(pane.id);
                    let detail = if loss.automatic && limit > 0 {
                        t("pane_lost_attempt")
                            .replace("{attempt}", &loss.tries.clamp(1, limit).to_string())
                            .replace("{of}", &limit.to_string())
                    } else {
                        String::new()
                    };
                    (Tone::Trying, t("pane_lost_dialing"), detail)
                }
                _ if term.connecting || !term.ended => return None,
                (_, Some(PaneEndVerdict::LoggedOut)) => {
                    (Tone::Over, t("pane_ended"), t("pane_logged_out").to_string())
                }
                // How it exited, when that says more than the title.
                (_, Some(verdict @ PaneEndVerdict::Exited(exit))) => {
                    let failed = exit.as_ref().is_some_and(|e| e.signal.is_some() || e.code != 0);
                    (Tone::Over, t("pane_ended"), if failed { verdict.text() } else { String::new() })
                }
                // A plugin's session (ECS Exec, SSM, kubectl) ends the same
                // way whether its shell exited or its link went.
                _ if term.plugin_backed => (Tone::Over, t("pane_ended"), String::new()),
                (loss, _) => {
                    let detail = loss
                        .as_ref()
                        .map(|loss| lost_detail(loss, self.reconnect_limit(pane.id), now))
                        .unwrap_or_default();
                    wait = loss.as_ref().and_then(|l| l.wait);
                    let tone = if wait.is_some() { Tone::Trying } else { Tone::Lost };
                    (tone, t("pane_lost"), detail)
                }
            },
        };

        let (glyph, tint) = match tone {
            Tone::Trying if dialing => (iced_fonts::lucide::loader_circle(), colors.warning),
            Tone::Trying => (iced_fonts::lucide::unplug(), colors.warning),
            Tone::Lost => (iced_fonts::lucide::unplug(), colors.error),
            Tone::Over => (iced_fonts::lucide::log_out(), colors.text_muted),
        };

        // The keys act on the focused pane, and only when no sibling is
        // still reading what is typed here.
        let keys = fits.keys && is_focused && !tab.keys_reach_live_siblings();
        let mut actions: Vec<Element<'a, Message>> = Vec::with_capacity(3);
        if dialing {
            actions.push(bar_button(
                t("cancel").to_string(),
                None,
                Message::Terminal(TerminalMessage::StopReconnecting(pane.id)),
                false,
            ));
        } else {
            if fits.second {
                actions.push(if wait.is_some() {
                    bar_button(
                        t("pane_lost_stop").to_string(),
                        None,
                        Message::Terminal(TerminalMessage::StopReconnecting(pane.id)),
                        false,
                    )
                } else {
                    let (label, close) = if alone {
                        (t("close_tab"), Message::Tabs(TabsMessage::CloseTab(tab_idx)))
                    } else {
                        (t("pane_ended_close"), Message::Terminal(TerminalMessage::ClosePane(Some(pane.id))))
                    };
                    bar_button(label.to_string(), keys.then_some("Ctrl D"), close, false)
                });
            }
            let lost = if fits.all && tone != Tone::Over { self.lost_pane_count() } else { 0 };
            if lost > 1 {
                actions.push(bar_button(
                    t("pane_lost_reconnect_all").replace("{count}", &lost.to_string()),
                    None,
                    Message::Terminal(TerminalMessage::ReconnectAll),
                    false,
                ));
            }
            // Only where there is something to bring back: a host that
            // was deleted meanwhile leaves the bar with Close alone.
            if self.pane_can_reconnect(tab_idx, pane.id) {
                let label = if local { t("pane_ended_restart") } else { t("reconnect") };
                actions.push(bar_button(
                    label.to_string(),
                    keys.then_some("Enter"),
                    Message::Terminal(TerminalMessage::ReconnectPane(pane.id)),
                    true,
                ));
            }
        }

        let words = dir_row(vec![
            text(title)
                .size(13)
                .font(iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::new(crate::theme::ui_family()) })
                .color(colors.text_primary)
                .wrapping(text::Wrapping::None)
                .boxed(),
            container(
                text(detail)
                    .size(12)
                    .color(colors.text_secondary)
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::End),
            )
            .width(Length::Fill)
            .align_x(crate::widgets::dir_align_x())
            .boxed(),
        ])
        .spacing(10)
        .align_y(iced::Alignment::Center);

        let content = dir_row(vec![
            glyph.size(15).color(tint).boxed(),
            container(words).width(Length::Fill).clip(true).boxed(),
            dir_row(actions).spacing(8).align_y(iced::Alignment::Center).boxed(),
        ])
        .spacing(10)
        .align_y(iced::Alignment::Center);

        // The countdown, as the part of the wait that is left. Always a
        // slot, so the bar keeps its shape.
        let left = wait.map_or(0, |w| (w.left(now) * 1000.0).round() as u16);
        let strip = dir_row(vec![
            strip_part(left, colors.warning),
            strip_part(1000 - left, colors.border),
        ]);
        Some(
            container(column![
                strip,
                container(content)
                    .padding(Padding::from([0.0, 12.0]))
                    .center_y(Length::Fill)
                    .width(Length::Fill),
            ])
            .width(Length::Fill)
            .height(Length::Fixed(HEIGHT))
            .clip(true)
            .style(move |_: &iced::Theme| container::Style {
                background: Some(Background::Color(colors.bg_surface)),
                ..Default::default()
            })
            .boxed(),
        )
    }
}

/// A share of the edge strip, in thousandths of the bar's width.
fn strip_part<'a>(share: u16, color: Color) -> Element<'a, Message> {
    let width = if share == 0 { Length::Fixed(0.0) } else { Length::FillPortion(share) };
    container(Space::new())
        .width(width)
        .height(Length::Fixed(2.0))
        .style(move |_: &iced::Theme| container::Style {
            background: Some(Background::Color(color)),
            ..Default::default()
        })
        .boxed()
}

/// One of the bar's buttons, with the key that does the same beside its
/// label.
fn bar_button<'a>(label: String, key: Option<&'static str>, msg: Message, primary: bool) -> Element<'a, Message> {
    let c = OryxisColors::t();
    let fg = if primary { c.button_text } else { c.text_primary };
    let mut parts: Vec<Element<'a, Message>> = vec![
        text(label)
            .size(12)
            .font(iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::new(crate::theme::ui_family()) })
            .color(fg)
            .wrapping(text::Wrapping::None)
            .boxed(),
    ];
    if let Some(key) = key {
        let edge = Color { a: 0.45, ..fg };
        parts.push(
            container(text(key).size(10).color(fg).wrapping(text::Wrapping::None))
                .padding(Padding::from([1.0, 5.0]))
                .style(move |_: &iced::Theme| container::Style {
                    border: Border { radius: Radius::from(4.0), width: 1.0, color: edge },
                    ..Default::default()
                })
                .boxed(),
        );
    }
    button(
        container(dir_row(parts).spacing(8).align_y(iced::Alignment::Center)).center_y(Length::Fixed(26.0)),
    )
    .padding(Padding::from([0.0, 14.0]))
    .on_press(msg)
    .style(move |_, status| {
        let c = OryxisColors::t();
        let (bg, edge) = if primary {
            let lift = |by: f32| Color {
                r: (c.accent.r + by).clamp(0.0, 1.0),
                g: (c.accent.g + by).clamp(0.0, 1.0),
                b: (c.accent.b + by).clamp(0.0, 1.0),
                ..c.accent
            };
            let bg = match status {
                BtnStatus::Hovered => lift(0.05),
                BtnStatus::Pressed => lift(-0.05),
                _ => c.accent,
            };
            (bg, bg)
        } else {
            match status {
                BtnStatus::Hovered => (c.bg_hover, c.text_muted),
                BtnStatus::Pressed => (c.bg_selected, c.text_muted),
                _ => (Color::TRANSPARENT, c.border),
            }
        };
        button::Style {
            background: Some(Background::Color(bg)),
            border: Border { radius: Radius::from(6.0), width: 1.0, color: edge },
            ..Default::default()
        }
    })
    .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_pane_keeps_the_way_back_and_drops_the_rest_in_order() {
        assert_eq!(Fits::in_width(1200.0), Fits { keys: true, all: true, second: true });
        assert_eq!(Fits::in_width(700.0), Fits { keys: true, all: false, second: true });
        assert_eq!(Fits::in_width(500.0), Fits { keys: false, all: false, second: true });
        assert_eq!(Fits::in_width(300.0), Fits { keys: false, all: false, second: false });
        // Not laid out yet: nothing is hidden on a guess.
        assert_eq!(Fits::in_width(0.0), Fits::in_width(1200.0));
    }

    #[test]
    fn the_detail_counts_the_try_that_is_coming() {
        let now = Instant::now();
        let loss = LinkLoss::dropped(now, 5);
        let said = lost_detail(&loss, 5, now);
        assert!(said.contains('5') && said.contains('1'), "{said}");
    }

    #[test]
    fn a_server_cannot_break_the_line_or_the_template() {
        let now = Instant::now();
        let mut loss = LinkLoss::default();
        loss.tries = 3;
        loss.reason = Some("Connection failed: no\r\nroute {count}".into());
        let said = lost_detail(&loss, 3, now);
        assert!(said.ends_with("no route {count}"), "{said}");
    }

    #[test]
    fn a_pane_that_never_tries_says_no_more_than_it_knows() {
        let now = Instant::now();
        assert_eq!(lost_detail(&LinkLoss::dropped(now, 0), 0, now), "");
    }
}
