//! When a pane that lost its link is dialled again, and what the bar
//! under it has to say meanwhile.
//!
//! The policy half ([`LinkLoss`]) is plain data over instants it is
//! given, so every rule is testable without a clock or a session. The
//! app half drives it: one 1 s tick while something is counting down
//! (mounted by `subscription` only then), one dial in flight at a time.
//!
//! Only a LOST link gets here. A session its far side ended (the user
//! logged out, the server closed it) is over because somebody meant it,
//! and dialling it again would log them back in behind their back. The
//! transport tells the two apart (`TerminalTransport::ended_cleanly`).

use std::time::{Duration, Instant, SystemTime};

use iced::Task;
use uuid::Uuid;

use crate::app::{Message, Oryxis, TabsMessage, TerminalMessage};
use crate::state::{PaneEndVerdict, PaneOrigin};

/// From the drop to the first try: long enough to read what happened and
/// press Stop, short enough that a blip is over before it is noticed.
const FIRST_WAIT: Duration = Duration::from_secs(5);
/// Between tries after that.
const NEXT_WAIT: Duration = Duration::from_secs(30);
/// How long after a wake a try that finds no network is not held against
/// the limit: Wi-Fi and a VPN take their time to come back, and the
/// whole budget would be spent before they did.
const WAKE_GRACE: Duration = Duration::from_secs(120);
/// A gap this long between two ticks (the slowest one runs every 30 s)
/// means the machine slept through it.
const SLEEP_GAP: Duration = Duration::from_secs(60);
/// A reconnected session that lasted this long is a good one: the next
/// drop is an outage of its own.
const SETTLED: Duration = Duration::from_secs(60);
/// How long a dead pane has to go without a key before Enter or Ctrl+D
/// acts on it: whoever was typing when the link dropped is still ending
/// their line, not answering the bar.
const QUIET_BEFORE_KEYS: Duration = Duration::from_secs(1);

/// A countdown to the next try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Wait {
    pub since: Instant,
    pub until: Instant,
}

impl Wait {
    fn starting(now: Instant, wait: Duration) -> Self {
        Self { since: now, until: now + wait }
    }

    /// Whole seconds left, never 0: a try whose turn has come but waits
    /// for another dial to finish still reads as about to start.
    pub fn seconds_left(&self, now: Instant) -> u64 {
        self.until.saturating_duration_since(now).as_millis().div_ceil(1000).max(1) as u64
    }

    /// How much of the wait is left, 0..=1.
    pub fn left(&self, now: Instant) -> f32 {
        let whole = self.until.saturating_duration_since(self.since).as_secs_f32();
        if whole <= 0.0 {
            return 0.0;
        }
        (self.until.saturating_duration_since(now).as_secs_f32() / whole).clamp(0.0, 1.0)
    }
}

/// What a pane that lost its link is doing about it. Lives on the pane
/// from the drop until a session is attached again, across every dial in
/// between.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LinkLoss {
    /// Tries made by themselves since the drop, or since the user last
    /// asked for one. Counted per PANE: two tabs on one host used to
    /// share a counter, so the first one down spent the second's tries.
    pub tries: u32,
    /// The countdown to the next try. `None` while one is running, and
    /// once nothing more will be tried without the user.
    pub wait: Option<Wait>,
    /// Why the last try failed.
    pub reason: Option<String>,
    /// The dial in flight (or about to start) is one of `tries`, not one
    /// the user asked for.
    pub automatic: bool,
    /// The grid already says this pane is being reconnected; one line per
    /// outage, not one per try.
    marked: bool,
    /// The machine woke a moment ago: until then a try that finds no
    /// network does not count.
    woke_until: Option<Instant>,
    /// The last try was such a one.
    pub waiting_for_network: bool,
}

impl LinkLoss {
    /// A link that just dropped. `limit` is how many tries it gets by
    /// itself (0 when the setting is off or the host needs a touch).
    pub fn dropped(now: Instant, limit: u32) -> Self {
        Self {
            wait: (limit > 0).then(|| Wait::starting(now, FIRST_WAIT)),
            ..Self::default()
        }
    }

    /// A link that came back after `tries` and dropped again right away: a
    /// server that takes the login and hangs up. The same outage as far
    /// as the limit goes, or it would be dialled every few seconds for
    /// ever.
    pub fn dropped_again(now: Instant, limit: u32, tries: u32) -> Self {
        Self {
            tries,
            wait: (tries < limit).then(|| Wait::starting(now, NEXT_WAIT)),
            ..Self::default()
        }
    }

    /// A dial starts. Returns whether the grid should say so.
    pub fn dialing(&mut self) -> bool {
        self.wait = None;
        if self.automatic {
            self.tries += 1;
        } else {
            // Asked for: the budget starts over, and so does the account.
            self.tries = 0;
            self.reason = None;
            self.waiting_for_network = false;
        }
        !std::mem::replace(&mut self.marked, true)
    }

    /// The dial failed. `network` is whether it never got an answer.
    pub fn failed(&mut self, now: Instant, limit: u32, reason: String, network: bool) {
        self.reason = Some(reason);
        self.waiting_for_network =
            network && limit > 0 && self.woke_until.is_some_and(|until| now < until);
        if self.waiting_for_network {
            if self.automatic {
                self.tries = self.tries.saturating_sub(1);
            }
            self.wait = Some(Wait::starting(now, FIRST_WAIT));
        } else {
            self.wait = (self.tries < limit).then(|| Wait::starting(now, NEXT_WAIT));
        }
        self.automatic = false;
    }

    /// The machine woke: whatever was given up on while it slept is worth
    /// trying again. A pane the user stopped stays stopped.
    pub fn woke(&mut self, now: Instant, limit: u32) {
        if limit == 0 || self.stopped() {
            return;
        }
        self.tries = 0;
        self.woke_until = Some(now + WAKE_GRACE);
        self.wait = Some(Wait::starting(now, FIRST_WAIT));
    }

    /// The user wants no more tries.
    pub fn stop(&mut self) {
        self.wait = None;
        self.automatic = false;
        self.waiting_for_network = false;
        self.reason = None;
        self.tries = 0;
        self.woke_until = None;
    }

    /// Nothing is being tried and nothing failed: the user stopped it, or
    /// it never tries by itself.
    fn stopped(&self) -> bool {
        self.wait.is_none() && self.reason.is_none()
    }

    /// Try at the next tick, whatever the limit says (Reconnect all).
    fn due_now(&mut self, now: Instant) {
        self.tries = 0;
        self.wait = Some(Wait { since: now, until: now });
    }
}

impl Oryxis {
    /// How many times a lost pane is dialled again by itself: the
    /// setting, and 0 where nobody starting the dial would be wrong.
    pub(crate) fn reconnect_limit(&self, pane_id: Uuid) -> u32 {
        let ov = self.vaults.cur();
        if !ov.prefs.auto_reconnect {
            return 0;
        }
        // Resolved by what the pane IS, not by its label, and only where
        // the dial is an in-place one: a cloud session is rebuilt as a
        // new tab, which would take the focus with nobody asking.
        let Some(conn) = self.pane_origin_connection(pane_id) else {
            return 0;
        };
        let in_place = conn
            .cloud_ref
            .as_ref()
            .is_none_or(|c| c.transport_pref == oryxis_core::models::cloud::TransportKind::Ssh);
        // Never one that needs a touch: a security-key host waits for a
        // click, which says somebody is there to touch it.
        if !in_place || self.host_signs_with_token(conn) {
            return 0;
        }
        ov.prefs.max_reconnect_attempts.parse().unwrap_or(5)
    }

    /// The pane's session is over: record how, and start counting down to
    /// the first try when it was the link that went.
    pub(crate) fn note_session_over(&mut self, pane_id: Uuid, verdict: PaneEndVerdict) {
        let limit = self.reconnect_limit(pane_id);
        let now = Instant::now();
        let woke = self.woke_at.filter(|at| now.saturating_duration_since(*at) < WAKE_GRACE);
        let Some(pane) = self.term_by_id_mut(pane_id) else {
            return;
        };
        pane.link_loss = (verdict == PaneEndVerdict::Disconnected).then(|| {
            // A redial that ended before it attached anything keeps the
            // account of the outage it belongs to.
            let mut loss = pane.link_loss.take().unwrap_or_else(|| {
                match pane.came_back.filter(|(_, at)| now.saturating_duration_since(*at) < SETTLED) {
                    Some((tries, _)) => LinkLoss::dropped_again(now, limit, tries),
                    None => LinkLoss::dropped(now, limit),
                }
            });
            if loss.wait.is_none() {
                loss.wait = (loss.tries < limit).then(|| Wait::starting(now, NEXT_WAIT));
            }
            loss.automatic = false;
            // The link of a machine that slept is found dead only after
            // it woke, so the grace reaches these too.
            if let Some(at) = woke {
                loss.woke_until = Some(at + WAKE_GRACE);
            }
            loss
        });
        pane.end_with(verdict, now);
    }

    /// A dial into an existing pane failed. Returns whether the bar is
    /// left counting down to another try.
    pub(crate) fn note_redial_failed(&mut self, pane_id: Uuid, reason: String, network: bool) -> bool {
        let lone = self
            .pane_tab_index(pane_id)
            .is_some_and(|i| self.tabs[i].pane_grid.panes.len() == 1);
        let limit = self.reconnect_limit(pane_id);
        let now = Instant::now();
        let Some(pane) = self.term_by_id_mut(pane_id) else {
            return false;
        };
        // A split pane that never connected was just asked for, and is
        // answered with its failure rather than with more of the same. A
        // lone one is a tab restored at launch, which does keep trying.
        let limit = if pane.link_loss.is_none() && !lone { 0 } else { limit };
        let loss = pane.link_loss.get_or_insert_with(LinkLoss::default);
        loss.failed(now, limit, reason, network);
        let again = loss.wait.is_some();
        pane.end_with(PaneEndVerdict::Disconnected, now);
        again
    }

    /// The setting was turned off: whatever is counting down stops.
    pub(crate) fn drop_reconnect_countdowns(&mut self) {
        for pane_id in self.lost_panes() {
            if let Some(loss) = self.term_by_id_mut(pane_id).and_then(|p| p.link_loss.as_mut()) {
                loss.wait = None;
            }
        }
    }

    /// Whether any pane is counting down, which is what keeps the 1 s
    /// tick mounted.
    pub(crate) fn any_reconnect_pending(&self) -> bool {
        self.tabs
            .iter()
            .flat_map(|t| t.pane_grid.panes.values())
            .any(|p| p.term().is_some_and(|t| t.link_loss.as_ref().is_some_and(|l| l.wait.is_some())))
    }

    /// Notice that the machine slept since the last tick, and give every
    /// lost pane its tries back.
    ///
    /// Read off the wall clock: on macOS and Linux the monotonic one
    /// stops with the machine, so a sleep leaves no trace on it.
    pub(crate) fn notice_wake(&mut self) {
        let wall = SystemTime::now();
        let slept = self
            .reconnect_clock
            .replace(wall)
            .and_then(|before| wall.duration_since(before).ok())
            .is_some_and(|gap| gap >= SLEEP_GAP);
        if !slept {
            return;
        }
        let now = Instant::now();
        self.woke_at = Some(now);
        self.on_each_open_vault(|app| {
            for pane_id in app.lost_panes() {
                let limit = app.reconnect_limit(pane_id);
                if let Some(loss) = app.term_by_id_mut(pane_id).and_then(|p| p.link_loss.as_mut()) {
                    loss.woke(now, limit);
                }
            }
            None::<()>
        });
    }

    /// The acting vault's panes sitting on a lost link, dials in flight
    /// left out.
    fn lost_panes(&self) -> Vec<Uuid> {
        let (here, window) = (self.vaults.current_id(), self.vaults.window_id());
        self.tabs
            .iter()
            .filter(|t| t.vault_or(window) == here)
            .flat_map(|t| t.pane_grid.panes.values())
            .filter(|p| p.term().is_some_and(|t| t.link_loss.is_some() && !t.connecting))
            .map(|p| p.id)
            .collect()
    }

    /// How many of them could come back, for "Reconnect all".
    pub(crate) fn lost_pane_count(&self) -> usize {
        self.lost_panes()
            .into_iter()
            .filter(|id| self.pane_origin_connection(*id).is_some())
            .count()
    }

    /// Dial the pane whose turn it is, if nothing else is dialling.
    ///
    /// One dial at a time for the whole app, never one per vault: the
    /// host-key / 2FA / command-proxy answers ride single staging slots
    /// (see `dispatch_tabs::launch`), and nobody is watching these.
    pub(crate) fn reconnect_tick(&mut self) -> Task<Message> {
        self.notice_wake();
        if self.dial_in_flight() {
            return Task::none();
        }
        let now = Instant::now();
        let due = self.on_each_open_vault(|app| {
            // A reconnect needs the vault's credentials.
            if app.vaults.cur().vault_ui.state != crate::state::VaultState::Unlocked {
                return None;
            }
            let mut next: Option<(Instant, Uuid)> = None;
            for id in app.lost_panes() {
                let gone = app.pane_origin_connection(id).is_none();
                let Some(loss) = app.term_by_id_mut(id).and_then(|p| p.link_loss.as_mut()) else {
                    continue;
                };
                // Its host was deleted meanwhile: there is nothing to dial.
                if gone {
                    loss.stop();
                    continue;
                }
                if let Some(wait) = loss.wait.filter(|w| w.until <= now) {
                    next = Some(next.map_or((wait.until, id), |n| n.min((wait.until, id))));
                }
            }
            next
        });
        let Some((_, pane_id)) = due.into_iter().min() else {
            return Task::none();
        };
        if let Some(loss) = self.term_by_id_mut(pane_id).and_then(|p| p.link_loss.as_mut()) {
            loss.automatic = true;
        }
        // On the pane's vault, in the window holding it, so a prompt the
        // dial raises floats where the pane is.
        Task::done(Message::ForPane(
            pane_id,
            Box::new(Message::Terminal(TerminalMessage::ReconnectPane(pane_id))),
        ))
    }

    /// Whether a dial is running anywhere: a foreground one still working
    /// or an in-place one in any tab.
    pub(crate) fn dial_in_flight(&self) -> bool {
        self.connecting.as_ref().is_some_and(|c| !c.failed)
            || self
                .tabs
                .iter()
                .flat_map(|t| t.pane_grid.panes.values())
                // Any kind of pane: a remote desktop dialling holds the
                // queue too (its prompts ride the same answer slots).
                .any(|p| p.is_dialing())
    }

    /// Bring one dead pane back, by whichever path its kind has. What the
    /// bar's button, Enter and the countdown all do.
    ///
    /// A remote pane alone in its tab goes through the tab's own
    /// reconnect, which also restores the label; anything else restarts
    /// in place.
    pub(crate) fn reconnect_pane(&mut self, pane_id: Uuid) -> Task<Message> {
        let Some(tab_idx) = self.pane_tab_index(pane_id) else {
            return Task::none();
        };
        let tab = &self.tabs[tab_idx];
        let alone = tab.pane_grid.panes.len() == 1;
        let local = matches!(tab.active().origin, PaneOrigin::Local(_));
        if alone && !local && tab.active().desktop().is_none() {
            self.update(Message::Tabs(TabsMessage::ReconnectTab(tab_idx)))
        } else {
            self.restart_pane(pane_id)
        }
    }

    /// Stop trying: the countdown is dropped, and a dial in flight with it.
    pub(crate) fn stop_reconnecting(&mut self, pane_id: Uuid) -> Task<Message> {
        let Some(tab_idx) = self.pane_tab_index(pane_id) else {
            return Task::none();
        };
        let alone = self.tabs[tab_idx].pane_grid.panes.len() == 1;
        let now = Instant::now();
        let mut ended_log = None;
        let mut rekeyed = false;
        if let Some(whole) = self.tabs[tab_idx].pane_by_id_mut(pane_id) {
            let dialing = whole.is_dialing();
            if whole.term().is_none_or(|t| t.link_loss.is_none()) {
                return Task::none();
            }
            if dialing {
                // The abort lands asynchronously: what the dial still
                // says goes to an id no pane holds, like a restart's.
                whole.close_session();
                whole.id = Uuid::new_v4();
                rekeyed = true;
            }
            if let Some(pane) = whole.term_mut() {
                if dialing {
                    pane.connecting = false;
                    ended_log = pane.session_log_id.take();
                }
                if let Some(loss) = pane.link_loss.as_mut() {
                    loss.stop();
                }
                pane.end_with(PaneEndVerdict::Disconnected, now);
            }
        }
        if rekeyed {
            self.tmux_reset_pane(&pane_id);
            if alone {
                self.mark_tab_disconnected(tab_idx);
            }
        }
        if let Some(log_id) = ended_log {
            self.end_session_log_now(log_id);
        }
        Task::none()
    }

    /// Bring back every pane of this vault whose link dropped, one dial
    /// after the other.
    pub(crate) fn reconnect_all(&mut self) -> Task<Message> {
        let now = Instant::now();
        for pane_id in self.lost_panes() {
            if self.pane_origin_connection(pane_id).is_none() {
                continue;
            }
            if let Some(loss) = self.term_by_id_mut(pane_id).and_then(|p| p.link_loss.as_mut()) {
                loss.due_now(now);
            }
        }
        self.reconnect_tick()
    }

    /// The tab-wide half of a lone pane's end: the suffix the strip, the
    /// tab jump and the host lookups read.
    pub(crate) fn mark_tab_disconnected(&mut self, tab_idx: usize) {
        let tab = &mut self.tabs[tab_idx];
        if !tab.label.ends_with(" (disconnected)") {
            tab.label.push_str(" (disconnected)");
        }
    }

    /// Enter and Ctrl+D on a pane whose session is over: bring it back,
    /// or close it. `None` when the key is not the dead pane's to take.
    ///
    /// Only a plain press after a quiet second counts. Without that, the
    /// Enter that ends the line somebody was typing when the link dropped
    /// would dial, and a held or doubled Ctrl+D would log out and take
    /// the tab with it. A tab broadcasting to panes that still live keeps
    /// both keys for them.
    pub(crate) fn dead_pane_key(
        &mut self,
        key: &iced::keyboard::Key,
        physical_key: &iced::keyboard::key::Physical,
        modifiers: iced::keyboard::Modifiers,
        repeat: bool,
    ) -> Option<Task<Message>> {
        use iced::keyboard::Key;
        use iced::keyboard::key::Named;
        let tab_idx = self.cur_active_tab()?;
        let tab = self.tabs.get(tab_idx)?;
        if tab.files_mode {
            return None;
        }
        let pane = tab.active();
        let ended_at = pane.ended_at()?;
        let pane_id = pane.id;
        if tab.keys_reach_live_siblings() {
            return None;
        }
        let ctrl_d = modifiers.control()
            && !modifiers.alt()
            && !modifiers.shift()
            && matches!(
                crate::hotkeys::chord_key(key, physical_key, &modifiers),
                Key::Character(c) if c.as_str().eq_ignore_ascii_case("d")
            );
        let enter = matches!(key, Key::Named(Named::Enter)) && modifiers.is_empty();
        if !ctrl_d && !enter {
            // A modifier on its way down is part of the next chord.
            let modifier = matches!(
                key,
                Key::Named(Named::Shift | Named::Control | Named::Alt | Named::AltGraph | Named::Super | Named::Meta)
            );
            if !modifier {
                self.dead_pane_typed = Some((pane_id, Instant::now()));
            }
            return None;
        }
        let quiet_since = match self.dead_pane_typed {
            Some((id, at)) if id == pane_id => at.max(ended_at),
            _ => ended_at,
        };
        if repeat || quiet_since.elapsed() < QUIET_BEFORE_KEYS {
            return Some(Task::none());
        }
        if ctrl_d {
            return Some(if self.tabs[tab_idx].pane_grid.panes.len() == 1 {
                self.update(Message::Tabs(TabsMessage::CloseTab(tab_idx)))
            } else {
                self.update(Message::Terminal(TerminalMessage::ClosePane(Some(pane_id))))
            });
        }
        if !self.pane_can_reconnect(tab_idx, pane_id) {
            return Some(Task::none());
        }
        Some(self.reconnect_pane(pane_id))
    }

    /// Whether there is anything to bring `pane_id` back as.
    pub(crate) fn pane_can_reconnect(&self, tab_idx: usize, pane_id: Uuid) -> bool {
        let Some(tab) = self.tabs.get(tab_idx) else {
            return false;
        };
        let Some(pane) = tab.pane_by_id(pane_id) else {
            return false;
        };
        self.pane_restartable(pane)
            // A cloud session alone in its tab has no origin to restart
            // from, but the message that opened it opens it again.
            || (tab.pane_grid.panes.len() == 1 && pane.term().is_some_and(|t| t.relaunch.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: u32 = 3;

    fn fail(loss: &mut LinkLoss, now: Instant) {
        loss.failed(now, LIMIT, "refused".into(), true);
    }

    fn auto_dial(loss: &mut LinkLoss) {
        loss.automatic = true;
        loss.dialing();
    }

    #[test]
    fn a_drop_is_tried_soon_then_every_thirty_seconds_until_the_limit() {
        let now = Instant::now();
        let mut loss = LinkLoss::dropped(now, LIMIT);
        assert_eq!(loss.wait.unwrap().until - now, FIRST_WAIT);
        for tried in 1..=LIMIT {
            auto_dial(&mut loss);
            assert_eq!(loss.tries, tried);
            assert!(loss.wait.is_none(), "counting down under a dial in flight");
            fail(&mut loss, now);
            if tried < LIMIT {
                assert_eq!(loss.wait.unwrap().until - now, NEXT_WAIT);
            }
        }
        assert!(loss.wait.is_none(), "still trying past the limit");
        assert_eq!(loss.reason.as_deref(), Some("refused"));
    }

    #[test]
    fn nothing_is_tried_with_the_setting_off() {
        let now = Instant::now();
        let mut loss = LinkLoss::dropped(now, 0);
        assert!(loss.wait.is_none());
        loss.woke(now, 0);
        assert!(loss.wait.is_none());
        loss.dialing();
        loss.failed(now, 0, "refused".into(), true);
        assert!(loss.wait.is_none());
    }

    #[test]
    fn asking_for_it_starts_the_count_over() {
        let now = Instant::now();
        let mut loss = LinkLoss::dropped(now, LIMIT);
        for _ in 0..LIMIT {
            auto_dial(&mut loss);
            fail(&mut loss, now);
        }
        loss.dialing();
        assert_eq!(loss.tries, 0);
        fail(&mut loss, now);
        assert!(loss.wait.is_some(), "a dial the user asked for left no tries");
    }

    #[test]
    fn the_grid_is_marked_once_per_outage() {
        let mut loss = LinkLoss::dropped(Instant::now(), LIMIT);
        assert!(loss.dialing());
        assert!(!loss.dialing());
    }

    #[test]
    fn waking_gives_the_tries_back_and_does_not_count_a_missing_network() {
        let now = Instant::now();
        let mut loss = LinkLoss::dropped(now, LIMIT);
        for _ in 0..LIMIT {
            auto_dial(&mut loss);
            fail(&mut loss, now);
        }
        assert!(loss.wait.is_none());
        loss.woke(now, LIMIT);
        assert!(loss.wait.is_some());
        for _ in 0..10 {
            auto_dial(&mut loss);
            fail(&mut loss, now);
            assert!(loss.waiting_for_network);
            assert_eq!(loss.tries, 0);
            assert_eq!(loss.wait.unwrap().until - now, FIRST_WAIT);
        }
        // A server that answered and said no is not a missing network.
        auto_dial(&mut loss);
        loss.failed(now, LIMIT, "auth".into(), false);
        assert!(!loss.waiting_for_network);
        assert_eq!(loss.tries, 1);
        // And the grace runs out.
        let later = now + WAKE_GRACE;
        auto_dial(&mut loss);
        fail(&mut loss, later);
        assert!(!loss.waiting_for_network);
        assert_eq!(loss.tries, 2);
    }

    #[test]
    fn a_login_that_hangs_up_right_away_still_runs_out_of_tries() {
        let now = Instant::now();
        assert!(LinkLoss::dropped_again(now, LIMIT, LIMIT).wait.is_none());
        let again = LinkLoss::dropped_again(now, LIMIT, 1);
        assert_eq!(again.wait.unwrap().until - now, NEXT_WAIT);
    }

    #[test]
    fn waking_leaves_a_stopped_pane_alone() {
        let now = Instant::now();
        let mut loss = LinkLoss::dropped(now, LIMIT);
        loss.stop();
        loss.woke(now, LIMIT);
        assert!(loss.wait.is_none());
    }

    #[test]
    fn a_countdown_never_reads_zero() {
        let now = Instant::now();
        let wait = Wait::starting(now, Duration::from_secs(5));
        assert_eq!(wait.seconds_left(now), 5);
        assert_eq!(wait.seconds_left(now + Duration::from_millis(1500)), 4);
        assert_eq!(wait.seconds_left(now + Duration::from_secs(9)), 1);
        assert!((wait.left(now) - 1.0).abs() < 0.001);
        assert_eq!(wait.left(now + Duration::from_secs(9)), 0.0);
    }
}
