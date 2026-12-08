//! The app's side of `oryxis_vault::mcp_consent`: `oryxis-mcp` asks to
//! hand a host's stored password to `sudo`, and the person answers here.
//!
//! The folder is polled by the deep-link subscription. A request is
//! CLAIMED only when its vault is open and unlocked in this instance:
//! the answer is signed with that vault's key, and a question nobody can
//! answer is better left unclaimed, so the server tells its agent to
//! have the vault unlocked instead of waiting a full minute. Every way a
//! dialog ends writes an answer (the person, its deadline, the vault
//! locking, the app quitting), except a request the server withdrew,
//! which only goes away.

use iced::Task;
use oryxis_vault::mcp_consent::{self, Answer, Decision, DenyReason, SudoRequest};

use crate::app::{Message, Oryxis};
use crate::messages::McpMessage;
use crate::state::McpSudoCard;

impl Oryxis {
    pub(crate) fn handle_mcp_sudo(&mut self, message: McpMessage) -> Result<Task<Message>, McpMessage> {
        match message {
            McpMessage::McpSudoScanned(scan) => Ok(self.mcp_sudo_scanned(scan)),
            McpMessage::McpSudoClaimed(claimed) => {
                let id = claimed.request.id.clone();
                if !self.mcp_sudo.push(McpSudoCard::new(*claimed)) {
                    return Ok(Task::none());
                }
                Ok(Task::perform(
                    async { tokio::time::sleep(mcp_consent::DECISION_WINDOW).await },
                    move |()| Message::Mcp(McpMessage::McpSudoExpired(id.clone())),
                ))
            }
            McpMessage::McpSudoAnswered(decision) => {
                if let Some(card) = self.mcp_sudo.take_pending() {
                    let reason = (!decision.allows()).then_some(DenyReason::Person);
                    self.mcp_sudo_answer(&card, decision, reason);
                }
                Ok(Task::none())
            }
            McpMessage::McpSudoExpired(id) => {
                for card in self.mcp_sudo.remove_where(|r| r.id == id) {
                    self.mcp_sudo_answer(&card, Decision::Deny, Some(DenyReason::TimedOut));
                }
                Ok(Task::none())
            }
            McpMessage::McpSudoNoticeClicked(id) => {
                let up = self.mcp_sudo.pending.as_ref().is_some_and(|c| c.request.id == id);
                let window = self.mcp_sudo.alert.as_ref().filter(|a| a.id == id).map(|a| a.window);
                Ok(match (up, window.flatten().or_else(crate::app::resident_window_id)) {
                    (true, Some(w)) => Task::batch([iced::window::minimize(w, false), iced::window::gain_focus(w)]),
                    _ => Task::none(),
                })
            }
            other => Err(other),
        }
    }

    /// The folder changed: drop the dialogs whose request the server
    /// withdrew, then claim what this instance can ask.
    fn mcp_sudo_scanned(&mut self, scan: mcp_consent::Scan) -> Task<Message> {
        let Some(dir) = mcp_consent::consent_dir() else {
            return Task::none();
        };
        // A dialog whose claim is gone stands for a call that ended
        // (cancelled, or timed out on the server's side): nothing to
        // answer any more. Read off the folder now, not off the scan:
        // a claim made after the scan would read as withdrawn.
        let withdrawn: Vec<String> = self
            .mcp_sudo
            .ids()
            .into_iter()
            .filter(|id| mcp_consent::status(&dir, id) != mcp_consent::Status::Claimed)
            .collect();
        if !withdrawn.is_empty() {
            self.mcp_sudo.remove_where(|r| withdrawn.contains(&r.id));
        }
        let mut tasks = Vec::new();
        for request in scan.posted {
            let Some(window) = self.mcp_sudo_window(&request) else {
                continue;
            };
            let Some(claimed) = mcp_consent::claim(&dir, &request.id) else {
                continue;
            };
            tracing::info!(
                target = "oryxis::mcp",
                request = %claimed.request.id,
                host = %claimed.request.host_label,
                vault = %claimed.request.vault_label,
                "sudo approval asked"
            );
            // Raised in that window, so the floating layer is its own
            // (`claim_floats`).
            let vault = claimed.request.vault_id;
            let msg = Message::ForVault(vault, Box::new(Message::Mcp(McpMessage::McpSudoClaimed(Box::new(claimed)))));
            let msg = match window.or_else(crate::app::resident_window_id) {
                Some(w) => Message::InWindow(w, Box::new(msg)),
                None => msg,
            };
            tasks.push(Task::done(msg));
        }
        Task::batch(tasks)
    }

    /// The window to ask `request` in (`None` inside = the resident
    /// one), or `None` when this instance cannot ask it: no window is up
    /// (hidden to the tray), or the request's vault is not open and
    /// unlocked here, so the answer could not be signed. The window the
    /// user works in when it is on that vault; else that window anyway
    /// when ITS vault is unlocked (a locked one draws its lock screen and
    /// no dialog); else a window on the request's vault.
    fn mcp_sudo_window(&self, request: &SudoRequest) -> Option<Option<iced::window::Id>> {
        if self.is_window_hidden || !self.mcp_sudo_vault_unlocked(request.vault_id) {
            return None;
        }
        let input = self.input_window();
        let input_vault = self.vault_of_window(input);
        if input_vault == request.vault_id || self.mcp_sudo_vault_unlocked(input_vault) {
            return Some(input);
        }
        self.window_on_vault(request.vault_id)
    }

    fn mcp_sudo_vault_unlocked(&self, vault: uuid::Uuid) -> bool {
        self.vaults.all().any(|v| {
            v.id == vault
                && v.vault_ui.state == crate::state::VaultState::Unlocked
                && v.store.as_ref().is_some_and(|s| !s.is_locked())
        })
    }

    /// Write the answer to `card`'s request. An allowance is signed with
    /// its vault's key over the request file's bytes as this app read
    /// them; a vault that cannot sign (locked meanwhile) turns it into a
    /// refusal, never an unsigned allowance.
    pub(crate) fn mcp_sudo_answer(&self, card: &McpSudoCard, decision: Decision, reason: Option<DenyReason>) {
        let Some(dir) = mcp_consent::consent_dir() else {
            return;
        };
        let request = &card.request;
        let signed = || {
            self.vaults
                .all()
                .find(|v| v.id == request.vault_id)
                .and_then(|v| v.store.as_ref())
                .and_then(|s| s.mcp_consent_tag(&card.bytes, decision).ok())
        };
        let answer = match (decision.allows(), decision.allows().then(signed).flatten()) {
            (true, Some(tag)) => Answer { decision, reason: None, tag },
            (true, None) => Answer {
                decision: Decision::Deny,
                reason: Some(DenyReason::Locked),
                tag: String::new(),
            },
            (false, _) => Answer { decision: Decision::Deny, reason, tag: String::new() },
        };
        tracing::info!(
            target = "oryxis::mcp",
            request = %request.id,
            host = %request.host_label,
            decision = ?answer.decision,
            reason = ?answer.reason,
            "sudo approval answered"
        );
        if let Err(e) = mcp_consent::answer(&dir, &request.id, &answer) {
            tracing::warn!(target = "oryxis::mcp", request = %request.id, "sudo approval answer not written: {e}");
        }
    }

    /// The update funnel's: a card that reached the screen in this
    /// update is scrolled to its head. The dialog is one scrollable in
    /// one widget slot, and the next queued request takes it inside the
    /// update that answers the one before (an answer, Esc, its deadline,
    /// the vault locking, the server withdrawing it): no frame goes by
    /// with the slot empty, so the card would open at the offset the
    /// previous one was answered at, its buttons on screen and its
    /// host, login and warnings above the fold. In the window that
    /// draws the card (`floats_here`): the handover raises nothing, so
    /// `claim_floats` does not move it.
    ///
    /// The keyboard ring starts over with the card too. Every card is
    /// the same `ModalSurface`, so a selection the previous one left
    /// (the ring Tabbed onto Allow, or the cursor resting on it, which
    /// selects without drawing a ring) survives the handover as far as
    /// the key router is concerned, and the next Enter would fire that
    /// row on a card nobody read, its buttons below the fold. Dropped
    /// here, where every path that seats a card meets (an answer, Esc,
    /// a deadline, a lock, a withdrawal), so the card opens on Deny.
    /// Only a selection the CARD owns (`ModalNavState::restart`): a
    /// request lands whenever the agent calls, under a new-tab picker or
    /// a palette the person is stepping through with the arrows, and
    /// those surfaces sit ahead of the card in `Modal::ESC_ORDER`, so
    /// their selection is the one Enter acts on; dropping it would make
    /// that Enter take the top row instead of the one stepped onto.
    pub(crate) fn mcp_sudo_housekeeping(&mut self) -> Vec<Task<Message>> {
        let mut tasks = self.mcp_sudo_settle_alert();
        if !self.mcp_sudo.came_up() {
            return tasks;
        }
        self.keynav
            .modal
            .restart(crate::keynav::ModalSurface::Modal(crate::state::Modal::McpSudoConfirm));
        tasks.push(self.mcp_sudo_scroll_card(false));
        tasks.extend(self.mcp_sudo_raise_alert());
        tasks
    }

    /// The window that draws the card: the one floats are raised in.
    fn mcp_sudo_card_window(&self) -> Option<iced::window::Id> {
        self.float_window
            .filter(|w| self.extra_windows.contains_key(w))
            .or_else(crate::app::resident_window_id)
    }

    /// Whether `window` has the keyboard. Read in the app-wide half of the
    /// update funnel, where the resident window's values are the fields.
    fn mcp_sudo_window_focused(&self, window: Option<iced::window::Id>) -> bool {
        match window.and_then(|w| self.extra_windows.get(&w)) {
            Some(extra) => extra.focused,
            None => self.window_focused,
        }
    }

    /// A card came up in a window the person is not looking at: the
    /// window asks for attention (the taskbar flashes, the dock bounces)
    /// and an OS notice says what waits, a click on it bringing the
    /// window forward. No focus is taken: the OS forbids it to a window
    /// in the background, and a dialog that grabs the keyboard mid-typing
    /// gets the wrong answer.
    fn mcp_sudo_raise_alert(&mut self) -> Vec<Task<Message>> {
        let Some(card) = self.mcp_sudo.pending.as_ref() else {
            return Vec::new();
        };
        let window = self.mcp_sudo_card_window();
        if self.mcp_sudo_window_focused(window) {
            return Vec::new();
        }
        let id = card.request.id.clone();
        let (title, body) = crate::state::sudo_notice_text(&card.request);
        self.push_clickable_os_notice(
            &title,
            &body,
            crate::util::NoticeClick { tag: id.clone(), wait: mcp_consent::DECISION_WINDOW },
            crate::dispatch_global::NoticeAction::McpSudo(id.clone()),
        );
        self.mcp_sudo.alert = Some(crate::state::SudoAlert { id, window });
        window
            .map(|w| iced::window::request_user_attention(w, Some(iced::window::UserAttention::Critical)))
            .into_iter()
            .collect()
    }

    /// Take the alert back once it has done its job or lost its object:
    /// the card left (answered, expired, refused by a lock or the exit,
    /// withdrawn by the server) or its window got the focus. Every end of
    /// a card goes through the update funnel, so this one check covers
    /// them all.
    fn mcp_sudo_settle_alert(&mut self) -> Vec<Task<Message>> {
        let Some(alert) = self.mcp_sudo.alert.as_ref() else {
            return Vec::new();
        };
        let on_screen = self.mcp_sudo.pending.as_ref().map(|c| c.request.id.as_str());
        if !alert.settled(on_screen, self.mcp_sudo_window_focused(alert.window)) {
            return Vec::new();
        }
        let Some(alert) = self.mcp_sudo.alert.take() else {
            return Vec::new();
        };
        self.take_back_os_notice(alert.id);
        alert
            .window
            .filter(|w| self.extra_windows.contains_key(w) || Some(*w) == crate::app::resident_window_id())
            .map(|w| iced::window::request_user_attention(w, None))
            .into_iter()
            .collect()
    }

    /// Scroll the dialog's card to its head, or to its end (the buttons
    /// come after the command's last line): the keyboard ring moving onto
    /// a button brings that row, and the command's tail above it, on
    /// screen, so Enter never fires an Allow nobody saw. Run in the window
    /// that draws the card (`floats_here`): the handover of a queued
    /// request raises nothing, so `claim_floats` does not move it.
    pub(crate) fn mcp_sudo_scroll_card(&mut self, to_end: bool) -> Task<Message> {
        use iced::widget::operation::{scrollable, Animation};
        let window = self.float_window.filter(|w| {
            self.extra_windows.contains_key(w) || self.window_ctx.as_ref().is_some_and(|c| c.id == *w)
        });
        let id = || iced::widget::Id::new(crate::views::mcp_sudo::MCP_SUDO_CARD_SCROLL_ID);
        if to_end {
            self.run_in_window(window, move |_| {
                scrollable::snap_to(id(), scrollable::RelativeOffset { x: None, y: Some(1.0) }, Animation::Instant)
            })
        } else {
            self.run_in_window(window, move |_| {
                scrollable::scroll_to(id(), scrollable::AbsoluteOffset { x: 0.0, y: 0.0 }, Animation::Instant)
            })
        }
    }

    /// The acting vault is locking (soft or manual) or going away: its
    /// questions are refused, the other vaults' stay up.
    pub(crate) fn mcp_sudo_on_lock(&mut self) {
        let vault = self.vaults.current_id();
        for card in self.mcp_sudo.remove_where(|r| r.vault_id == vault) {
            self.mcp_sudo_answer(&card, Decision::Deny, Some(DenyReason::Locked));
        }
    }

    /// The app is quitting or hiding to the tray (`persist_before_exit`):
    /// every question still up is refused, so the server answers its
    /// agent now rather than at its deadline.
    pub(crate) fn mcp_sudo_on_exit(&mut self) {
        for card in self.mcp_sudo.remove_where(|_| true) {
            self.mcp_sudo_answer(&card, Decision::Deny, Some(DenyReason::AppClosed));
        }
    }
}
