//! A desktop's power verbs (VNC's xvp: shut down, reboot, reset the
//! machine), asked from the pane's menu once the server said it takes
//! them, and confirmed before anything is sent: Cancel is the default row,
//! Esc and the backdrop cancel too.

use iced::border::Radius;
use iced::widget::{column, container, text, Space};
use iced::{Background, Border, Color, Element, Length};
use iced::Widget as _;
use oryxis_rdp::PowerAction;
use uuid::Uuid;

use crate::app::{Message, Oryxis, RemoteDesktopMessage};
use crate::i18n::t;
use crate::state::RemoteDesktopStatus;
use crate::theme::OryxisColors;
use crate::widgets::dir_row;

/// A power request waiting for its confirm.
#[derive(Debug, Clone)]
pub(crate) struct DesktopPowerAsk {
    pub pane_id: Uuid,
    /// The pane's dial generation when asked: a pane that redialled since
    /// gets nothing (the new connection says again whether it takes it).
    pub seq: u64,
    pub action: PowerAction,
    /// The pane's label, said in the question.
    pub name: String,
}

/// The menu label of an action (also the confirm button's).
pub(crate) fn power_label(action: PowerAction) -> &'static str {
    t(match action {
        PowerAction::Shutdown => "remote_desktop_power_shutdown",
        PowerAction::Reboot => "remote_desktop_power_reboot",
        PowerAction::Reset => "remote_desktop_power_reset",
    })
}

impl Oryxis {
    /// Raise the confirm for `action` on the pane's machine, when its
    /// server takes power requests and the session is up.
    pub(crate) fn ask_desktop_power(&mut self, pane_id: Uuid, action: PowerAction) {
        let Some(pane) = self.pane_by_id(pane_id) else {
            return;
        };
        let Some(desktop) = pane.desktop() else {
            return;
        };
        if !desktop.power || !matches!(desktop.status, RemoteDesktopStatus::Connected { .. }) {
            return;
        }
        self.pending_desktop_power = Some(DesktopPowerAsk { pane_id, seq: desktop.seq, action, name: pane.label.clone() });
    }

    /// The confirm's answer: send the request (to the same connection it
    /// was asked of), or nothing.
    pub(crate) fn answer_desktop_power(&mut self, confirmed: bool) {
        let Some(ask) = self.pending_desktop_power.take() else {
            return;
        };
        if !confirmed {
            return;
        }
        let Some(desktop) = self.pane_by_id(ask.pane_id).and_then(|p| p.desktop()) else {
            return;
        };
        if desktop.seq == ask.seq && desktop.power && matches!(desktop.status, RemoteDesktopStatus::Connected { .. }) {
            tracing::info!(pane_id = %ask.pane_id, action = ?ask.action, "vnc: power request sent");
            desktop.input.send(oryxis_rdp::RdpInput::Power(ask.action));
        }
    }

    /// The confirm's card; the caller centers and scrims it.
    pub(crate) fn view_desktop_power_modal(&self) -> Element<'_, Message> {
        use crate::keynav::RowAction;
        let Some(ask) = self.pending_desktop_power.as_ref() else {
            return Space::new().boxed();
        };
        let c = OryxisColors::t();
        self.modal_nav_reset();
        let body = t(match ask.action {
            PowerAction::Shutdown => "remote_desktop_power_confirm_shutdown",
            PowerAction::Reboot => "remote_desktop_power_confirm_reboot",
            PowerAction::Reset => "remote_desktop_power_confirm_reset",
        })
        .replace("{name}", &ask.name);
        let cancel_msg = Message::RemoteDesktop(RemoteDesktopMessage::DesktopPowerCancel);
        let confirm_msg = Message::RemoteDesktop(RemoteDesktopMessage::DesktopPowerConfirm);
        let cancel = self.modal_nav_slot_default(
            RowAction::activate(cancel_msg.clone()),
            6.0,
            false,
            crate::widgets::styled_button(t("cancel"), cancel_msg, c.text_muted),
        );
        // The filled error style marks the action that stops the machine.
        let confirm = self.modal_nav_slot(
            RowAction::activate(confirm_msg.clone()),
            6.0,
            true,
            crate::widgets::styled_button(power_label(ask.action), confirm_msg, c.error),
        );
        let badge = container(iced_fonts::lucide::power().size(22).color(c.error))
            .width(Length::Fixed(48.0))
            .height(Length::Fixed(48.0))
            .center_x(Length::Fixed(48.0))
            .center_y(Length::Fixed(48.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(Color { a: 0.12, ..c.error })),
                border: Border { radius: Radius::from(24.0), ..Default::default() },
                ..Default::default()
            });
        container(
            column![
                badge,
                Space::new().height(14),
                text(body).size(14).color(c.text_primary),
                Space::new().height(18),
                dir_row(vec![cancel, Space::new().width(8).boxed(), confirm]),
            ]
            .width(Length::Fill),
        )
        .width(Length::Fixed(440.0))
        .padding(24)
        .style(move |_| container::Style {
            background: Some(Background::Color(c.bg_sidebar)),
            border: Border { color: c.border, width: 1.0, radius: Radius::from(12.0) },
            ..Default::default()
        })
        .boxed()
    }
}
