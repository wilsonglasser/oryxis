//! The "Move / Copy to vault" dialog (issue #304, `Modal::HostTransfer`):
//! which vault the hosts go to, the password of a vault that is locked
//! here, and what stays behind. The work is `dispatch_host_transfer.rs`.

use iced::Widget as _;
use iced::border::Radius;
use iced::widget::{container, pick_list, text, Space};
use iced::{Background, Border, Element, Length};

use crate::app::{Message, MultiVaultMessage, Oryxis};
use crate::dispatch_host_transfer::HOST_TRANSFER_PASSWORD_INPUT;
use crate::i18n::t;
use crate::keynav::RowAction;
use crate::state::{CopySettingsChoice, HostTransfer, HostTransferMode};
use crate::theme::OryxisColors;
use crate::widgets::{dir_align_x, dir_row, styled_button_opt};

impl Oryxis {
    pub(crate) fn build_host_transfer<'a>(&'a self, form: &'a HostTransfer) -> Element<'a, Message> {
        let c = OryxisColors::t();
        self.modal_nav_reset();
        let submit = Message::MultiVault(MultiVaultMessage::HostTransferSubmit);
        let cancel = Message::MultiVault(MultiVaultMessage::CancelHostTransfer);
        let (title, confirm, note) = match form.mode {
            HostTransferMode::Move => (t("host_transfer_move_title"), t("host_transfer_move"), t("host_transfer_move_note")),
            HostTransferMode::Copy => (t("host_transfer_copy_title"), t("host_transfer_copy"), t("host_transfer_copy_note")),
        };
        let intro = match form.hosts.as_slice() {
            [one] => {
                let label = self
                    .vaults
                    .cur()
                    .connections
                    .iter()
                    .find(|c| c.id == *one)
                    .map(|c| c.label.clone())
                    .unwrap_or_default();
                t("host_transfer_body_one").replacen("{host}", &label, 1)
            }
            many => t("host_transfer_body_many").replacen("{n}", &many.len().to_string(), 1),
        };
        let wrap = |s: String, size: f32, color| text(s).size(size).color(color).width(Length::Fill).align_x(dir_align_x());

        let mut body = iced::widget::Column::<Element<'a, Message>>::new()
            .width(Length::Fill)
            .align_x(dir_align_x())
            .push(wrap(title.to_string(), 16.0, c.text_primary).boxed())
            .push(Space::new().height(4).boxed())
            .push(wrap(intro, 12.0, c.text_secondary).boxed())
            .push(Space::new().height(14).boxed());

        let targets = self.transfer_targets(form.source);
        if targets.is_empty() {
            body = body.push(wrap(t("host_transfer_no_target").to_string(), 12.0, c.text_secondary).boxed());
        } else {
            let choices: Vec<CopySettingsChoice> = targets
                .iter()
                .map(|id| CopySettingsChoice { vault: Some(*id), label: self.vault_name(*id) })
                .collect();
            let selected = choices.iter().find(|ch| ch.vault == form.target).cloned();
            let step = |by: isize| {
                let at = targets.iter().position(|id| Some(*id) == form.target).unwrap_or(0) as isize;
                let next = targets[(at + by).rem_euclid(targets.len() as isize) as usize];
                Message::MultiVault(MultiVaultMessage::HostTransferTargetPicked(next))
            };
            body = body
                .push(text(t("host_transfer_target")).size(12).color(c.text_secondary).boxed())
                .push(Space::new().height(4).boxed())
                .push(self.modal_nav_slot(
                    RowAction::picker(Some(step(-1)), Some(step(1))),
                    6.0,
                    false,
                    pick_list(selected, choices, |choice: &CopySettingsChoice| choice.to_string()).text_size(crate::widgets::FIELD_TEXT_SIZE)
                        .on_select(|choice: CopySettingsChoice| match choice.vault {
                            Some(id) => Message::MultiVault(MultiVaultMessage::HostTransferTargetPicked(id)),
                            None => Message::NoOp,
                        })
                        .width(Length::Fill)
                        .boxed(),
                ));
        }
        // Always pushed (index + type stable): the password row exists
        // only while the target is locked here.
        let password_row: Element<'a, Message> = match form.target {
            Some(target) if form.needs_password => {
                let id = iced::widget::Id::new(HOST_TRANSFER_PASSWORD_INPUT);
                let idx = self.modal_nav_record(RowAction::input(id.clone()));
                let toggle = Message::MultiVault(MultiVaultMessage::HostTransferPasswordToggle);
                let field = crate::widgets::password_input_with_eye_nav(
                    t("host_transfer_password_placeholder"),
                    form.password.as_str(),
                    |v| Message::MultiVault(MultiVaultMessage::HostTransferPasswordChanged(v.into())),
                    Some(submit.clone()),
                    form.password_visible,
                    toggle.clone(),
                    10.0,
                    Some(id),
                    |eye| self.modal_nav_slot(RowAction::activate(toggle), 6.0, false, eye),
                );
                iced::widget::column![
                    Space::new().height(12),
                    text(t("host_transfer_password").replacen("{vault}", &self.vault_name(target), 1))
                        .size(12)
                        .color(c.text_secondary),
                    Space::new().height(4),
                    self.modal_nav_ring_at(idx, crate::widgets::INPUT_RADIUS, false, field),
                ]
                .boxed()
            }
            _ => Space::new().boxed(),
        };
        body = body
            .push(password_row)
            .push(Space::new().height(12).boxed())
            .push(wrap(note.to_string(), 11.0, c.text_muted).boxed());
        if let Some(error) = &form.error {
            body = body
                .push(Space::new().height(10).boxed())
                .push(wrap(error.clone(), 12.0, c.error).boxed());
        }
        let armed = form.target.is_some() && !form.busy && !(form.needs_password && form.password.is_empty());
        let confirm_label = if form.busy { t("host_transfer_working") } else { confirm };
        body = body.push(Space::new().height(16).boxed()).push(
            dir_row(vec![
                self.modal_nav_slot_default(
                    RowAction::activate(submit.clone()),
                    6.0,
                    true,
                    styled_button_opt(confirm_label, armed.then_some(submit), c.accent),
                ),
                Space::new().width(8).boxed(),
                self.modal_nav_slot(RowAction::activate(cancel.clone()), 6.0, false, crate::widgets::cancel_button(cancel)),
            ])
            .boxed(),
        );
        container(body.padding(24))
            .width(Length::Fixed(420.0))
            .style(|_| container::Style {
                background: Some(Background::Color(OryxisColors::t().bg_surface)),
                border: Border { radius: Radius::from(12.0), color: OryxisColors::t().border, width: 1.0 },
                ..Default::default()
            })
            .boxed()
    }
}
