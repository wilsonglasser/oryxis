//! Terminal view + AI chat sidebar.

use iced::Widget as _;
use std::sync::Arc;

use iced::border::Radius;
use iced::widget::{
    button, canvas, column, container, row, scrollable, text, text_input, MouseArea, Space,
};
use iced::widget::button::Status as BtnStatus;
use iced::{Background, Border, Color, Element, Length, Padding};

use oryxis_terminal::widget::TerminalView;

use crate::app::{TerminalMessage, ZmodemMessage, AiMessage, Message, Oryxis};
use crate::i18n::t;
use crate::state::TerminalTab;
use crate::theme::OryxisColors;
use crate::widgets::dir_row;

use crate::util::truncate_middle;

impl Oryxis {
    pub(crate) fn view_terminal(&self) -> Element<'_, Message> {
        // Hybrid tab in Files mode: the tab's whole content area is the
        // dual-pane SFTP surface (its state hoisted into `self.sftp` by
        // the toggle / SelectTab; the owner check keeps a broken
        // invariant from ever rendering another surface's data). The
        // PTY keeps running underneath and output keeps processing.
        if let Some(tab) = self.cur_active_tab().and_then(|idx| self.tabs.get(idx))
            && tab.files_mode
            && self.cur_hybrid_owner() == Some(tab._id)
        {
            // A ZMODEM transfer stays visible here too: the hidden PTY
            // keeps processing output, so a remote `sz` can seize the
            // pane while the files surface is up.
            let mut stack = iced::widget::Stack::<iced::Element<'_, _>>::new().push(self.view_sftp());
            if let Some(zm) = self.transfer_edge_overlay() {
                stack = stack.push(zm);
            }
            return stack.boxed();
        }
        // Which sidebar regions are on screen (issue #102): each side
        // is open on the tab AND has at least one available tab. Both
        // recordings reset here, before either region renders, so a
        // frame with one region open never leaves the other's stale
        // rows behind.
        use crate::state::SidebarSide;
        let (sidebar_left, sidebar_right) = self
            .cur_active_tab()
            .and_then(|idx| self.tabs.get(idx))
            .map(|tab| {
                (
                    self.sidebar_region_shown(tab, SidebarSide::Left),
                    self.sidebar_region_shown(tab, SidebarSide::Right),
                )
            })
            .unwrap_or((false, false));
        self.sidebar_nav_reset();

        let terminal_area: Element<'_, Message> = if let Some(tab_idx) = self.cur_active_tab() {
            if let Some(tab) = self.tabs.get(tab_idx) {
                // Render the tab's panes through a `pane_grid`. With one
                // pane this is visually identical to the old single canvas;
                // splits add cells. Each cell gets a focus border (only
                // visible once there's more than one pane) and the grid
                // wires click-to-focus + drag-to-resize.
                let focused = tab.focused;
                let multipane = tab.pane_grid.panes.len() > 1;
                // Which edges of each pane border a sibling. The panes sit
                // flush (no gutter), so the only way to grab a divider is
                // for the pane to hand that strip back to the grid; doing
                // it only on shared edges keeps the grid's outer border
                // fully selectable. Relative coordinates are enough, so
                // the regions are laid out at an arbitrary size.
                // A visible gutter belongs to no pane, so it IS the handle
                // and the panes keep all their pixels. Only when the panes
                // sit flush does each one have to hand a strip back.
                let gap = self.vaults.cur().prefs.pane_gap.parse::<f32>().unwrap_or(0.0).clamp(0.0, 24.0);
                let neighbours: std::collections::HashMap<_, _> = if multipane && gap <= 0.0 {
                    const UNIT: f32 = 1000.0;
                    let regions = tab.pane_grid.layout().pane_regions(
                        0.0,
                        0.0,
                        iced::Size::new(UNIT, UNIT),
                    );
                    regions
                        .iter()
                        .map(|(handle, r)| {
                            const EPS: f32 = 0.5;
                            const GRAB: f32 = 4.0;
                            let edge = |touching: bool| if touching { 0.0 } else { GRAB };
                            (
                                *handle,
                                (
                                    edge(r.y <= EPS),
                                    edge(r.x + r.width >= UNIT - EPS),
                                    edge(r.y + r.height >= UNIT - EPS),
                                    edge(r.x <= EPS),
                                ),
                            )
                        })
                        .collect()
                } else {
                    std::collections::HashMap::new()
                };
                // Broadcast input (C2): while armed, every participating pane
                // wears a 2px warning-tinted border so it is unmistakable that
                // keystrokes fan out to all of them at once.
                let broadcast = tab.broadcast;
                // Headers are a SPLIT-tab affordance (issue #208): a lone
                // pane has no sibling to tell itself apart from, and its
                // end-of-session card is the answer it already has.
                let headers = multipane && self.vaults.cur().prefs.pane_headers;
                // The body of a pane, shared by both grids below: the title
                // bar is part of the content's TYPE, so a grid with headers
                // and one without are two different widgets.
                macro_rules! pane_body {
                    ($pane:expr, $pane_data:expr) => {{
                    let pane = $pane;
                    let pane_data = $pane_data;
                    let is_focused = pane == focused;
                    // The outline (focus accent, or the warning tint while
                    // broadcasting) is drawn INSIDE `render_pane_canvas`, as a
                    // layer above the terminal canvas. It used to live here as
                    // this container's border and was invisible: the canvas
                    // fills the container and paints over it (#113). Gated on
                    // `multipane` there, since a lone pane has nothing to be
                    // distinguished from and broadcast is inert on it.
                    let content = iced::widget::pane_grid::Content::new(
                        container(self.render_pane_canvas(
                            pane_data,
                            is_focused,
                            broadcast,
                            multipane,
                            neighbours.get(&pane).copied().unwrap_or((0.0, 0.0, 0.0, 0.0)),
                        ))
                        .width(Length::Fill)
                        .height(Length::Fill),
                    );
                    (content, is_focused)
                    }};
                }
                macro_rules! finish_grid {
                    ($grid:expr) => {
                        $grid
                .on_click(|v| Message::Terminal(TerminalMessage::FocusPane(v)))
                // The panes sit FLUSH: no gutter at all (owner call). The
                // divider stays grabbable because each pane declines
                // presses in a 4 px strip along the edges it shares with a
                // sibling (`with_resize_margins`), so the grid gets them
                // and no text selection starts. The leeway is back at 8
                // now that nothing competes for those pixels.
                .on_resize(8, |v| Message::Terminal(TerminalMessage::ResizePane(v)))
                // Rearranging the grid by dragging a pane (issue #208
                // item 4). Wired unconditionally on purpose: the widget
                // gates itself twice over, and both gates are the ones
                // we would have written. It refuses to start a drag on a
                // pane with no title bar (`Content::can_be_dragged_at`),
                // so this is inert unless the header preference put one
                // there, and it drops the handler entirely while a pane
                // is maximized, so a zoomed tab cannot be rearranged
                // underneath its own zoom.
                //
                // The target is resolved by the grid rather than by
                // `pane_drop::drop_target_at`, which exists for the
                // OTHER gesture: a tab dragged out of the strip never
                // enters the widget's dragging state, so nothing there
                // computes a target or paints a preview and we have to.
                // A drag that starts on a pane does both for us, and
                // restating them here would be a second answer drawn
                // over the widget's own.
                .on_drag(|v| Message::Terminal(TerminalMessage::PaneDrag(v)))
                .style(|_| iced::widget::pane_grid::Style {
                    // The drop preview and the split lines, in the app's
                    // accent rather than the fork default's, which reads
                    // `Theme::palette().primary` from iced's own theme
                    // and has no idea what an Oryxis palette looks like.
                    hovered_region: iced::widget::pane_grid::Highlight {
                        background: Background::Color(Color {
                            a: 0.25,
                            ..OryxisColors::t().accent
                        }),
                        border: Border {
                            width: 2.0,
                            color: OryxisColors::t().accent,
                            radius: Radius::from(0.0),
                        },
                    },
                    hovered_split: iced::widget::pane_grid::Line {
                        color: OryxisColors::t().accent,
                        width: 2.0,
                    },
                    picked_split: iced::widget::pane_grid::Line {
                        color: OryxisColors::t().accent,
                        width: 2.0,
                    },
                })
                .spacing(if multipane { gap } else { 0.0 })
                .width(Length::Fill)
                .height(Length::Fill)
                .boxed()
                    };
                }
                let grid: Element<'_, Message> = if headers {
                    finish_grid!(iced::widget::pane_grid(
                        &tab.pane_grid,
                        move |pane, pane_data, _max| {
                            let (content, is_focused) = pane_body!(pane, pane_data);
                            content.title_bar(self.pane_header(tab, pane_data, is_focused))
                        }
                    ))
                } else {
                    finish_grid!(iced::widget::pane_grid(
                        &tab.pane_grid,
                        move |pane, pane_data, _max| pane_body!(pane, pane_data).0
                    ))
                };

                // The AI/sidebar toggle now lives in the tab bar (panel
                // button right of `+`), so the terminal canvas no longer
                // carries its own floating sparkle overlay.
                //
                // `spacing` only puts air BETWEEN panes, so a gap alone
                // left the outer panes flush against the window while
                // their shared edges breathed. Matching the outer padding
                // to the gap makes every boundary the same width, which
                // is what "gap" reads as; without it the setting looks
                // half-applied (field report).
                let term_with_toggle: Element<'_, Message> =
                    if multipane && gap > 0.0 {
                        container(grid).padding(gap).boxed()
                    } else {
                        grid.boxed()
                    };
                // The snippet bar (issue #266) under the panes, so "the
                // terminal above" is the one it types into. Its slot is
                // always pushed: a bar that comes and goes must not
                // change the index the grid's widget state is found at.
                let term_with_toggle: Element<'_, Message> = column![
                    term_with_toggle,
                    self.snippet_bar().unwrap_or_else(|| Space::new().boxed()),
                ]
                .width(Length::Fill)
                .height(Length::Fill)
                .boxed();

                // The session-group editor renders here, as a sibling of the
                // grid inside the terminal area, the same way the chat sidebar
                // does. Wrapping the whole terminal container from outside
                // (view_content) instead left the canvas eating clicks meant
                // for the panel, so keep it inside.
                if sidebar_left || sidebar_right || self.vaults.cur().panels.session_group_panel {
                    // Region sides are explicit physical edges (issues
                    // #85 / #102), like the #87 tab-bar dock, so a plain
                    // Row (not dir_row) places them, RTL must not flip a
                    // side the user chose. The session-group editor
                    // keeps its trailing position, outside even the
                    // right region.
                    let mut children: Vec<Element<'_, Message>> = Vec::new();
                    if sidebar_left {
                        children.push(self.view_terminal_sidebar(tab, SidebarSide::Left));
                    }
                    children.push(term_with_toggle);
                    if sidebar_right {
                        children.push(self.view_terminal_sidebar(tab, SidebarSide::Right));
                    }
                    if self.vaults.cur().panels.session_group_panel {
                        children.push(self.view_session_group_panel());
                    }
                    iced::widget::Row::with_children(children)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .boxed()
                } else {
                    term_with_toggle
                }
            } else {
                container(text(t("no_active_session")).size(14).color(OryxisColors::t().text_muted))
                    .center(Length::Fill).boxed()
            }
        } else {
            container(text(t("no_active_session")).size(14).color(OryxisColors::t().text_muted))
                .center(Length::Fill).boxed()
        };

        // The terminal's own backdrop, and the only layer that carries
        // the opacity: the canvas hands its full-bounds fill over to
        // this container (`with_transparent_bg`) precisely so the colour
        // is painted once. Panes, split gutters and the empty
        // no-session area all sit on it, so they fade together instead
        // of one translucent rectangle floating on an opaque plate.
        let backdrop_alpha = self.terminal_backdrop_alpha();
        let base = container(terminal_area)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_: &iced::Theme| container::Style {
                background: Some(Background::Color(Color {
                    a: backdrop_alpha.unwrap_or(1.0),
                    ..OryxisColors::t().terminal_bg
                })),
                ..Default::default()
            });
        // The pane's transfer, over the terminal's bottom edge only when
        // no sidebar and no status bar can hold it. The toast
        // chip is NOT layered here: it mounts at the window root
        // (`root_view.rs`), so notifications raised while the user sits
        // in the Dashboard / Settings views are visible too.
        let mut stack = iced::widget::Stack::<iced::Element<'_, _>>::new().push(base.boxed());
        if let Some(zm) = self.transfer_edge_overlay() {
            stack = stack.push(zm);
        }
        stack.boxed()
    }

    /// The pane the window's OS input method falls back to: the active
    /// tab's focused pane, while this window draws it as a terminal (not
    /// its connect card, not its Files mode) on an unlocked vault. Read by
    /// the window root's `ime_host`, which asks for the method only when
    /// no field of the view asked first.
    pub(crate) fn terminal_ime_target(&self) -> Option<crate::widgets::ImeTarget> {
        if !matches!(self.vaults.cur().vault_ui.state, crate::state::VaultState::Unlocked)
            || self.start_picker_here()
            || !self.terminal_surface_visible()
        {
            return None;
        }
        let tab = self.cur_active_tab().and_then(|idx| self.tabs.get(idx))?;
        if tab.files_mode && self.cur_hybrid_owner() == Some(tab._id) {
            return None;
        }
        let (pane, term) = tab.active().split_term()?;
        Some(crate::widgets::ImeTarget {
            bounds: pane.bounds.clone(),
            terminal: Arc::clone(&term.terminal),
            font_size: self.terminal_font_px(),
            font_name: self.vaults.cur().terminal_font_name.clone(),
            font_weight: self.vaults.cur().terminal_font_weight.font_weight(),
        })
    }

    /// The active pane's own transfer, a ZMODEM session (in-band, PTY
    /// diverted) or an OS-drop SFTP upload (out-of-band, terminal stays
    /// live), read for drawing: direction verb, entry name, byte progress
    /// and the Cancel it answers to. `None` when idle. The two never
    /// coexist on a pane (the drop router refuses a second transfer), so
    /// ZMODEM being checked first is not a preference.
    pub(crate) fn pane_transfer(&self) -> Option<PaneTransfer> {
        let (head, pane) = self.cur_active_tab().and_then(|i| self.tabs.get(i))?.active().split_term()?;
        let pane_id = head.id;
        let (verb, name, batch, transferred, total, cancel) = if let Some(zm) = pane.zmodem.as_ref() {
            let verb = match zm.direction {
                oryxis_zmodem::Direction::Download => t("zmodem_downloading"),
                oryxis_zmodem::Direction::Upload => t("zmodem_uploading"),
            };
            (
                verb,
                zm.file_name.as_deref().unwrap_or("…"),
                zm.batch,
                zm.transferred,
                zm.total,
                Message::Zmodem(ZmodemMessage::ZmodemCancel(pane_id)),
            )
        } else {
            let up = pane.drop_upload.as_ref()?;
            (
                t("zmodem_uploading"),
                up.file_name.as_deref().unwrap_or("…"),
                up.batch,
                up.transferred,
                up.total,
                Message::Terminal(TerminalMessage::TerminalDropCancel(pane_id)),
            )
        };
        // Multi-file position; numeric, so no i18n needed.
        let batch = batch.map(|(k, n)| format!(" ({k}/{n})")).unwrap_or_default();
        let count = match total {
            Some(total) => format!("{} / {}", fmt_bytes(transferred), fmt_bytes(total)),
            None => fmt_bytes(transferred),
        };
        Some(PaneTransfer {
            title: format!("{verb} {name}{batch}"),
            count,
            pct: total
                .filter(|t| *t > 0)
                .map(|total| (transferred as f32 / total as f32).clamp(0.0, 1.0)),
            cancel,
        })
    }

    /// Where the active pane's transfer is drawn, so it never covers the
    /// terminal while somewhere else can hold it: the foot of a sidebar
    /// region (the one showing Files when both are up, else whichever
    /// is), else the status bar, else, with neither on screen, a strip
    /// along the terminal's bottom edge. A Files-mode tab draws no
    /// sidebar, so it starts at the status bar.
    pub(crate) fn pane_transfer_place(&self) -> PaneTransferPlace {
        use crate::state::{SidebarSide, TerminalSidebarTab};
        if let Some(tab) = self.cur_active_tab().and_then(|i| self.tabs.get(i))
            && !tab.files_mode
        {
            let shown: Vec<SidebarSide> = [SidebarSide::Right, SidebarSide::Left]
                .into_iter()
                .filter(|side| self.sidebar_region_shown(tab, *side))
                .collect();
            let files = shown
                .iter()
                .copied()
                .find(|side| self.sidebar_region_tab(*side) == Some(TerminalSidebarTab::Files));
            if let Some(side) = files.or_else(|| shown.first().copied()) {
                return PaneTransferPlace::Sidebar(side);
            }
        }
        if self.vaults.cur().prefs.show_status_bar && !self.immersive_fullscreen() {
            PaneTransferPlace::StatusBar
        } else {
            PaneTransferPlace::TerminalEdge
        }
    }

    /// The active pane's transfer as the strip the sidebar Files tab
    /// draws for its own transfers (`progress_strip`), stacked for a
    /// sidebar's width when `narrow`.
    pub(crate) fn pane_transfer_strip(&self, narrow: bool) -> Option<(Message, Element<'_, Message>)> {
        let up = self.pane_transfer()?;
        let cancel = up.cancel.clone();
        Some((
            cancel,
            crate::views::sftp::progress_strip(up.title, up.count, None, up.pct, up.cancel, narrow),
        ))
    }

    /// The strip along the terminal's bottom edge, for the one case with
    /// no sidebar and no status bar to hold it (`TerminalEdge`): laid
    /// over the terminal rather than beside it, because taking rows from
    /// the grid would resize the PTY for the length of a transfer.
    fn transfer_edge_overlay(&self) -> Option<Element<'_, Message>> {
        if self.pane_transfer_place() != PaneTransferPlace::TerminalEdge {
            return None;
        }
        let (_, strip) = self.pane_transfer_strip(false)?;
        Some(
            column![Space::new().height(Length::Fill), strip]
                .width(Length::Fill)
                .height(Length::Fill)
                .boxed(),
        )
    }

    /// Bottom-center toast chip, or `None` when no toast is pending.
    /// Mounted at the window root (`root_view.rs`) so it floats over
    /// every unlocked view, not just the terminal; the chat sidebar no
    /// longer renders its own copy (that only showed while it was open).
    pub(crate) fn toast_overlay(&self) -> Option<Element<'_, Message>> {
        // In the window the user is working in, not in every one.
        if !self.input_here() {
            return None;
        }
        let toast = self.toast.as_ref()?;
        let chip_style = |_: &iced::Theme| container::Style {
            background: Some(Background::Color(Color {
                a: 0.95,
                ..OryxisColors::t().bg_selected
            })),
            border: Border {
                radius: Radius::from(8.0),
                color: OryxisColors::t().border,
                width: 1.0,
            },
            ..Default::default()
        };
        let label = text(toast.text.clone())
            .size(11)
            .color(OryxisColors::t().text_primary)
            .boxed();
        // `dir_row`, not `row!`: the action follows the text in reading
        // order, so under RTL it belongs on the other side. The action is
        // a button, so it captures its own press and the chip's dismiss
        // below never sees it.
        let line = match toast.action.as_ref() {
            Some((action_label, action)) => dir_row(vec![
                label,
                button(text(action_label.clone()).size(11))
                    .on_press(action.clone())
                    .padding(Padding { top: 1.0, right: 6.0, bottom: 1.0, left: 6.0 })
                    .style(|_, status| {
                        let c = OryxisColors::t();
                        let (bg, fg) = match status {
                            BtnStatus::Hovered => (Some(Background::Color(c.bg_hover)), c.accent),
                            BtnStatus::Pressed => (Some(Background::Color(c.bg_surface)), c.accent),
                            _ => (None, c.accent),
                        };
                        button::Style {
                            background: bg,
                            text_color: fg,
                            border: Border { radius: Radius::from(4.0), ..Default::default() },
                            ..Default::default()
                        }
                    })
                    .boxed(),
            ])
            .spacing(6),
            None => dir_row(vec![label]),
        };
        // Clicking anywhere on the chip (its padding included) dismisses
        // it immediately. Only the chip is interactive; the surrounding
        // Fill stays transparent to clicks so it never steals input from
        // the terminal underneath.
        let chip = MouseArea::new(
            container(line.align_y(iced::Alignment::Center))
                .padding(Padding { top: 5.0, right: 12.0, bottom: 5.0, left: 12.0 })
                .style(chip_style),
        )
        .on_press(Message::ToastDismiss)
        .interaction(iced::mouse::Interaction::Pointer);
        Some(
            container(
                column![
                    Space::new().height(Length::Fill),
                    container(chip)
                        .width(Length::Fill)
                        .align_x(iced::alignment::Horizontal::Center),
                    Space::new().height(Length::Fixed(48.0)),
                ]
                .width(Length::Fill)
                .height(Length::Fill),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .boxed(),
        )
    }

    /// Build the terminal canvas for one pane, applying the global font /
    /// rendering settings. Shared by every `pane_grid` cell. `is_focused`
    /// gates mouse-tracking reports so a focus-click on an inactive pane
    /// doesn't inject a stray report.
    /// The user's chords for the gestures the terminal widget performs
    /// itself (copy / select-all / scrollback paging, all of which need
    /// canvas state the dispatcher can't reach).
    ///
    /// Hands the widget a matcher instead of a chord table so the
    /// binding model stays in one place: `HotkeyBindings::match_event`
    /// is the same code the router runs, so a rebind can't mean one
    /// thing here and another there. The lists are cloned because
    /// `TerminalView` carries no lifetime; they hold one or two chords
    /// each, so it costs nothing per pane per frame.
    pub(crate) fn terminal_chord_resolver(&self) -> oryxis_terminal::widget::ChordResolver {
        use crate::hotkeys::HotkeyAction::*;
        use oryxis_terminal::widget::TerminalChordAction;
        let get = |a| self.hotkey_bindings.get(&a).cloned().unwrap_or_default();
        let copy = get(TerminalCopy);
        // Shift+Insert by default (the xterm / kitty / Alacritty PRIMARY
        // paste chord). Checked after Copy on purpose: if someone binds
        // both onto the same chord, the non-destructive one should win
        // the tie.
        let paste_selection = get(TerminalPasteSelection);
        let select_all = get(TerminalSelectAll);
        let page_up = get(ScrollbackPageUp);
        let page_down = get(ScrollbackPageDown);
        Box::new(move |event| {
            let iced::keyboard::Event::KeyPressed { key, physical_key, modifiers: mods, .. } = event
            else {
                return None;
            };
            // The same key the router matches: the layout's character
            // when it is ASCII, the US position's when the layout types
            // another script (PR #270). The two matchers have to agree:
            // the router's `TerminalCopy` arm only swallows the press on
            // the widget's behalf, so a copy chord this matcher declines
            // is consumed and performed by nobody.
            let key = &crate::hotkeys::chord_key(key, physical_key, mods);
            // Mirror the router's terminal gate: a chord that is a bare
            // control sequence (a user rebinding Copy to Ctrl+C, say)
            // must reach the PTY as its control byte, NOT trigger the
            // widget gesture. Without this the router lets ^C fall
            // through to the PTY (SIGINT) while the widget ALSO copies,
            // so one keystroke both copies and kills the process. The
            // widget only runs with the PTY owning keys, so the gate is
            // unconditional here (no find-bar exemption to weigh).
            let live = |b: &crate::hotkeys::HotkeyBinding| !b.is_terminal_control_sequence();
            if copy.match_event_where(key, mods, live).is_some() {
                Some(TerminalChordAction::Copy)
            } else if paste_selection.match_event_where(key, mods, live).is_some() {
                Some(TerminalChordAction::PasteSelection)
            } else if select_all.match_event_where(key, mods, live).is_some() {
                Some(TerminalChordAction::SelectAll)
            } else if page_up.match_event_where(key, mods, live).is_some() {
                Some(TerminalChordAction::ScrollPageUp)
            } else if page_down.match_event_where(key, mods, live).is_some() {
                Some(TerminalChordAction::ScrollPageDown)
            } else {
                None
            }
        })
    }

    /// The user's MOUSE bindings for the terminal canvas (middle-click
    /// paste and Ctrl+wheel zoom out of the box).
    ///
    /// Same contract as `terminal_chord_resolver`: the widget gets a
    /// matcher, not a table, so `HotkeyBinding::match_mouse` /
    /// `match_wheel` stay the single implementation.
    ///
    /// Which button pairs belong here is `HotkeyAction::mouse_binding_owner`,
    /// shared with `shortcuts::dispatch_mouse_binding` so the two can't
    /// both claim a press (it would fire twice) or both decline it.
    /// Declining here leaves the press uncaptured, which is exactly
    /// what lets the global handler pick it up. A wheel chord has no
    /// second owner to share with: the canvas is the only surface that
    /// reads the wheel, so every wheel chord is the widget's.
    pub(crate) fn terminal_mouse_resolver(&self) -> oryxis_terminal::widget::MouseResolver<Message> {
        use crate::hotkeys::{HotkeyAction, HotkeyBinding, MouseButton, WheelDirection};
        use oryxis_terminal::widget::{MouseGesture, MouseInput, TerminalChordAction};
        // Flattened at build time so the closure does one linear scan of
        // (usually) a single entry per press instead of walking the whole
        // action table.
        let bound: Vec<(HotkeyBinding, HotkeyAction)> = HotkeyAction::all()
            .iter()
            .filter_map(|a| self.hotkey_bindings.get(a).map(|binds| (*a, binds)))
            .flat_map(|(a, binds)| {
                binds.mouse_chords().chain(binds.wheel_chords()).map(move |b| (*b, a))
            })
            .collect();
        Box::new(move |input, mods| {
            // A pinch event reports every whole step it completed; the
            // action runs that many times (below), so a fast pinch zooms
            // as far as the fingers travelled.
            let repeat = match input {
                MouseInput::Pinch(_, steps) => steps.max(1),
                _ => 1,
            };
            let action = match input {
                MouseInput::Button(button) => {
                    let button = MouseButton::from_iced(button)?;
                    let action = bound
                        .iter()
                        .find(|(b, _)| b.match_mouse(button, mods))
                        .map(|(_, a)| *a)?;
                    if action.mouse_binding_owner(button)
                        != crate::hotkeys::MouseBindingOwner::Widget
                    {
                        return None;
                    }
                    action
                }
                MouseInput::Wheel(direction) => {
                    let direction = match direction {
                        oryxis_terminal::widget::WheelDirection::Up => WheelDirection::Up,
                        oryxis_terminal::widget::WheelDirection::Down => WheelDirection::Down,
                    };
                    bound
                        .iter()
                        .find(|(b, _)| b.match_wheel(direction, mods))
                        .map(|(_, a)| *a)?
                }
                // A pinch step IS a Ctrl+wheel notch: that is what
                // Windows delivers for one before any window sees it,
                // and answering the native gesture (macOS, Wayland) the
                // same way is what lets one toggle, one Shortcuts row
                // and one rebind cover it everywhere. Spreading the
                // fingers is wheel up (zoom in). The modifiers are
                // SYNTHESIZED, exactly Ctrl and nothing held: a hand
                // resting on Shift or Cmd while pinching must still
                // land on the chord, and matching is modifier-exact.
                MouseInput::Pinch(direction, _) => {
                    let direction = match direction {
                        oryxis_terminal::widget::PinchDirection::Out => WheelDirection::Up,
                        oryxis_terminal::widget::PinchDirection::In => WheelDirection::Down,
                    };
                    let mut ctrl = iced::keyboard::Modifiers::default();
                    ctrl.set(iced::keyboard::Modifiers::CTRL, true);
                    bound
                        .iter()
                        .find(|(b, _)| b.match_wheel(direction, &ctrl))
                        .map(|(_, a)| *a)?
                }
            };
            // The split is `HotkeyAction::widget_dispatched`: those five
            // need canvas state, everything else is the app's to run.
            Some(match action {
                HotkeyAction::TerminalCopy => MouseGesture::Widget(TerminalChordAction::Copy),
                HotkeyAction::TerminalPasteSelection => {
                    MouseGesture::Widget(TerminalChordAction::PasteSelection)
                }
                HotkeyAction::TerminalSelectAll => {
                    MouseGesture::Widget(TerminalChordAction::SelectAll)
                }
                HotkeyAction::ScrollbackPageUp => {
                    MouseGesture::Widget(TerminalChordAction::ScrollPageUp)
                }
                HotkeyAction::ScrollbackPageDown => {
                    MouseGesture::Widget(TerminalChordAction::ScrollPageDown)
                }
                // Only a zoom step is worth repeating: a pinch rebound to
                // anything else (a paste, a close) must run once, however
                // far the fingers travelled.
                other @ (HotkeyAction::FontZoomIn | HotkeyAction::FontZoomOut)
                    if repeat > 1 =>
                {
                    MouseGesture::Publish(Message::Tabs(
                        crate::messages::TabsMessage::RunHotkeyActionRepeated(other, repeat),
                    ))
                }
                other => MouseGesture::Publish(Message::Tabs(
                    crate::messages::TabsMessage::RunHotkeyAction(other),
                )),
            })
        })
    }

    /// A [`crate::state::PaneContent::Blank`] pane: the surface colour
    /// and nothing on it, still reporting where it was drawn so the
    /// hit-testing that reads `Pane::bounds` treats it like any pane.
    fn render_blank_pane<'a>(&self, pane: &'a crate::state::Pane) -> Element<'a, Message> {
        let surface = container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_: &iced::Theme| container::Style {
                background: Some(Background::Color(OryxisColors::t().bg_surface)),
                ..Default::default()
            })
            .boxed();
        crate::widgets::bounds_reporter(surface, pane.bounds.clone())
    }

    /// A remote desktop pane: the desktop, and over it what the session
    /// is doing while there is no desktop to show yet, or any more.
    fn render_remote_desktop_pane<'a>(
        &self,
        pane: &'a crate::state::Pane,
        desktop: &'a crate::state::RemoteDesktopPane,
    ) -> Element<'a, Message> {
        // The mouse goes straight from the widget to the session: nothing
        // of the app changes with it, so no message (a full update) per
        // pointer move. Only once the session is up.
        let live = matches!(desktop.status, crate::state::RemoteDesktopStatus::Connected { .. });
        // A machine taking the pointer's movement: a click holds the
        // cursor for it (`dispatch_embedded_desktop/pointer.rs`).
        let motion = live && desktop.relative_pointer && !desktop.view_only;
        let held = motion && self.desktop_holds_pointer(pane.id);
        let pointer = if motion {
            crate::widgets::DesktopPointer::Motion {
                held,
                grab: Message::RemoteDesktop(crate::app::RemoteDesktopMessage::GrabDesktopPointer(pane.id)),
            }
        } else {
            crate::widgets::DesktopPointer::Positions
        };
        let view = crate::widgets::remote_desktop_view(
            &desktop.surface,
            &desktop.tiles,
            &desktop.wake,
            live.then_some(&desktop.input),
            self.cur_scale_factor(),
            pointer,
        );
        let note: Option<String> = match &desktop.status {
            crate::state::RemoteDesktopStatus::Connecting => Some(t("connecting_status").to_string()),
            crate::state::RemoteDesktopStatus::Asking => Some(t("remote_desktop_cert_waiting").to_string()),
            crate::state::RemoteDesktopStatus::SigningIn => Some(t("remote_desktop_entra_waiting").to_string()),
            crate::state::RemoteDesktopStatus::Connected { .. } => None,
            crate::state::RemoteDesktopStatus::Reconnecting { .. } => None,
            crate::state::RemoteDesktopStatus::Ended(_) => None,
        };
        // Reconnecting: said over the last picture, on a plate so it reads
        // on any desktop. Always a slot, so the stack keeps its shape.
        let reconnecting: Element<'a, Message> = match desktop.status {
            crate::state::RemoteDesktopStatus::Reconnecting { attempt, of } => {
                let colors = OryxisColors::t();
                let said = t("remote_desktop_reconnecting")
                    .replace("{attempt}", &attempt.to_string())
                    .replace("{of}", &of.to_string());
                container(
                    container(text(said).size(13).color(colors.text_primary))
                        .padding([8, 14])
                        .style(move |_: &iced::Theme| container::Style {
                            background: Some(iced::Background::Color(colors.bg_surface)),
                            border: iced::Border { radius: 6.0.into(), width: 1.0, color: colors.border },
                            ..Default::default()
                        }),
                )
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .boxed()
            }
            _ => Space::new().boxed(),
        };
        // Over: the same card a terminal pane gets (Restart / Close),
        // saying why.
        let ended: Element<'a, Message> = match &desktop.status {
            crate::state::RemoteDesktopStatus::Ended(reason) => container(self.pane_ended_card(pane, Some(reason.clone())))
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .boxed(),
            _ => Space::new().boxed(),
        };
        let note: Element<'a, Message> = match note {
            Some(note) => container(text(note).size(13).color(OryxisColors::t().text_muted))
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .boxed(),
            None => Space::new().boxed(),
        };
        // Said on the pane while it takes every key, the app's included:
        // the way back is the chord the line names. Always a slot, so
        // the stack keeps its shape.
        let capture: Element<'a, Message> = if desktop.capture_all {
            let colors = OryxisColors::t();
            container(
                container(text(t("remote_desktop_capture_all")).size(12).color(colors.text_primary))
                    .padding([4, 10])
                    .style(move |_: &iced::Theme| container::Style {
                        background: Some(iced::Background::Color(colors.bg_surface)),
                        border: iced::Border { radius: 6.0.into(), width: 1.0, color: colors.border },
                        ..Default::default()
                    }),
            )
            .center_x(Length::Fill)
            .padding(8)
            .boxed()
        } else {
            Space::new().boxed()
        };
        // How the pointer reaches a machine taking movement: said at the
        // foot of the pane, the way back always named. Always a slot, so
        // the stack keeps its shape.
        let pointer_note: Element<'a, Message> = if motion {
            let colors = OryxisColors::t();
            let said = if held { t("remote_desktop_pointer_held") } else { t("remote_desktop_pointer_click") };
            container(
                container(text(said).size(12).color(colors.text_primary))
                    .padding([4, 10])
                    .style(move |_: &iced::Theme| container::Style {
                        background: Some(iced::Background::Color(colors.bg_surface)),
                        border: iced::Border { radius: 6.0.into(), width: 1.0, color: colors.border },
                        ..Default::default()
                    }),
            )
            .center_x(Length::Fill)
            .align_bottom(Length::Fill)
            .padding(8)
            .boxed()
        } else {
            Space::new().boxed()
        };
        // The desktop's bell, when the bell setting flashes: a brief veil
        // over the picture. Always a slot, so the stack keeps its shape.
        let flash: Element<'a, Message> = if desktop.bell_flash {
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_: &iced::Theme| container::Style {
                    background: Some(Background::Color(Color { a: 0.25, ..Color::WHITE })),
                    ..Default::default()
                })
                .boxed()
        } else {
            Space::new().boxed()
        };
        let stack = iced::widget::Stack::<Element<'_, Message>>::new()
            .push(view)
            .push(flash)
            .push(note)
            .push(reconnecting)
            .push(ended)
            .push(capture)
            .push(pointer_note)
            .boxed();
        crate::widgets::bounds_reporter(stack, pane.bounds.clone())
    }

    fn render_pane_canvas<'a>(
        &'a self,
        pane: &'a crate::state::Pane,
        is_focused: bool,
        tab_broadcast: bool,
        multipane: bool,
        // `(top, right, bottom, left)` strips handed back to the grid so
        // its dividers stay grabbable with the panes flush.
        resize_margins: (f32, f32, f32, f32),
    ) -> Element<'a, Message> {
        // What the pane shows decides how it is drawn; a new kind of
        // pane is a new arm here.
        let term: &'a crate::state::TerminalPane = match &pane.content {
            crate::state::PaneContent::Terminal(t) => t,
            crate::state::PaneContent::Blank => return self.render_blank_pane(pane),
            crate::state::PaneContent::RemoteDesktop(desktop) => {
                return self.render_remote_desktop_pane(pane, desktop);
            }
        };
        // Resolved once for this pane's tab: the picture (if any) and the
        // translucent-backdrop alpha both decide who paints the base fill.
        let appearance = self.active_terminal_appearance();
        let mut term_view = TerminalView::new(Arc::clone(&term.terminal))
            .focused(is_focused)
            .with_bell_flash(term.bell_flash)
            .with_font_size(self.terminal_font_px())
            .with_font_name(&self.vaults.cur().terminal_font_name)
            .with_font_weight(self.vaults.cur().terminal_font_weight.font_weight())
            .with_text_dilation(self.vaults.cur().terminal_text_thickness.px())
            .with_cursor_style(
                self.vaults.cur().prefs.terminal_cursor_shape.to_widget(),
                self.vaults.cur().prefs.terminal_cursor_blink,
            )
            .with_copy_on_select(self.vaults.cur().prefs.copy_on_select)
            .with_right_click_copy(self.vaults.cur().prefs.right_click_copy)
            .with_terminal_chords(self.terminal_chord_resolver())
            .with_mouse_bindings(self.terminal_mouse_resolver())
            .with_right_click_action(self.vaults.cur().prefs.terminal_right_click.to_widget())
            // The keypress half of the pair is queued on the input funnel
            // (`write_bytes_to_pane`), not here: see issue #111.
            .with_reset_scroll_on_output(self.vaults.cur().prefs.scrollback_reset_output)
            .with_bold_is_bright(self.vaults.cur().prefs.bold_is_bright)
            .with_keyword_highlight(self.vaults.cur().prefs.keyword_highlight)
            // Resolved for this pane's host, the same set its backend
            // watches with: a rule must never colour one pattern while
            // firing on another.
            .with_highlight_rules(self.highlight_rules_for(pane.saved_conn_id()))
            .with_performance(self.vaults.cur().prefs.performance_mode)
            .with_perf_overlay(self.device_prefs.perf_overlay)
            .with_privacy(self.privacy_active_for_label(&pane.label))
            .with_privacy_terms(&self.privacy_terms())
            .with_privacy_classes(self.privacy_classes())
            .with_smart_contrast(self.vaults.cur().prefs.smart_contrast)
            // The backdrop is painted once, by whoever sits behind this
            // canvas: the container in `view_terminal` (translucent
            // terminal) or the per-pane `Backdrop` canvas stacked below
            // (background picture; it must be a separate canvas because
            // images always render above every fill within one layer, so
            // a picture drawn in the grid's own frame would bury the
            // selection, the cursor and every cell background).
            .with_transparent_bg(appearance.alpha.is_some() || appearance.image.is_some())
            // C5: a host with `disable_mouse_reporting` keeps clicks local
            // even when the remote turns on mouse tracking.
            .with_mouse_reporting(!term.quirks.disable_mouse_reporting)
            .with_word_delimiters(&self.vaults.cur().prefs.word_delimiters)
            .with_resize_margins(resize_margins)
            .on_paste_request(Message::Terminal(TerminalMessage::TerminalPasteFromClipboard))
            // Captures THIS pane's id so the paste can't land in another
            // pane if focus moves between the keystroke and the update.
            .on_paste_selection({
                let pane_id = pane.id;
                move |text| {
                    Message::Terminal(TerminalMessage::TerminalPasteSelection(pane_id, text.into()))
                }
            })
            .on_terminal_input(|v| Message::Terminal(TerminalMessage::TerminalInput(v)))
            // Ctrl+click hands the target here rather than opening it in
            // the widget: only the app knows whether this pane is remote
            // (so the link is confirmed first) and which SSH connection a
            // loopback callback in it has to be tunnelled through. Carries
            // THIS pane's id for the same reason the paste hooks do.
            .on_link_activate({
                let pane_id = pane.id;
                move |url| {
                    Message::Terminal(TerminalMessage::TerminalLinkActivated(pane_id, url))
                }
            });
        // The perf HUD's `net` row: link quality from the SSH session's
        // RTT probe window. Only sampled while the HUD can render it, so
        // the per-frame snapshot lock costs nothing when it's off. The
        // env-var check mirrors the widget's own `ORYXIS_TERM_PERF`
        // force-on so the forced HUD isn't missing its net row.
        let hud_on = self.device_prefs.perf_overlay
            || std::env::var("ORYXIS_TERM_PERF").is_ok_and(|v| !v.is_empty() && v != "0");
        if hud_on && let Some(ssh) = term.session.as_ref().and_then(|t| t.ssh()) {
            let q = ssh.net_quality();
            let ms = |d: std::time::Duration| d.as_secs_f32() * 1000.0;
            term_view = term_view.with_net_hud(Some(oryxis_terminal::NetHud {
                rtt_ms: q.last_rtt.map(ms),
                avg_rtt_ms: q.avg_rtt.map(ms),
                peak_rtt_ms: q.peak_rtt.map(ms),
                jitter_ms: q.jitter.map(ms),
                lost: q.timeouts,
                silent_for_secs: q.silent_for.map(|d| d.as_secs_f32()),
            }));
        }
        // Context menu (right-click scheme = Menu): carry the clicked
        // pane's id so Save Output / Clear Scrollback target the right pane,
        // not just the focused one.
        if self.vaults.cur().prefs.terminal_right_click == crate::util::RightClickMode::Menu {
            let pane_id = pane.id;
            term_view = term_view.on_context_menu(move |x, y, sel| {
                Message::Terminal(TerminalMessage::ShowTerminalContextMenu(pane_id, x, y, sel))
            });
        }
        // Wire the teaching hints only while they should still show for
        // this pane, so the widget stops emitting once HintMode::Once has
        // retired them (and never emits under Never).
        if self.vaults.cur().prefs.hint_mode.should_show(term.mouse_hint_shown) {
            term_view = term_view.on_mouse_capture_hint(|| Message::Terminal(TerminalMessage::TerminalMouseCaptureHint));
        }
        if self.vaults.cur().prefs.hint_mode.should_show(term.link_hint_shown) {
            term_view = term_view.on_link_click_hint(|| Message::Terminal(TerminalMessage::TerminalLinkClickHint));
        }
        // The OS input method is asked for at the window root
        // (`terminal_ime_target`), after every field of the view had its
        // chance; the canvas only reports its rect for the caret anchor.
        let term_canvas = canvas(term_view)
            .width(Length::Fill)
            .height(Length::Fill);
        // Background picture: its own canvas UNDER the grid, per pane so a
        // split lays out one copy in each half. `Stack` gives the grid its
        // own render layer above it, which is what keeps the grid's fills
        // (selection, cursor, cell backgrounds, fade) over the picture and
        // lets the fade actually show (see `oryxis_terminal::Backdrop`).
        let term_canvas: Element<'a, Message> = if let Some(image) = appearance.image {
            iced::widget::Stack::<iced::Element<'_, _>>::new()
                .push(
                    canvas(oryxis_terminal::Backdrop::new(
                        Arc::clone(&term.terminal),
                        image,
                    ))
                    .width(Length::Fill)
                    .height(Length::Fill).boxed(),
                )
                .push(term_canvas.boxed())
                .boxed()
        } else {
            term_canvas.boxed()
        };
        // Report this pane's drawn rect so the OS-drop router can find
        // the pane under the cursor (a split tab can host different
        // hosts, so "the focused pane" is not always the drop target),
        // and so the window root's `ime_host` can anchor the candidate
        // window at the focused pane's caret.
        let host = crate::widgets::bounds_reporter(term_canvas, pane.bounds.clone());
        // Top-right overlays over the live canvas. The find-bar (C1) takes
        // the corner while open; otherwise a broadcast chip (C2) sits there
        // whenever the tab is armed, showing this pane's participate / muted
        // state and toggling it on click.
        let overlay: Option<Element<'a, Message>> = if term.search_open && is_focused {
            Some(self.terminal_find_bar(pane, term))
        } else if tab_broadcast {
            Some(self.broadcast_chip(pane, term))
        } else {
            None
        };
        // Bottom-leading link-reveal chip (C3): the OSC 8 target under the
        // pointer, exposed before Ctrl+click so a spoofed label (target !=
        // visible text) can't phish the click. Read non-blocking, a PTY
        // output burst holds this same lock, and a blocking read would hitch
        // the paint for every pane every frame; a skipped frame is invisible.
        let link_chip: Option<Element<'a, Message>> = term
            .terminal
            .try_lock()
            .ok()
            .and_then(|s| s.hovered_link.clone())
            .map(|link| self.link_reveal_chip(&pane.label, link));
        // Pane outline (#113). It has to be drawn ON TOP of the canvas,
        // not as the enclosing container's border: the canvas fills its
        // parent and paints its own background across the whole rect, so
        // a border on the container underneath is painted over and the
        // focused pane ends up with no marking at all, which is exactly
        // what the report says. Padding the container instead would
        // inset the canvas, and that recomputes the terminal's rows and
        // columns, so merely FOCUSING a pane would resize the PTY.
        //
        // Non-interactive (a plain container over a Space), so it cannot
        // eat the press that moves focus to this pane.
        // Off means the FOCUSED pane still draws (it is the only marker
        // left once the panes sit flush); only the siblings go bare, so
        // the ring is still built whenever the tab is split.
        let ring: Option<Element<'a, Message>> = multipane.then(|| {
            let participating = tab_broadcast && !term.broadcast_opt_out;
            // Broadcast is the louder signal and wins: keystrokes going
            // to several hosts at once matters more than which pane the
            // caret is in.
            let (color, width) = if participating {
                (OryxisColors::t().warning, 2.0)
            } else if is_focused {
                (OryxisColors::t().accent, 2.0)
            } else if self.vaults.cur().prefs.pane_border_inactive {
                (OryxisColors::t().border, 1.0)
            } else {
                // Setting off: the focused pane still gets its accent
                // (with the panes flush, nothing else says where the
                // focused one ends), the rest go bare.
                (Color::TRANSPARENT, 0.0)
            };
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    border: Border { color, width, radius: Radius::from(0.0) },
                    ..Default::default()
                })
                .boxed()
        });
        // The end-of-session card (issue #208). Not gated on `multipane`:
        // a local shell in a tab of its own raises `ended` too, and it is
        // the pane with the least other recourse, since no relabel or
        // auto-reconnect covers a local tab. `note_pane_ended` is the one
        // that decides which panes get here.
        // The card stands down while this pane wears a header (issue
        // #208): the header states the same verdict in the same strip
        // and puts the same two actions one click away, so drawing a
        // second, larger answer over the scrollback adds nothing and
        // takes the scrollback. Headers are opt-in and split-only, so
        // the card remains the default answer and the only one a lone
        // pane ever gets.
        let ended_card: Option<Element<'a, Message>> = (term.ended
            && !(multipane && self.vaults.cur().prefs.pane_headers))
            .then(|| self.pane_ended_card(pane, None));
        if overlay.is_none() && link_chip.is_none() && ring.is_none() && ended_card.is_none() {
            return host;
        }
        let mut stack = iced::widget::Stack::<iced::Element<'_, _>>::new().push(host);
        // Under the chips: a 2 px ring at the edges and a padded chip in
        // the corner do not overlap, and keeping the chips last means a
        // future wider ring can never cover the find bar.
        if let Some(ring) = ring {
            stack = stack.push(ring);
        }
        if let Some(top) = overlay {
            stack = stack.push(
                container(top)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(iced::alignment::Horizontal::Right)
                    .align_y(iced::alignment::Vertical::Top)
                    .padding(Padding::from([6.0, 10.0])).boxed(),
            );
        }
        if let Some(chip) = link_chip {
            stack = stack.push(
                container(chip)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(crate::widgets::dir_align_x())
                    .align_y(iced::alignment::Vertical::Bottom)
                    .padding(Padding::from([6.0, 10.0])).boxed(),
            );
        }
        // Last, so nothing layers over the only controls a dead pane has.
        if let Some(card) = ended_card {
            stack = stack.push(
                container(card)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .center_x(Length::Fill)
                    .center_y(Length::Fill).boxed(),
            );
        }
        stack.boxed()
    }

    /// Bottom-leading reveal chip (C3) for the OSC 8 hyperlink under the
    /// pointer. An OSC 8 link's visible label need not match its target, so
    /// the chip exposes the actual destination before the user Ctrl+clicks
    /// (browser status-bar convention). A blocked-scheme link shows a
    /// "link type not allowed" notice instead of the target, matching the
    /// widget's suppressed pointer / underline. Under Privacy Mode the target
    /// is redacted like session logs are, since a URI can embed `user@host`
    /// or an IP. Display-only (no button), so it stays click-through over the
    /// canvas.
    fn link_reveal_chip<'a>(
        &self,
        pane_label: &str,
        link: oryxis_terminal::HoveredLink,
    ) -> Element<'a, Message> {
        let colors = OryxisColors::t();
        let (label, fg) = if link.allowed {
            let shown = if self.privacy_active_for_label(pane_label) {
                crate::widgets::redact_for_display(&link.target, &self.privacy_terms(), self.privacy_classes())
            } else {
                link.target.clone()
            };
            (truncate_middle(&shown, 80), colors.text_primary)
        } else {
            // Attacker-controlled scheme, shown as-is but capped so a hostile
            // server can't blow up the chip; the target itself is withheld.
            let scheme: String =
                link.target.split(':').next().unwrap_or("").chars().take(16).collect();
            (t("link_target_blocked").replace("{scheme}", &scheme), colors.warning)
        };
        container(
            text(label)
                .size(12)
                .color(fg)
                .align_x(iced::alignment::Horizontal::Left),
        )
        .padding(Padding::from([4.0, 8.0]))
        .style(move |_| container::Style {
            background: Some(Background::Color(colors.bg_surface)),
            border: Border {
                radius: Radius::from(6.0),
                width: 1.0,
                color: colors.border,
            },
            ..Default::default()
        })
        .boxed()
    }

    /// Whether `pane` has something to restart INTO: a saved host that
    /// still exists, a quick-connect entry still in the map, or a local
    /// shell, all of which its `PaneOrigin` names. A cloud pane
    /// (`Ephemeral`) has no in-place path at all.
    ///
    /// One owner, because the ended card and the pane header both offer
    /// the same Restart and must agree about when it is there to offer.
    fn pane_restartable(&self, pane: &crate::state::Pane) -> bool {
        match &pane.origin {
            crate::state::PaneOrigin::Host(id) => self.vaults.cur().connections.iter().any(|c| c.id == *id),
            crate::state::PaneOrigin::QuickHost(id) => self.vaults.cur().quick_connects.contains_key(id),
            crate::state::PaneOrigin::Local(_) => true,
            crate::state::PaneOrigin::Ephemeral => false,
        }
    }

    /// The optional title bar a pane of a SPLIT tab wears (issue #208,
    /// item 2): what this pane is, how its transport is doing, and the
    /// two actions that belong to a pane rather than to its tab.
    ///
    /// A real `pane_grid::TitleBar` rather than another layer in
    /// `render_pane_canvas`'s stack, because the bar is also the DRAG
    /// HANDLE: `Content::can_be_dragged_at` consults the title bar's
    /// pick area and answers false for a pane that has none, so a
    /// header drawn inside the body would look identical and leave
    /// in-grid moves impossible.
    ///
    /// That pick area is the bar MINUS its title and MINUS its
    /// controls, so both sides are `Shrink` on purpose: a label set to
    /// fill would swallow the whole strip and leave nothing to grab.
    fn pane_header<'a>(
        &self,
        tab: &'a crate::state::TerminalTab,
        pane: &'a crate::state::Pane,
        is_focused: bool,
    ) -> iced::widget::pane_grid::TitleBar<'a, Message> {
        let colors = OryxisColors::t();
        let pane_id = pane.id;
        let state = crate::tab_conn_state::derive_pane_conn_state(pane);

        // Privacy Mode redacts the pane name the way the chip and the
        // link chip already do. The LOOKUP is `pane.label`, never the
        // shell-set title: the per-host masking rules are written
        // against host names, and an OSC title is set by the remote end,
        // which is the last thing that should decide whether the local
        // masking applies.
        let shown = pane.display_label(self.tab_auto_title(tab));
        let mut label =
            self.privacy_display_label(&pane.label, shown, &self.privacy_terms());
        // Not a colour-only signal. The dot says the same thing, but a
        // dot is a hint and this is the pane's own account of itself,
        // and it is the wording the tab already uses when it is the one
        // that died.
        if state == crate::tab_conn_state::TabConnState::Lost {
            // The pane's own verdict when it recorded one (a local shell
            // says how it exited); the tab's word otherwise.
            let words = pane
                .term()
                .and_then(|t| t.end_verdict.as_ref())
                .map(crate::state::PaneEndVerdict::text)
                .unwrap_or_else(|| t("status_bar_disconnected").to_string());
            label = format!("{label} ({words})");
        }
        let label = truncate_middle(&label, 42);

        let mut title: Vec<Element<'a, Message>> = Vec::with_capacity(3);
        if let Some(dot) = state.dot_color() {
            title.push(
                container(Space::new().width(6).height(6))
                    .style(move |_| container::Style {
                        background: Some(Background::Color(dot)),
                        border: Border { radius: Radius::from(3.0), ..Default::default() },
                        ..Default::default()
                    })
                    .boxed(),
            );
            title.push(Space::new().width(6).boxed());
        }
        title.push(
            text(label)
                .size(11)
                .color(if is_focused { colors.text_primary } else { colors.text_secondary })
                .boxed(),
        );

        // Not recorded on a keynav ring, on purpose: the grid is the
        // terminal's own surface, where the keyboard belongs to the PTY
        // and no ring is engaged, and every control here already has a
        // chord (Reconnect, the pane break-out, Close pane), which is how
        // the keyboard reaches these three without leaving the shell.
        let mut controls: Vec<Element<'a, Message>> = Vec::with_capacity(3);
        if self.pane_restartable(pane) {
            controls.push(pane_header_button(
                iced_fonts::lucide::refresh_cw(),
                t("pane_ended_restart"),
                Message::Terminal(TerminalMessage::RestartPane(pane_id)),
            ));
        }
        // Break this pane out into a tab of its own (issue #208 item 4).
        // Before close, in the same order the pane's own menu puts them:
        // the two answers to "this pane should not be here", the one
        // that keeps the session ahead of the one that ends it.
        controls.push(pane_header_button(
            iced_fonts::lucide::external_link(),
            t("pane_to_new_tab"),
            Message::Terminal(TerminalMessage::MovePaneToNewTab(pane_id)),
        ));
        controls.push(pane_header_button(
            iced_fonts::lucide::x(),
            t("close_pane"),
            Message::Terminal(TerminalMessage::ClosePane(Some(pane_id))),
        ));

        // The focus accent lives in the bar's own skin. The ring in
        // `render_pane_canvas` outlines the BODY, and a title bar is a
        // sibling of the body rather than a child, so nothing drawn
        // there can reach around this strip.
        let bg = if is_focused {
            Color { a: 0.18, ..colors.accent }
        } else {
            colors.bg_surface
        };
        // Right-click the NAME for the pane's own menu. Deliberately the
        // title and not the whole strip: the drag pick area is the bar
        // minus its title and minus its controls, so a target that
        // filled the bar would leave nothing to grab. A right press
        // never starts a drag either way, so the two gestures share the
        // strip without competing.
        //
        // This is the route that does not care what `terminal_right_click`
        // is set to. The canvas offers the same menu only under the Menu
        // scheme; the header is not the canvas.
        let title: Element<'a, Message> = MouseArea::new(
            container(dir_row(title).align_y(iced::Alignment::Center))
                .height(Length::Fixed(PANE_HEADER_HEIGHT))
                .padding(Padding::from([0.0, 8.0]))
                .center_y(Length::Fixed(PANE_HEADER_HEIGHT)),
        )
        .on_right_press(Message::Terminal(TerminalMessage::ShowPaneHeaderMenu(pane_id)))
        .boxed();
        iced::widget::pane_grid::TitleBar::new(title)
        .controls(iced::widget::pane_grid::Controls::new(
            container(dir_row(controls).align_y(iced::Alignment::Center))
                .height(Length::Fixed(PANE_HEADER_HEIGHT))
                .padding(Padding::from([0.0, 4.0]))
                .center_y(Length::Fixed(PANE_HEADER_HEIGHT)),
        ))
        // Shown without waiting for a hover. A control that materializes
        // under an arriving cursor is the misclick issue #186 is about,
        // and a close sitting one flick from a drag handle is exactly
        // that shape; here there is no reserved slot to fall back on,
        // so the answer is to never move.
        .always_show_controls()
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            ..Default::default()
        })
    }

    /// The card a pane wears once its session has ended (issue #208):
    /// what happened, and the two answers a tab-wide reconnect cannot
    /// give one pane. `note_pane_ended` decides which panes get here.
    ///
    /// Restart is offered only where there is something to restart: a
    /// saved host, a quick-connect entry or a local shell, all of which
    /// the pane's `PaneOrigin` names. A cloud pane (`Ephemeral`) gets
    /// Close alone rather than a button that would toast an apology.
    ///
    /// It sits over the pane's own canvas, so the scrollback the user
    /// disconnected on stays readable behind it, and it is deliberately
    /// not full-bleed for the same reason.
    /// `detail` says why, when the pane knows (a remote desktop's end).
    fn pane_ended_card<'a>(&self, pane: &'a crate::state::Pane, detail: Option<String>) -> Element<'a, Message> {
        let colors = OryxisColors::t();
        let pane_id = pane.id;
        let restartable = self.pane_restartable(pane);
        // Same keyboard story as the header's controls: the chords cover
        // both actions, so the card's buttons are not on a ring.
        // Collected first and handed to `dir_row` in one call: it
        // reverses its children AT CONSTRUCTION, so a row built empty
        // and pushed into afterwards keeps physical order and never
        // mirrors under RTL.
        let mut actions: Vec<Element<'a, Message>> = Vec::with_capacity(2);
        if restartable {
            actions.push(crate::widgets::styled_button(
                t("pane_ended_restart"),
                Message::Terminal(TerminalMessage::RestartPane(pane_id)),
                colors.accent,
            ));
        }
        actions.push(crate::widgets::styled_button(
            t("pane_ended_close"),
            Message::Terminal(TerminalMessage::ClosePane(Some(pane_id))),
            colors.bg_hover,
        ));
        let buttons = crate::widgets::dir_row(actions).spacing(8);
        let card = container(
            iced::widget::column![
                text(t("pane_ended")).size(13).color(colors.text_primary),
                // Always a slot, so the column keeps its shape.
                match detail {
                    Some(detail) => iced::widget::column![
                        Space::new().height(6),
                        container(text(detail).size(12).color(colors.text_muted).align_x(iced::Alignment::Center))
                            .width(Length::Fixed(440.0))
                            .center_x(Length::Fixed(440.0)),
                    ]
                    .boxed(),
                    None => Space::new().boxed(),
                },
                Space::new().height(10),
                buttons,
            ]
            .align_x(iced::Alignment::Center)
            .padding(Padding::from([14.0, 18.0])),
        )
        .style(move |_| container::Style {
            background: Some(Background::Color(colors.bg_surface)),
            border: Border {
                radius: Radius::from(10.0),
                width: 1.0,
                color: colors.border,
            },
            ..Default::default()
        });
        // Swallow presses that miss the buttons, so a click aimed at the
        // card never falls through to the canvas and starts a selection
        // in the dead pane's scrollback.
        MouseArea::new(card).on_press(Message::NoOp).boxed()
    }

    /// Broadcast opt-out chip (C2): a small button in the pane's top-right
    /// corner while its tab is armed. Shows `radio` (participating, warning
    /// tint) or `volume_x` (muted, dimmed) and toggles this pane's
    /// participation on click.
    fn broadcast_chip<'a>(
        &self,
        pane: &'a crate::state::Pane,
        term: &'a crate::state::TerminalPane,
    ) -> Element<'a, Message> {
        let muted = term.broadcast_opt_out;
        let (glyph, color, tip) = if muted {
            (iced_fonts::lucide::volume_x(), OryxisColors::t().text_muted, t("broadcast_pane_unmute"))
        } else {
            (iced_fonts::lucide::radio(), OryxisColors::t().warning, t("broadcast_pane_mute"))
        };
        let pane_id = pane.id;
        let btn = button(
            container(glyph.size(13).color(color))
                .center_x(Length::Fixed(26.0))
                .center_y(Length::Fixed(22.0)),
        )
        .padding(0)
        .on_press(Message::Terminal(TerminalMessage::TogglePaneBroadcastOptOut(pane_id)))
        .style(move |_, status| {
            let bg = match status {
                BtnStatus::Hovered | BtnStatus::Pressed => OryxisColors::t().bg_hover,
                _ => OryxisColors::t().bg_surface,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                border: Border {
                    radius: Radius::from(6.0),
                    width: 1.0,
                    color: OryxisColors::t().border,
                },
                ..Default::default()
            }
        });
        icon_tooltip(btn.boxed(), tip)
    }

    /// The scrollback find-bar row (C1): needle input + `N / M` counter +
    /// prev / next / close. The match set lives on the widget's
    /// `TerminalState.search`; the counter is read without blocking here.
    fn terminal_find_bar<'a>(
        &'a self,
        pane: &'a crate::state::Pane,
        term: &'a crate::state::TerminalPane,
    ) -> Element<'a, Message> {
        let colors = OryxisColors::t();
        // Read non-blocking like the link chip: a PTY output burst holds
        // this same lock, and a blocking read would hitch the paint. On
        // contention skip the counter this frame (a skipped frame is
        // invisible) rather than showing a misleading "no matches".
        let count = term.terminal.try_lock().ok().map(|s| s.search_count());
        let count_label = match count {
            Some(Some((cur, total))) if total > 0 => t("terminal_search_count")
                .replace("{current}", &cur.to_string())
                .replace("{total}", &total.to_string()),
            Some(_) if !term.search_query.is_empty() => t("terminal_search_no_matches").to_string(),
            _ => String::new(),
        };
        // Fit the bar to the pane it floats in. It used to be all fixed
        // widths, so a narrow pane clipped it from the trailing edge and
        // took the step arrows and the CLOSE button with it, leaving the
        // search stuck open with no way out but the hotkey (field report).
        //
        // The pane's real width comes from the same `bounds` cell the
        // OS-drop router reads, so this needs no layout guessing. Order of
        // sacrifice, least useful first: the match counter, then the step
        // arrows, then the input shrinks to a stub. Close is never dropped
        // -- it is the way out.
        const BTN: f32 = 32.0;
        const COUNTER_W: f32 = 70.0;
        const CHROME: f32 = 44.0; // overlay padding + container padding + gaps
        let pane_w = pane.bounds.get().width;
        // A pane that has never drawn reports 0; assume there is room
        // rather than rendering a stub on the first frame.
        let budget = if pane_w > 0.0 { pane_w - CHROME } else { f32::MAX };
        let show_steps = budget >= 80.0 + COUNTER_W + BTN * 3.0;
        let show_counter = budget >= 120.0 + COUNTER_W + BTN * 3.0;
        let buttons_w = if show_steps { BTN * 3.0 } else { BTN };
        let input_w = (budget - buttons_w - if show_counter { COUNTER_W } else { 0.0 })
            .clamp(60.0, 200.0);
        let input = text_input(t("terminal_search_placeholder"), &term.search_query)
            .id(iced::widget::Id::new("terminal-buffer-search"))
            .on_input(|v| Message::Terminal(TerminalMessage::TerminalSearchInput(v)))
            .width(Length::Fixed(input_w))
            .padding(6);
        let mut items: Vec<Element<'_, Message>> = vec![input.boxed()];
        if show_counter {
            items.push(
                container(
                    text(count_label)
                        .size(12)
                        .color(colors.text_muted)
                        .width(Length::Fixed(COUNTER_W)),
                )
                .center_y(Length::Fixed(28.0))
                .boxed(),
            );
        }
        if show_steps {
            items.push(icon_tooltip(
                chat_header_btn(iced_fonts::lucide::chevron_up(), Message::Terminal(TerminalMessage::TerminalSearchStep(false))),
                t("terminal_search_prev"),
            ));
            items.push(icon_tooltip(
                chat_header_btn(
                    iced_fonts::lucide::chevron_down(),
                    Message::Terminal(TerminalMessage::TerminalSearchStep(true)),
                ),
                t("terminal_search_next"),
            ));
        }
        items.push(icon_tooltip(
            chat_header_btn(iced_fonts::lucide::x(), Message::Terminal(TerminalMessage::TerminalSearchClose)),
            t("terminal_search_close"),
        ));
        let controls = dir_row(items)
            .spacing(4)
            .align_y(iced::Alignment::Center);
        container(controls)
            .padding(6)
            .style(move |_| container::Style {
                background: Some(Background::Color(colors.bg_surface)),
                border: Border {
                    radius: Radius::from(8.0),
                    width: 1.0,
                    color: colors.border,
                },
                ..Default::default()
            })
            .boxed()
    }

    pub(crate) fn view_terminal_sidebar<'a>(
        &'a self,
        tab: &'a TerminalTab,
        side: crate::state::SidebarSide,
    ) -> Element<'a, Message> {
        use crate::state::TerminalSidebarTab as STab;
        // The per-frame recording reset happens once in `view_terminal`,
        // BEFORE either region renders: each tab body records its
        // keyboard rows while rendering, so a stale list from the
        // previous frame (or the other region's reset) must never wipe
        // rows recorded this frame.
        //
        // The strip shows the tabs docked to THIS region that pass
        // their gates (Chat needs AI enabled; Files / Monitor / Tmux
        // need a live SSH session plus their feature toggles; an
        // unavailable tab is hidden rather than disabled, mirroring
        // the pre-#102 strip). `sidebar_region_shown` gates the call
        // on a non-empty region, and `sidebar_region_tab` re-resolves
        // the remembered active tab against the same offers.
        let region_tabs = self.sidebar_region_tabs(side);
        let Some(active) = self.sidebar_region_tab(side) else {
            return Space::new().boxed();
        };

        // ── Tab strip ──
        // Icon tabs on the leading edge; contextual Reset (Chat only) and
        // the Close X on the trailing edge, same affordance as the chrome.
        let mut strip: Vec<Element<'_, Message>> = Vec::new();
        for region_tab in region_tabs {
            strip.push(sidebar_tab_btn(
                sidebar_tab_icon(region_tab),
                active == region_tab,
                Message::Ai(AiMessage::SelectTerminalSidebarTab(region_tab)),
                t(region_tab.label_key()),
            ));
        }
        strip.push(Space::new().width(Length::Fill).boxed());
        // The trailing header actions (Reset on Chat, Close always) join
        // the Tab walk, recorded FIRST (the strip renders above every tab
        // body) under the active tab's tag. The tab icons stay off
        // the walk: the FocusSidebarList hotkey already cycles them.
        if active == STab::Chat {
            strip.push(self.sidebar_nav_slot(
                crate::keynav::SidebarRow::button(Message::Ai(AiMessage::ChatResetConversation))
                    .chrome(),
                active,
                6.0,
                icon_tooltip(
                    chat_header_btn(
                        iced_fonts::lucide::rotate_ccw(),
                        Message::Ai(AiMessage::ChatResetConversation),
                    ),
                    t("chat_reset_tip"),
                ),
            ));
            strip.push(Space::new().width(4).boxed());
        }
        strip.push(self.sidebar_nav_slot(
            crate::keynav::SidebarRow::button(Message::Ai(AiMessage::ToggleSidebarRegion(side)))
                .chrome(),
            active,
            6.0,
            icon_tooltip(
                chat_header_btn(
                    iced_fonts::lucide::x(),
                    Message::Ai(AiMessage::ToggleSidebarRegion(side)),
                ),
                t("close"),
            ),
        ));

        let header = container(
            dir_row(strip)
                .width(Length::Fill)
                .align_y(iced::Alignment::Center),
        )
        .padding(Padding { top: 8.0, right: 8.0, bottom: 8.0, left: 8.0 })
        .width(Length::Fill);

        let header_separator = container(Space::new().height(1))
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(OryxisColors::t().border)),
                ..Default::default()
            });

        // 4 px draggable handle on the left edge, clicking starts a
        // resize, the global mouse-move handler in app.rs follows the
        // cursor, and the global mouse-up stops the drag.
        let resize_handle: Element<'_, Message> = MouseArea::new(
            container(Space::new().width(Length::Fixed(4.0)).height(Length::Fill))
                .width(Length::Fixed(4.0))
                .height(Length::Fill)
                .style(|_| container::Style {
                    background: Some(Background::Color(OryxisColors::t().border)),
                    ..Default::default()
                }),
        )
        .on_press(Message::Ai(AiMessage::ChatSidebarResizeStart(side)))
        .interaction(iced::mouse::Interaction::ResizingHorizontally)
        .boxed();

        // ── Assemble sidebar ──
        // Tab bodies are built lazily inside the match: building an
        // inactive tab's body would record its keyboard rows into the
        // per-frame sidebar recording (see `sidebar_nav_reset` above).
        let content: Element<'_, Message> = match active {
            STab::Chat => self.chat_tab_body(tab),
            STab::Snippets => self.snippets_tab_content(),
            STab::History => self.history_tab_content(),
            STab::Files => self.files_tab_content(tab),
            STab::Monitor => self.monitor_tab_content(),
            STab::Tmux => self.tmux_tab_content(tab),
            STab::HostConfig => self.host_config_tab_content(tab),
            STab::HostsTree => self.hosts_tree_tab_content(),
        };
        let mut panel_column = column![header, header_separator, content]
            .width(Length::Fill)
            .height(Length::Fill);
        // The pane's own transfer (ZMODEM, a drop upload) at the foot of
        // the region chosen to hold it, whichever tab it shows. Pushed
        // LAST, after every widget whose state matters, and recorded last
        // on the sidebar ring, which is where it is drawn.
        if self.pane_transfer_place() == PaneTransferPlace::Sidebar(side)
            && let Some((cancel, strip)) = self.pane_transfer_strip(true)
        {
            panel_column = panel_column.push(self.sidebar_nav_slot(
                crate::keynav::SidebarRow::button(cancel),
                active,
                0.0,
                strip,
            ));
        }

        // The toast now floats over the whole terminal view (see
        // `view_terminal` / `toast_overlay`), not just this sidebar, so it
        // shows even when the chat panel is closed.
        let panel = container(panel_column)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(OryxisColors::t().bg_primary)),
            ..Default::default()
        });

        // The 4 px drag handle sits on the INNER edge (the one facing
        // the terminal): the left region's right, the right region's
        // left (issues #85 / #102). A physical placement, like the
        // region itself: plain row!, never dir_row.
        let handle_and_panel: iced::widget::Row<iced::Element<'_, Message>> = match side {
            crate::state::SidebarSide::Left => row![panel, resize_handle],
            crate::state::SidebarSide::Right => row![resize_handle, panel],
        };
        container(handle_and_panel.width(Length::Fill).height(Length::Fill))
            .width(Length::Fixed(self.vaults.cur().chat_ui.sidebar_width[side.idx()]))
            .height(Length::Fill)
            .boxed()
    }

    /// Chat tab body: the message list, the floating Stop pill, the
    /// Plan / Ask / Auto mode picker and the message editor. Split out
    /// of `view_terminal_sidebar` so it only renders (and records its
    /// keyboard rows) when the Chat tab is the active one.
    fn chat_tab_body<'a>(&'a self, tab: &'a TerminalTab) -> Element<'a, Message> {
        // ── Messages list ──
        let mut messages_col = iced::widget::Column::<iced::Element<'_, _>>::new().spacing(8).padding(Padding { top: 8.0, right: 12.0, bottom: 8.0, left: 12.0 });

        if tab.chat_history.is_empty() {
            messages_col = messages_col.push(
                container(
                    column![
                        iced_fonts::lucide::sparkles().size(24).color(OryxisColors::t().text_muted),
                        Space::new().height(8),
                        text(t("ask_ai_session")).size(12).color(OryxisColors::t().text_muted),
                    ]
                    .align_x(iced::Alignment::Center),
                )
                .center_x(Length::Fill)
                .padding(Padding { top: 40.0, right: 0.0, bottom: 0.0, left: 0.0 }).boxed(),
            );
        } else {
            // Markdown settings are identical for every assistant
            // bubble, so build them once per sidebar render instead of
            // re-deriving the style from the theme per message.
            let md_settings = self.chat_markdown_settings();
            for msg in &tab.chat_history {
                // Skip empty assistant placeholders, they exist as
                // staging slots for streaming chunks; an empty one is
                // either pre-first-token (covered by the "Thinking..."
                // bubble below) or a stream that ended before any text
                // arrived (e.g. straight to a tool call). Either way,
                // an empty padded box would just look like a glitch.
                if msg.role == crate::state::ChatRole::Assistant
                    && msg.content.is_empty()
                {
                    continue;
                }
                let bubble = self.view_chat_message(msg, md_settings);
                messages_col = messages_col.push(bubble);
            }
        }

        // Hide the "Thinking..." indicator once the model has started
        // streaming visible text, the streaming bubble itself is the
        // signal of activity, and showing both reads as a stutter.
        let actively_streaming = tab
            .chat_history
            .last()
            .map(|m| m.role == crate::state::ChatRole::Assistant && !m.content.is_empty())
            .unwrap_or(false);
        if tab.chat_loading && !actively_streaming {
            messages_col = messages_col.push(
                container(
                    text(t("thinking")).size(12).color(OryxisColors::t().text_muted),
                )
                .padding(Padding { top: 4.0, right: 8.0, bottom: 4.0, left: 8.0 })
                .style(|_| container::Style {
                    background: Some(Background::Color(OryxisColors::t().bg_surface)),
                    border: Border { radius: Radius::from(8.0), ..Default::default() },
                    ..Default::default()
                }).boxed(),
            );
        }

        let messages_scroll = scrollable::<_, _, iced::Theme>(messages_col)
            .id(iced::widget::Id::new("chat-scroll"))
            .on_scroll(|scroll| Message::Ai(AiMessage::ChatScrolled(scroll.viewport.relative_offset().y)))
            .width(Length::Fill)
            .height(Length::Fill);

        // ── Input area ──
        let input_separator = container(Space::new().height(1))
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(OryxisColors::t().border)),
                ..Default::default()
            });

        // Multi-line input, grows with content up to ~6 lines (~150 px),
        // then scrolls internally. Enter sends the message; Shift+Enter
        // inserts a newline. No send button, every chat-style UI uses
        // Enter today, so the arrow was just visual noise.
        let chat_editor = iced::widget::text_editor(&self.vaults.cur().chat_ui.input)
            // Programmatic focus target for the FocusSidebarList hotkey's
            // Chat stop (the fork's text_editor is operation::Focusable).
            .id(iced::widget::Id::new("chat-input"))
            .placeholder(t("ask_ai"))
            .on_action(|v| Message::Ai(AiMessage::ChatInputAction(v)))
            .padding(10)
            .height(Length::Shrink)
            .key_binding(|key_press| {
                use iced::keyboard::{key::Named, Key};
                use iced::widget::text_editor::{Binding, KeyPress};
                let KeyPress { key, modifiers, .. } = &key_press;
                if matches!(key, Key::Named(Named::Enter)) && !modifiers.shift() {
                    return Some(Binding::Custom(Message::Ai(AiMessage::SendChat)));
                }
                Binding::from_key_press(key_press)
            })
            .style(|_theme, status| {
                let c = OryxisColors::t();
                let (border_color, border_width) = match status {
                    iced::widget::text_editor::Status::Focused { .. } => (c.accent, 1.5),
                    _ => (c.border, 1.0),
                };
                iced::widget::text_editor::Style {
                    background: Background::Color(c.bg_surface),
                    border: Border {
                        radius: Radius::from(crate::widgets::INPUT_RADIUS),
                        width: border_width,
                        color: border_color,
                    },
                    placeholder: c.text_muted,
                    value: c.text_primary,
                    selection: c.accent,
                }
            });

        // Plan / Ask / Auto picker, sitting just above the input so the
        // active mode is visible while typing. Reflects (and sets) THIS
        // tab's mode. Recorded as a picker row (Left/Right cycle the
        // modes) BEFORE the editor, matching the display order.
        let mode_row = {
            use crate::state::ChatMode;
            let (prev, next) = crate::keynav::slots::cycle_pair(
                &[ChatMode::Plan, ChatMode::Ask, ChatMode::Auto],
                &tab.chat_mode,
                |v| Message::Ai(AiMessage::ChatModeChanged(v)),
            );
            container(
                dir_row(vec![self.sidebar_nav_slot(
                    crate::keynav::SidebarRow::picker(prev, next),
                    crate::state::TerminalSidebarTab::Chat,
                    6.0,
                    crate::views::sidebar_chat::chat_mode_picker(tab.chat_mode),
                )])
                .width(Length::Fill)
                .align_y(iced::Alignment::Center),
            )
            .padding(Padding { top: 6.0, right: 12.0, bottom: 0.0, left: 12.0 })
            .width(Length::Fill)
            .align_x(crate::widgets::dir_align_x())
        };

        // The editor is an input row in the sidebar Tab walk (real
        // focus via its "chat-input" id; its own key_binding keeps
        // Enter = send).
        let input_row = container(
            self.sidebar_nav_slot(
                crate::keynav::SidebarRow::input(iced::widget::Id::new("chat-input")),
                crate::state::TerminalSidebarTab::Chat,
                crate::widgets::INPUT_RADIUS,
                container(chat_editor).height(Length::Shrink.max(150.0)).boxed(),
            ),
        )
        .padding(Padding { top: 8.0, right: 12.0, bottom: 12.0, left: 12.0 })
        .width(Length::Fill);

        // Persistent reminder that the assistant runs commands on the
        // live server (some auto-execute), sitting just above the input.
        let chat_disclaimer = container(
            text(t("ai_chat_disclaimer"))
                .size(10)
                .color(OryxisColors::t().text_muted),
        )
        .padding(Padding { top: 6.0, right: 12.0, bottom: 0.0, left: 12.0 })
        .width(Length::Fill)
        .align_x(crate::widgets::dir_align_x());

        // While a chat task is in flight (streaming a reply or auto-running
        // a tool chain) offer an explicit Stop, floating over the bottom of
        // the message list (not inline) so it stays reachable without pushing
        // the conversation around. It aborts the live task so a runaway tool
        // loop can be halted by hand, without closing the panel. Per-tab:
        // shown only when THIS tab has work in flight.
        let stop_overlay: Option<Element<'_, Message>> = tab.chat_task.is_some().then(|| {
            let pill = button(
                dir_row(vec![
                    iced_fonts::lucide::circle_stop()
                        .size(12)
                        .color(OryxisColors::t().text_primary)
                        .boxed(),
                    text(t("chat_stop"))
                        .size(11)
                        .color(OryxisColors::t().text_primary)
                        .boxed(),
                ])
                .spacing(6)
                .align_y(iced::Alignment::Center),
            )
            .padding(Padding { top: 5.0, right: 14.0, bottom: 5.0, left: 14.0 })
            .on_press(Message::Ai(AiMessage::ChatStop))
            .style(|_, status| {
                let c = OryxisColors::t();
                let bg = match status {
                    BtnStatus::Hovered => c.button_bg_hover,
                    _ => c.button_bg,
                };
                button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: c.text_primary,
                    border: Border {
                        radius: Radius::from(16.0),
                        width: 1.0,
                        color: c.border,
                    },
                    // A soft shadow lifts the pill off the messages behind it.
                    shadow: iced::Shadow {
                        color: Color { a: 0.25, ..Color::BLACK },
                        offset: iced::Vector::new(0.0, 2.0),
                        blur_radius: 8.0,
                    },
                    ..Default::default()
                }
            });
            // Pin to bottom-center of the message area, floating above the
            // separator/input.
            container(pill)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(iced::alignment::Horizontal::Center)
                .align_y(iced::alignment::Vertical::Bottom)
                .padding(Padding { top: 0.0, right: 0.0, bottom: 10.0, left: 0.0 })
                .boxed()
        });

        // Base is the scrollable message list; the Stop pill (when present)
        // floats over its bottom edge. Always a Stack with the list at
        // layer 0: wrapping it only while a reply streams re-parented the
        // list when a message was sent and again when the reply ended,
        // resetting its scroll each time.
        let mut messages_area = iced::widget::Stack::<iced::Element<'_, _>>::new().push(messages_scroll.boxed());
        if let Some(overlay) = stop_overlay {
            messages_area = messages_area.push(overlay);
        }

        column![messages_area, input_separator, mode_row, chat_disclaimer, input_row]
            .width(Length::Fill)
            .height(Length::Fill)
            .boxed()
    }
}

/// One icon tab in the sidebar's tab strip. Active tab gets an accent
/// glyph on a faint accent wash; inactive is muted and transparent.
fn sidebar_tab_btn<'a>(
    icon: iced::widget::Text<'a>,
    active: bool,
    msg: Message,
    tip: &'a str,
) -> Element<'a, Message> {
    let color = if active { OryxisColors::t().accent } else { OryxisColors::t().text_muted };
    let btn = button(
        container(icon.size(15).color(color))
            .center_x(Length::Fixed(34.0))
            .center_y(Length::Fixed(28.0)),
    )
    .padding(0)
    .on_press(msg)
    .style(move |_, status| {
        // Selected tab keeps its accent tint; an unselected tab fills with
        // bg_hover on hover/press for clear pointer feedback.
        let bg = if active {
            Color { a: 0.15, ..OryxisColors::t().accent }
        } else {
            match status {
                BtnStatus::Hovered | BtnStatus::Pressed => OryxisColors::t().bg_hover,
                _ => Color::TRANSPARENT,
            }
        };
        button::Style {
            background: Some(Background::Color(bg)),
            border: Border { radius: Radius::from(6.0), ..Default::default() },
            ..Default::default()
        }
    });
    icon_tooltip(btn.boxed(), tip)
}

/// Lucide glyph for a sidebar tab's strip button. One table, so a
/// tab's icon can't drift between the two region strips.
fn sidebar_tab_icon<'a>(tab: crate::state::TerminalSidebarTab) -> iced::widget::Text<'a> {
    use crate::state::TerminalSidebarTab as STab;
    match tab {
        STab::Chat => iced_fonts::lucide::sparkles(),
        STab::Snippets => iced_fonts::lucide::code(),
        STab::History => iced_fonts::lucide::history(),
        STab::Files => iced_fonts::lucide::folder(),
        STab::Monitor => iced_fonts::lucide::activity(),
        STab::Tmux => iced_fonts::lucide::layout_grid(),
        STab::HostConfig => iced_fonts::lucide::cog(),
        STab::HostsTree => iced_fonts::lucide::folder_tree(),
    }
}

/// Height of the optional per-pane title bar (issue #208). Fixed rather
/// than derived so the hit-test that has to add it back can:
/// `bounds_reporter` measures a pane's BODY, and with a header the body
/// no longer starts where the pane does.
pub(crate) const PANE_HEADER_HEIGHT: f32 = 24.0;

/// One control in a pane header: icon only, tooltip, hover and press
/// feedback, sized to the strip.
fn pane_header_button<'a>(
    glyph: iced::widget::Text<'a>,
    tip: &'a str,
    msg: Message,
) -> Element<'a, Message> {
    let btn = button(
        container(glyph.size(11).color(OryxisColors::t().text_secondary))
            .center_x(Length::Fixed(20.0))
            .center_y(Length::Fixed(20.0)),
    )
    .padding(0)
    .on_press(msg)
    .style(|_, status| button::Style {
        background: Some(Background::Color(match status {
            BtnStatus::Hovered | BtnStatus::Pressed => OryxisColors::t().bg_hover,
            _ => Color::TRANSPARENT,
        })),
        border: Border { radius: Radius::from(4.0), ..Default::default() },
        ..Default::default()
    });
    icon_tooltip(btn.boxed(), tip)
}

/// `icon_tooltip` for a tip built at render time (a formatted figure, a
/// path) rather than a borrowed `t(...)` literal. Same look; the owned
/// String is what lets the element outlive the caller's frame-local.
pub(crate) fn icon_tooltip_owned<'a>(
    inner: Element<'a, Message>,
    tip: String,
) -> Element<'a, Message> {
    iced::widget::tooltip(
        inner,
        container(text(tip).size(11).color(OryxisColors::t().text_primary))
            .padding(Padding { top: 4.0, right: 8.0, bottom: 4.0, left: 8.0 })
            .style(|_| container::Style {
                background: Some(Background::Color(OryxisColors::t().bg_surface)),
                border: Border {
                    radius: Radius::from(6.0),
                    color: OryxisColors::t().border,
                    width: 1.0,
                },
                ..Default::default()
            }),
    )
    .position(iced::widget::tooltip::Position::Bottom)
    .boxed()
}

/// Wrap an icon control in a small bottom-anchored tooltip, the shared
/// affordance for the sidebar tab strip and close affordances.
pub(crate) fn icon_tooltip<'a>(inner: Element<'a, Message>, tip: &'a str) -> Element<'a, Message> {
    iced::widget::tooltip(
        inner,
        container(text(tip).size(11).color(OryxisColors::t().text_primary))
            .padding(Padding { top: 4.0, right: 8.0, bottom: 4.0, left: 8.0 })
            .style(|_| container::Style {
                background: Some(Background::Color(OryxisColors::t().bg_surface)),
                border: Border {
                    radius: Radius::from(6.0),
                    color: OryxisColors::t().border,
                    width: 1.0,
                },
                ..Default::default()
            }),
    )
    .position(iced::widget::tooltip::Position::Bottom)
    .boxed()
}


/// Compact human-readable byte count for the transfer overlay
/// (1 decimal past KB; integers stay integers).
fn fmt_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} {}", UNITS[0])
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

pub(crate) fn chat_header_btn<'a>(
    icon: iced::widget::Text<'a>,
    msg: Message,
) -> Element<'a, Message> {
    button(
        container(icon.size(13).color(OryxisColors::t().text_muted))
            .center_x(Length::Fixed(28.0))
            .center_y(Length::Fixed(24.0)),
    )
    .padding(0)
    .on_press(msg)
    .style(|_, status| {
        // Fill with bg_hover on hover/press so close/reset/action icons
        // give the same pointer feedback as the rest of the chrome.
        let bg = match status {
            BtnStatus::Hovered | BtnStatus::Pressed => OryxisColors::t().bg_hover,
            _ => Color::TRANSPARENT,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            border: Border { radius: Radius::from(4.0), ..Default::default() },
            ..Default::default()
        }
    })
    .boxed()
}

/// A pane's own transfer, ready to draw (`Oryxis::pane_transfer`).
pub(crate) struct PaneTransfer {
    pub(crate) title: String,
    pub(crate) count: String,
    /// `None` while the size is unknown: no bar is drawn.
    pub(crate) pct: Option<f32>,
    pub(crate) cancel: Message,
}

/// Where `Oryxis::pane_transfer_place` puts a pane's transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaneTransferPlace {
    Sidebar(crate::state::SidebarSide),
    StatusBar,
    TerminalEdge,
}
