//! Settings -> Sync: the cloud transports' card (OneDrive, Dropbox,
//! GitHub). One builder for the three: the account, the sign-in under
//! way, GitHub's repository, the vault's folder there, the group
//! passphrase, "Sync now".

use super::*;
use iced::widget::column;
use oryxis_sync::cloud::{App, Provider};

use crate::app::CloudSyncMessage;
use crate::state::CloudSignIn;

impl Oryxis {
    /// A button on the card, recorded on the Settings ring.
    fn cloud_button<'a>(&self, label: String, msg: Option<Message>) -> Element<'a, Message> {
        let button = crate::widgets::styled_button_owned(label.clone(), msg.clone(), OryxisColors::t().accent);
        self.cloud_ring(label, msg, button)
    }

    /// A secondary action (Refresh, Disconnect, Cancel): outlined, so it
    /// reads as a button on the card.
    fn cloud_secondary<'a>(&self, label: String, msg: Option<Message>) -> Element<'a, Message> {
        let button = crate::widgets::outlined_button_owned(label.clone(), msg.clone());
        self.cloud_ring(label, msg, button)
    }

    fn cloud_ring<'a>(&self, label: String, msg: Option<Message>, button: Element<'a, Message>) -> Element<'a, Message> {
        let action = crate::keynav::RowAction::activate(msg.unwrap_or(Message::NoOp));
        self.settings_nav_slot_labeled(&label, action, 8.0, button)
    }

    /// The account block: an always-pushed slot (the passphrase input
    /// below keeps its index whatever the sign-in shows).
    fn cloud_account_slot(&self, provider: Provider) -> Element<'_, Message> {
        let c = OryxisColors::t();
        let form = self.vaults.cur().sync.cloud(provider);
        let mut slot = iced::widget::Column::<iced::Element<'_, _>>::new();
        let msg = |m| Message::CloudSync(m);
        if App::oryxis(provider).is_none() {
            return slot
                .push(
                    text(t("cloud_sync_unavailable").replace("{provider}", provider.name()))
                        .size(11)
                        .color(c.warning)
                        .boxed(),
                )
                .push(Space::new().height(10).boxed())
                .boxed();
        }
        // Built only where it shows: building a button records its row
        // on the Settings ring.
        let cancel = || self.cloud_secondary(t("cancel").to_string(), Some(msg(CloudSyncMessage::CloudCancelSignIn(provider))));
        match &form.sign_in {
            CloudSignIn::Starting => {
                slot = slot
                    .push(text(t("cloud_sync_starting")).size(12).color(c.text_secondary).boxed())
                    .push(Space::new().height(8).boxed())
                    .push(cancel());
            }
            CloudSignIn::Browser { .. } => {
                slot = slot
                    .push(text(t("cloud_sync_waiting_browser")).size(12).color(c.text_secondary).boxed())
                    .push(Space::new().height(8).boxed())
                    .push(
                        dir_row(vec![
                            self.cloud_button(
                                t("cloud_sync_open_page").to_string(),
                                Some(msg(CloudSyncMessage::CloudOpenSignInPage(provider))),
                            ),
                            Space::new().width(8).boxed(),
                            cancel(),
                        ])
                        .boxed(),
                    );
            }
            CloudSignIn::Device { code, uri } => {
                slot = slot
                    .push(text(t("cloud_sync_device_code").replace("{uri}", uri)).size(12).color(c.text_secondary).boxed())
                    .push(Space::new().height(6).boxed())
                    .push(
                        text(code.clone())
                            .size(24)
                            .font(iced::Font { weight: iced::font::Weight::Bold, ..iced::Font::MONOSPACE })
                            .color(c.text_primary)
                            .boxed(),
                    )
                    .push(Space::new().height(8).boxed())
                    .push(
                        dir_row(vec![
                            self.cloud_button(
                                t("cloud_sync_open_page").to_string(),
                                Some(msg(CloudSyncMessage::CloudOpenSignInPage(provider))),
                            ),
                            Space::new().width(8).boxed(),
                            self.cloud_secondary(t("cloud_sync_copy_code").to_string(), Some(Message::CopyToClipboard(code.clone()))),
                            Space::new().width(8).boxed(),
                            cancel(),
                        ])
                        .boxed(),
                    );
            }
            CloudSignIn::Idle => match &form.account {
                Some(account) if form.connected() => {
                    slot = slot.push(
                        dir_row(vec![
                            text(t("cloud_sync_connected_as").replace("{name}", &account.name))
                                .size(12)
                                .color(c.text_primary)
                                .boxed(),
                            Space::new().width(Length::Fill).boxed(),
                            self.cloud_secondary(
                                t("cloud_sync_disconnect").to_string(),
                                Some(msg(CloudSyncMessage::CloudDisconnect(provider))),
                            ),
                        ])
                        .align_y(iced::Alignment::Center)
                        .boxed(),
                    );
                }
                _ => {
                    slot = slot.push(self.cloud_button(
                        t("cloud_sync_connect").replace("{provider}", provider.name()),
                        Some(msg(CloudSyncMessage::CloudConnect(provider))),
                    ));
                }
            },
        }
        if let Some(error) = &form.sign_in_error {
            slot = slot.push(Space::new().height(6).boxed()).push(text(error.clone()).size(11).color(c.error).boxed());
        }
        slot.push(Space::new().height(12).boxed()).boxed()
    }

    /// GitHub's repository: an always-pushed slot, empty for the other
    /// providers and until an account is connected.
    fn github_repo_slot(&self, provider: Provider) -> Element<'_, Message> {
        let c = OryxisColors::t();
        let mut slot = iced::widget::Column::<iced::Element<'_, _>>::new();
        let form = &self.vaults.cur().sync.github;
        if provider != Provider::GitHub || !form.connected() {
            return slot.boxed();
        }
        let repos: Vec<String> = match &form.repos {
            Some(Ok(repos)) => repos.iter().map(|r| r.full_name.clone()).collect(),
            _ => Vec::new(),
        };
        let mut options = repos.clone();
        // The chosen repository shows even before (or without) a list.
        if !form.repo.is_empty() && !options.contains(&form.repo) {
            options.insert(0, form.repo.clone());
        }
        let selected = (!form.repo.is_empty()).then(|| form.repo.clone());
        let to_message = |v: String| Message::CloudSync(CloudSyncMessage::GithubRepoPicked(v));
        let current = selected.clone().unwrap_or_default();
        let (prev, next) = crate::keynav::slots::cycle_pair(&options, &current, to_message);
        let picker = pick_list(selected, options, |s: &String| s.clone())
            .placeholder(t("github_sync_pick_repo"))
            .on_select(to_message)
            .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
            .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
            .text_size(13)
            .padding(10)
            .width(Length::Fill)
            .style(crate::widgets::rounded_pick_list_style);
        // Read from the LAST listing, loading or not: a relist (the window
        // coming back from the page a step opened, which may happen the
        // moment the browser takes the focus) keeps the steps in place
        // instead of hiding them until GitHub answers.
        let none_reached = matches!(&form.repos, Some(Ok(listed)) if listed.is_empty());
        let can_install = App::oryxis(Provider::GitHub).is_some_and(|app| app.slug.is_some());
        let gh = |m| Some(Message::CloudSync(m));
        let mut repo_row = vec![
            self.settings_nav_slot_labeled(
                t("github_sync_repo"),
                crate::keynav::RowAction::picker(prev, next),
                crate::widgets::INPUT_RADIUS,
                picker.boxed(),
            ),
            Space::new().width(8).boxed(),
            self.cloud_secondary(
                t("refresh").to_string(),
                (!form.repos_loading).then_some(Message::CloudSync(CloudSyncMessage::GithubLoadRepos)),
            ),
        ];
        // Another repository for the app, beside the picker (after it, so
        // the picker keeps its widget slot); with none reached yet the
        // steps below say it instead.
        if can_install && !none_reached {
            repo_row.push(Space::new().width(8).boxed());
            repo_row.push(self.cloud_secondary(t("github_sync_add_repo").to_string(), gh(CloudSyncMessage::GithubInstallApp)));
        }
        slot = slot
            .push(text(t("github_sync_repo")).size(12).color(c.text_secondary).boxed())
            .push(Space::new().height(4).boxed())
            .push(dir_row(repo_row).align_y(iced::Alignment::Center).boxed());
        // Loading is said unless a listing is already shown; a relist is quiet
        // (Refresh greys out meanwhile).
        let note: Option<(String, iced::Color)> = if form.repos_loading && !matches!(&form.repos, Some(Ok(_))) {
            Some((t("github_sync_loading").to_string(), c.text_muted))
        } else {
            match &form.repos {
                Some(Err(e)) => Some((e.clone(), c.error)),
                Some(Ok(listed)) if listed.iter().any(|r| r.full_name == form.repo && !r.private) => {
                    Some((t("github_sync_public").to_string(), c.warning))
                }
                _ => None,
            }
        };
        if let Some((line, color)) = note {
            slot = slot.push(Space::new().height(6).boxed()).push(text(line).size(11).color(color).boxed());
        }
        if none_reached {
            // The app reaches no repository yet: the two steps on GitHub,
            // in order. The list comes back by itself when the window does.
            let step = |n: &str| text(format!("{n}.")).size(12).color(c.text_secondary).width(18).boxed();
            slot = slot
                .push(Space::new().height(8).boxed())
                .push(text(t("github_sync_no_repos")).size(12).color(c.text_secondary).boxed())
                .push(Space::new().height(10).boxed())
                .push(
                    dir_row(vec![
                        step("1"),
                        self.cloud_secondary(t("github_sync_create_repo").to_string(), gh(CloudSyncMessage::GithubCreateRepo)),
                    ])
                    .align_y(iced::Alignment::Center)
                    .boxed(),
                );
            if can_install {
                slot = slot.push(Space::new().height(8).boxed()).push(
                    dir_row(vec![
                        step("2"),
                        self.cloud_button(t("github_sync_install_it").to_string(), gh(CloudSyncMessage::GithubInstallApp)),
                    ])
                    .align_y(iced::Alignment::Center)
                    .boxed(),
                );
            }
            slot = slot
                .push(Space::new().height(8).boxed())
                .push(text(t("github_sync_relists")).size(11).color(c.text_muted).boxed());
        }
        slot.push(Space::new().height(12).boxed()).boxed()
    }

    /// The vault's folder in the app folder or the repository: an
    /// always-pushed slot, empty until the account (and GitHub's
    /// repository) is there. The field first, the folders already there
    /// beside it, then what is said about them.
    fn cloud_folder_slot(&self, provider: Provider) -> Element<'_, Message> {
        let c = OryxisColors::t();
        let sync = &self.vaults.cur().sync;
        let form = sync.cloud(provider);
        let mut slot = iced::widget::Column::<iced::Element<'_, _>>::new();
        if !form.connected() || (provider == Provider::GitHub && form.repo.is_empty()) {
            return slot.boxed();
        }
        let folder = sync.cloud_folder.clone();
        let found: Vec<String> = match &form.folders {
            Some(Ok(found)) => found.clone(),
            _ => Vec::new(),
        };
        let label = t("cloud_sync_folder").replace("{vault}", &self.vault_name(self.vaults.cur().id));
        let field_id = iced::widget::Id::new("sync-cloud-folder");
        let field = self.settings_nav_slot_labeled(
            &label,
            crate::keynav::RowAction::input(field_id.clone()),
            crate::widgets::INPUT_RADIUS,
            text_input(oryxis_sync::cloud::FALLBACK_FOLDER, &sync.cloud_folder).size(crate::widgets::FIELD_TEXT_SIZE)
                .id(field_id)
                .on_input(|v| Message::CloudSync(CloudSyncMessage::CloudFolderTyped(v)))
                .padding(10)
                .width(Length::Fill)
                .style(crate::widgets::rounded_input_style)
                .align_x(dir_align_x())
                .boxed(),
        );
        slot = slot
            .push(text(label.clone()).size(12).color(c.text_secondary).boxed())
            .push(Space::new().height(4).boxed())
            .push(
                dir_row(vec![
                    field,
                    Space::new().width(8).boxed(),
                    self.cloud_secondary(
                        t("refresh").to_string(),
                        (!form.folders_loading).then_some(Message::CloudSync(CloudSyncMessage::CloudLoadFolders(provider))),
                    ),
                ])
                .align_y(iced::Alignment::Center)
                .boxed(),
            );
        let valid = oryxis_sync::cloud::check_folder(&folder).is_ok();
        let shown = if valid { folder.as_str() } else { "…" };
        let place = match provider {
            Provider::GitHub => t("cloud_sync_folder_where_repo").replace("{repo}", &form.repo),
            Provider::OneDrive | Provider::Dropbox => t("cloud_sync_folder_where_app").to_string(),
        };
        slot = slot
            .push(Space::new().height(6).boxed())
            .push(text(place.replace("{folder}", shown)).size(11).color(c.text_muted).boxed());
        // The OTHER vault folders the place holds, one button each: how a
        // second device joins the folder its vault already writes. After
        // the field, so the field keeps its widget slot.
        let others: Vec<&String> = found.iter().filter(|f| **f != folder).collect();
        if !others.is_empty() {
            let mut chips: Vec<Element<'_, Message>> = vec![
                text(t("cloud_sync_folder_existing")).size(11).color(c.text_secondary).boxed(),
                Space::new().width(8).boxed(),
            ];
            for (i, other) in others.into_iter().enumerate() {
                if i > 0 {
                    chips.push(Space::new().width(6).boxed());
                }
                chips.push(self.cloud_secondary(
                    (*other).clone(),
                    Some(Message::CloudSync(CloudSyncMessage::CloudFolderChosen(provider, (*other).clone()))),
                ));
            }
            slot = slot
                .push(Space::new().height(8).boxed())
                .push(dir_row(chips).align_y(iced::Alignment::Center).boxed());
        }
        // Not chosen in this place yet, and the place was looked at: the
        // person confirms (the name is there: join it; it is not: start
        // it). Never offered before the listing answered.
        let listed = matches!(&form.folders, Some(Ok(_))) && !form.folders_loading;
        let open = valid && listed && !self.cloud_folder_settled(provider);
        let joins = found.contains(&folder);
        let note: Option<(String, iced::Color)> = if !valid {
            Some((t("cloud_sync_folder_invalid").to_string(), c.error))
        } else if form.folders_loading {
            Some((t("cloud_sync_folder_loading").to_string(), c.text_muted))
        } else if let Some(Err(e)) = &form.folders {
            Some((e.clone(), c.error))
        } else if open && !found.is_empty() && !joins {
            Some((t("cloud_sync_folder_unsettled").to_string(), c.warning))
        } else {
            None
        };
        if let Some((line, color)) = note {
            slot = slot.push(Space::new().height(6).boxed()).push(text(line).size(11).color(color).boxed());
        }
        if open {
            let label = if joins { "cloud_sync_folder_use" } else { "cloud_sync_folder_start" };
            slot = slot.push(Space::new().height(8).boxed()).push(self.cloud_button(
                t(label).replace("{folder}", &folder),
                Some(Message::CloudSync(CloudSyncMessage::CloudFolderChosen(provider, folder.clone()))),
            ));
        }
        slot.push(Space::new().height(12).boxed()).boxed()
    }

    /// The card under the transport picker for a cloud transport.
    pub(super) fn sync_cloud_card(&self, provider: Provider) -> Element<'_, Message> {
        let c = OryxisColors::t();
        let form = self.vaults.cur().sync.cloud(provider);
        let desc = match provider {
            Provider::OneDrive => "cloud_sync_desc_onedrive",
            Provider::Dropbox => "cloud_sync_desc_dropbox",
            Provider::GitHub => "cloud_sync_desc_github",
        };
        let mut col = column![text(t(desc)).size(11).color(c.text_muted), Space::new().height(10)];
        col = col
            .push(self.cloud_account_slot(provider))
            .push(self.github_repo_slot(provider))
            .push(self.cloud_folder_slot(provider));
        let pass_id = match provider {
            Provider::OneDrive => "sync-onedrive-passphrase",
            Provider::Dropbox => "sync-dropbox-passphrase",
            Provider::GitHub => "sync-github-passphrase",
        };
        col = col
            .push(text(t("sftp_sync_passphrase")).size(12).color(c.text_secondary).boxed())
            .push(Space::new().height(4).boxed())
            .push(self.sync_passphrase_block(pass_id, Length::Fill))
            .push(Space::new().height(12).boxed());
        let ready = form.connected()
            && (provider != Provider::GitHub || !form.repo.is_empty())
            && oryxis_sync::cloud::check_folder(&self.vaults.cur().sync.cloud_folder).is_ok();
        // Sync now with a folder not chosen here lists first and runs once
        // the listing settles it (`run_cloud_sync_round`).
        let sync_now = Message::CloudSync(CloudSyncMessage::CloudSyncNow(provider));
        col = col.push(self.settings_nav_slot_labeled(
            t("sync_now"),
            crate::keynav::RowAction::activate(sync_now.clone()),
            8.0,
            crate::widgets::styled_button_opt(t("sync_now"), (!form.in_progress && ready).then_some(sync_now), c.accent),
        ));
        if let Some(status) = &form.status {
            let (msg, color) = match status {
                Ok(s) => (s.clone(), c.success),
                Err(e) => (e.clone(), c.error),
            };
            col = col.push(Space::new().height(8).boxed()).push(text(msg).size(11).color(color).boxed());
            if let Some(hint) = self.sync_passphrase_recovery_hint(status) {
                col = col.push(Space::new().height(4).boxed()).push(hint);
            }
        }
        let note = match provider {
            Provider::GitHub => "github_sync_note",
            Provider::OneDrive | Provider::Dropbox => "cloud_sync_note",
        };
        col = col.push(Space::new().height(10).boxed()).push(text(t(note)).size(10).color(c.text_muted).boxed());
        col.boxed()
    }
}
