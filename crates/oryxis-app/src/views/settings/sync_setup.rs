//! Settings -> Sync: the setup assistant (`dispatch_sync_setup.rs`),
//! drawn in place of the page while it is up. Five steps with words
//! around the page's own blocks: the method cards, each method's card,
//! the pairing card and the options card are the page's, so what is set
//! here is what the page shows afterwards.

use super::*;
use iced::widget::column;
use oryxis_sync::cloud::Provider;

use crate::app::SyncSetupMessage;
use crate::state::{SyncSetup, SyncSetupRole, SyncSetupStep};

fn setup_msg(m: SyncSetupMessage) -> Message {
    Message::SyncSetup(m)
}

impl Oryxis {
    /// A footer or step button, recorded on the Settings ring while it
    /// can be pressed (Enter never lands on a disabled one).
    fn setup_button<'a>(&self, label: String, msg: Option<Message>, color: Color) -> Element<'a, Message> {
        let button = crate::widgets::styled_button_owned(label.clone(), msg.clone(), color);
        self.setup_ring(label, msg, button)
    }

    /// Back and Skip: outlined, so they read as buttons on the card.
    fn setup_secondary<'a>(&self, label: String, msg: Option<Message>) -> Element<'a, Message> {
        let button = crate::widgets::outlined_button_owned(label.clone(), msg.clone());
        self.setup_ring(label, msg, button)
    }

    fn setup_ring<'a>(&self, label: String, msg: Option<Message>, button: Element<'a, Message>) -> Element<'a, Message> {
        match msg {
            Some(msg) => self.settings_nav_slot_labeled(&label, crate::keynav::RowAction::activate(msg), 8.0, button),
            None => button,
        }
    }

    /// The header: whose sync this is, where in the steps, a bar per step.
    fn setup_header(&self, step: SyncSetupStep, title_key: &'static str) -> Element<'_, Message> {
        let c = OryxisColors::t();
        let total = SyncSetupStep::ALL.len();
        let mut bars: Vec<Element<'_, Message>> = Vec::new();
        for (i, s) in SyncSetupStep::ALL.iter().enumerate() {
            if i > 0 {
                bars.push(Space::new().width(6).boxed());
            }
            let lit = s.number() <= step.number();
            bars.push(
                container(Space::new().height(4))
                    .width(Length::FillPortion(1))
                    .style(move |_: &iced::Theme| container::Style {
                        background: Some(Background::Color(if lit { c.accent } else { c.border })),
                        border: Border { radius: Radius::from(2.0), ..Default::default() },
                        ..Default::default()
                    })
                    .boxed(),
            );
        }
        column![
            text(t("sync_setup_title").replace("{vault}", &self.vault_name(self.vaults.cur().id)))
                .size(18)
                .color(c.text_primary),
            Space::new().height(4),
            text(
                t("sync_setup_step")
                    .replace("{n}", &step.number().to_string())
                    .replace("{total}", &total.to_string())
            )
            .size(11)
            .color(c.text_muted),
            Space::new().height(8),
            dir_row(bars),
            Space::new().height(18),
            text(t(title_key)).size(15).color(c.text_primary),
        ]
        .width(Length::Fill)
        .align_x(dir_align_x())
        .boxed()
    }

    /// One explained point: a glyph and a sentence.
    fn setup_point<'a>(glyph: iced::widget::Text<'static>, key: &'static str) -> Element<'a, Message> {
        let c = OryxisColors::t();
        dir_row(vec![
            container(glyph.size(16).color(c.accent)).width(28).boxed(),
            text(t(key)).size(13).color(c.text_secondary).width(Length::Fill).boxed(),
        ])
        .align_y(iced::Alignment::Start)
        .boxed()
    }

    /// One of the two answers on the role step: a card with a title and
    /// what it leads to, the picked one outlined.
    fn setup_role_card<'a>(&self, role: SyncSetupRole, picked: bool) -> Element<'a, Message> {
        let (title, body) = match role {
            SyncSetupRole::First => ("sync_setup_role_first_title", "sync_setup_role_first_body"),
            SyncSetupRole::Join => ("sync_setup_role_join_title", "sync_setup_role_join_body"),
        };
        let msg = setup_msg(SyncSetupMessage::SetupRolePicked(role));
        let card = button(
            column![
                text(t(title)).size(14).color(OryxisColors::t().text_primary),
                Space::new().height(4),
                text(t(body)).size(12).color(OryxisColors::t().text_muted),
            ]
            .width(Length::Fill)
            .align_x(dir_align_x()),
        )
        .on_press(msg.clone())
        .padding(14)
        .width(Length::Fill)
        .style(move |_: &iced::Theme, status: BtnStatus| {
            let c = OryxisColors::t();
            let tint = |t: f32| crate::theme::mix(c.bg_selected, c.accent, t);
            let background = match (picked, status) {
                (true, BtnStatus::Pressed) => tint(0.26),
                (true, BtnStatus::Hovered) => tint(0.18),
                (true, _) => tint(0.10),
                (false, BtnStatus::Pressed) => tint(0.12),
                (false, BtnStatus::Hovered) => c.bg_selected,
                (false, _) => c.bg_surface,
            };
            button::Style {
                background: Some(Background::Color(background)),
                text_color: c.text_primary,
                border: Border {
                    radius: Radius::from(8.0),
                    color: if picked { c.accent } else { c.border },
                    width: if picked { 2.0 } else { 1.0 },
                },
                ..Default::default()
            }
        });
        self.settings_nav_slot_labeled(t(title), crate::keynav::RowAction::activate(msg), 8.0, card.boxed())
    }

    /// The method's own block on the Connect step: the page's card for
    /// it, and for SFTP the round button the page keeps in its options.
    fn setup_method_block(&self) -> Element<'_, Message> {
        let c = OryxisColors::t();
        let transport = self.shown_transport().to_string();
        match transport.as_str() {
            "p2p" => self.sync_devices_card(),
            "sftp" => {
                let sftp = &self.vaults.cur().sync.sftp;
                let (label, msg) = if sftp.in_progress {
                    (t("sftp_sync_running").to_string(), None)
                } else {
                    (t("sync_now").to_string(), Some(Message::Sync(SyncMessage::Now)))
                };
                let mut col = self.sync_snapshot_card().push(Space::new().height(12).boxed()).push(self.setup_button(label, msg, c.accent));
                if let Some(status) = &sftp.status {
                    let (line, color) = match status {
                        Ok(s) => (s.clone(), c.success),
                        Err(e) => (e.clone(), c.error),
                    };
                    col = col.push(Space::new().height(8).boxed()).push(text(line).size(11).color(color).boxed());
                    if let Some(hint) = self.sync_passphrase_recovery_hint(status) {
                        col = col.push(Space::new().height(4).boxed()).push(hint);
                    }
                }
                panel_section(col)
            }
            "folder" => self.sync_folder_card(),
            "git" => self.sync_git_card(),
            "webdav" => self.sync_webdav_card(),
            other => match Provider::from_token(other) {
                Some(provider) => panel_section(column![self.sync_cloud_card(provider)]),
                None => self.sync_devices_card(),
            },
        }
    }

    /// The step's body.
    fn setup_body(&self, setup: &SyncSetup) -> Element<'_, Message> {
        let c = OryxisColors::t();
        let role = setup.role.unwrap_or(SyncSetupRole::First);
        let p2p = self.sync_uses_p2p();
        match setup.step {
            SyncSetupStep::Intro => column![
                Self::setup_point(iced_fonts::lucide::refresh_cw(), "sync_setup_intro_what"),
                Space::new().height(12),
                Self::setup_point(iced_fonts::lucide::shield_check(), "sync_setup_intro_private"),
                Space::new().height(12),
                Self::setup_point(iced_fonts::lucide::cloud(), "sync_setup_intro_where"),
                Space::new().height(12),
                Self::setup_point(iced_fonts::lucide::key_round(), "sync_setup_intro_secrets"),
            ]
            .width(Length::Fill)
            .boxed(),
            SyncSetupStep::Role => column![
                text(t("sync_setup_role_question")).size(13).color(c.text_secondary),
                Space::new().height(12),
                dir_row(vec![
                    container(self.setup_role_card(SyncSetupRole::First, setup.role == Some(SyncSetupRole::First)))
                        .width(Length::FillPortion(1))
                        .boxed(),
                    Space::new().width(10).boxed(),
                    container(self.setup_role_card(SyncSetupRole::Join, setup.role == Some(SyncSetupRole::Join)))
                        .width(Length::FillPortion(1))
                        .boxed(),
                ]),
            ]
            .width(Length::Fill)
            .boxed(),
            SyncSetupStep::Method => {
                let lead = match role {
                    SyncSetupRole::First => "sync_setup_method_first",
                    SyncSetupRole::Join => "sync_setup_method_join",
                };
                column![
                    text(t(lead)).size(13).color(c.text_secondary),
                    Space::new().height(12),
                    panel_section(self.transport_grid(self.shown_transport(), true)),
                ]
                .width(Length::Fill)
                .boxed()
            }
            SyncSetupStep::Connect => {
                let lead = match (p2p, role) {
                    (false, SyncSetupRole::First) => "sync_setup_connect_first",
                    (false, SyncSetupRole::Join) => "sync_setup_connect_join",
                    (true, SyncSetupRole::First) => "sync_setup_connect_p2p_first",
                    (true, SyncSetupRole::Join) => "sync_setup_connect_p2p_join",
                };
                // Under the block, in an always-pushed slot: where the
                // step stands.
                let (line, color) = if self.sync_setup_joined_nothing() {
                    (t("sync_setup_join_empty"), c.warning)
                } else if self.sync_setup_connected() {
                    (t("sync_setup_connected_ok"), c.success)
                } else if p2p {
                    (t("sync_setup_connect_waiting_p2p"), c.text_muted)
                } else {
                    (t("sync_setup_connect_waiting"), c.text_muted)
                };
                column![
                    text(t(lead)).size(13).color(c.text_secondary),
                    Space::new().height(12),
                    self.setup_method_block(),
                    Space::new().height(10),
                    text(line).size(12).color(color),
                ]
                .width(Length::Fill)
                .boxed()
            }
            SyncSetupStep::Done => {
                let body = if p2p { "sync_setup_done_body_p2p" } else { "sync_setup_done_body" };
                column![
                    text(t(body)).size(13).color(c.text_secondary),
                    Space::new().height(12),
                    self.sync_options_card(self.vaults.cur().sync.transport == "sftp", p2p),
                ]
                .width(Length::Fill)
                .boxed()
            }
        }
    }

    /// The footer: Back, then Skip and the step's way forward.
    fn setup_footer(&self, setup: &SyncSetup) -> Element<'_, Message> {
        let c = OryxisColors::t();
        let forward: Option<Element<'_, Message>> = match setup.step {
            SyncSetupStep::Intro => Some(self.setup_button(
                t("sync_setup_start").to_string(),
                Some(setup_msg(SyncSetupMessage::SetupBegin)),
                c.accent,
            )),
            // The role cards are the way forward.
            SyncSetupStep::Role => None,
            SyncSetupStep::Method => Some(self.setup_button(
                t("sync_setup_next").to_string(),
                Some(setup_msg(SyncSetupMessage::SetupStepNext)),
                c.accent,
            )),
            SyncSetupStep::Connect => Some(self.setup_button(
                t("sync_setup_next").to_string(),
                self.sync_setup_connected().then_some(setup_msg(SyncSetupMessage::SetupStepNext)),
                c.accent,
            )),
            SyncSetupStep::Done => Some(self.setup_button(
                t("sync_setup_finish").to_string(),
                Some(setup_msg(SyncSetupMessage::FinishSyncSetup)),
                c.accent,
            )),
        };
        let mut items: Vec<Element<'_, Message>> = Vec::new();
        if setup.step != SyncSetupStep::Intro {
            items.push(self.setup_secondary(t("sync_setup_back").to_string(), Some(setup_msg(SyncSetupMessage::SetupStepBack))));
        }
        items.push(Space::new().width(Length::Fill).boxed());
        if setup.step != SyncSetupStep::Done {
            items.push(self.setup_secondary(t("sync_setup_skip").to_string(), Some(setup_msg(SyncSetupMessage::SkipSyncSetup))));
        }
        if let Some(forward) = forward {
            items.push(Space::new().width(8).boxed());
            items.push(forward);
        }
        dir_row(items).align_y(iced::Alignment::Center).boxed()
    }

    /// The assistant, in place of the page.
    pub(super) fn sync_setup_view(&self, setup: &SyncSetup) -> Element<'_, Message> {
        let title = match setup.step {
            SyncSetupStep::Intro => "sync_setup_intro_title",
            SyncSetupStep::Role => "sync_setup_role_title",
            SyncSetupStep::Method => "sync_setup_method_title",
            SyncSetupStep::Connect => "sync_setup_connect_title",
            SyncSetupStep::Done => "sync_setup_done_title",
        };
        column![
            self.setup_header(setup.step, title),
            Space::new().height(14),
            self.setup_body(setup),
            Space::new().height(20),
            self.setup_footer(setup),
        ]
        .width(Length::Fill)
        .align_x(dir_align_x())
        .boxed()
    }
}
