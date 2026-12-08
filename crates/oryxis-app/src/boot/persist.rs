use iced::Task;

use crate::app::{Message, Oryxis};

impl Oryxis {
    /// Everything that must reach disk before this window goes away, on
    /// EVERY door that takes it away: the close verb (a real close and
    /// hide-to-tray both), the tray's Quit, the update restart and the
    /// renderer relaunch. ONE list, because four doors each carrying
    /// their own copy is how three of them drifted: the tray's Quit and
    /// both restart paths persisted the geometry and nothing else, so
    /// the tail of every recorded session and a half-typed host-editor
    /// form died with the process. Only the close verb was complete,
    /// and it is the one door close-to-tray takes away.
    ///
    /// Synchronous on purpose. The renderer relaunch exits through
    /// `std::process::exit`, which can neither await a `Task` nor run a
    /// destructor, so anything that only works as a task is a step that
    /// door cannot take (see `drain_plugins_before_exit`).
    pub(crate) fn persist_before_exit(&mut self) {
        // Buffered session-log output, trailing partial lines included:
        // the recording is going away with the pane, so there is no
        // later flush to carry the remainder.
        self.flush_session_logs_final();
        // The mirror writes just queued, and any still in flight: the
        // thread they run on dies with the process, and `process::exit`
        // gives it no chance to finish on its own.
        self.mirror_writer_drain(std::time::Duration::from_secs(3));
        // A host-editor auto-save still inside its debounce window must
        // not die with the process. Interrupted: the window going away
        // concluded nothing about a half-typed Parent Group name, so it
        // must not become a vault group.
        self.editor_flush_interrupted();
        // Remember size + maximized/fullscreen for the next launch (also
        // on hide-to-tray: a later tray Quit exits without passing
        // through the close path again).
        self.persist_window_geometry();
        // The strip, unconditionally rather than through the signature
        // gate: what that gate cannot see is a rename or a change of
        // which pane a split has focused, and this is the last chance to
        // record either (issue #206).
        self.persist_open_tabs();
        // The login staged in the OS store for a desktop client: its
        // reaper dies with the process, and the next launch may be days
        // away (issue #251). The client keeps what it already read.
        crate::remote_desktop::sweep_stale_credentials();
        // A sudo question from `oryxis-mcp` nobody can see any more.
        self.mcp_sudo_on_exit();
    }

    /// Gracefully drain the plugin subprocesses (flush logs / close SDK
    /// clients on stdin EOF) so they aren't hard-killed with the app.
    /// Providers drain in parallel and the whole thing is time-bounded,
    /// so a wedged plugin can't hold the app open. The caller chains its
    /// own exit verb onto the returned task (`window::close` for the
    /// close and update doors, `iced::exit()` for the tray's Quit).
    ///
    /// Three doors of the four; the renderer relaunch is the exception
    /// and cannot be fixed by calling this. It leaves through
    /// `std::process::exit`, so there is no runtime left to await the
    /// drain, and blocking the UI thread on it would stall the frame
    /// that is about to spawn the replacement process. The subprocesses
    /// still see their stdin close when the parent goes, which is the
    /// same EOF this asks for, minus the wait.
    pub(crate) fn drain_plugins_before_exit(&self) -> Task<Message> {
        // Every real exit comes through here (not a hide to the tray): this
        // instance stops saying it listens for sudo approvals, so a server
        // asking now hears that no Oryxis runs instead of waiting.
        if let Some(dir) = oryxis_vault::mcp_consent::consent_dir() {
            oryxis_vault::mcp_consent::remove_listener(&dir, std::process::id());
        }
        let providers: Vec<std::sync::Arc<crate::plugins::PluginProvider>> =
            self.plugin_providers.values().cloned().collect();
        Task::perform(
            async move {
                let drain = futures_util::future::join_all(
                    providers.iter().map(|p| p.shutdown()),
                );
                let _ = tokio::time::timeout(
                    std::time::Duration::from_millis(2000),
                    drain,
                )
                .await;
            },
            |_: ()| Message::NoOp,
        )
    }

    /// Best-effort persist a key/value pair to the vault. Logs failures
    /// instead of bubbling them up so a flaky disk doesn't take the
    /// whole settings panel down, the worst case is the user has to
    /// re-type on next boot.
    ///
    /// A device key (`oryxis_vault::device`) needs no vault: with none
    /// open (the open-failed screen) it still reaches the device store,
    /// so a language picked there is the one the next start shows.
    pub(crate) fn persist_setting(&self, key: &str, value: &str) {
        let result = match &self.vaults.cur().store {
            Some(vault) => vault.set_setting(key, value).map_err(|e| e.to_string()),
            None => match oryxis_vault::device::installed() {
                Some(device) if oryxis_vault::device::is_device_key(key) => {
                    device.set(key, value).map_err(|e| e.to_string())
                }
                _ => Ok(()),
            },
        };
        if let Err(e) = result {
            tracing::warn!("failed to persist setting {key}: {e}");
        }
    }

    /// Persist the window geometry (last windowed size + outer position +
    /// the maximized / fullscreen flags) so the next launch reopens the
    /// window exactly as the user left it, on the same monitor. Every
    /// exit path reaches it through `persist_before_exit` above; it is
    /// also called on its own on the maximize / fullscreen toggles and
    /// on focus loss, as a crash-safe checkpoint. Plaintext settings
    /// rows, so this works while the vault is locked.
    pub(crate) fn persist_window_geometry(&self) {
        // The geometry that is remembered is the main window's. An
        // extra window is opened where the tab was dropped and is not
        // restored.
        if self.window_ctx.is_some() {
            return;
        }
        let w = self.window_windowed_size.width.round() as u32;
        let h = self.window_windowed_size.height.round() as u32;
        self.persist_setting("window_width", &w.to_string());
        self.persist_setting("window_height", &h.to_string());
        // No Moved event ever fired (fresh session on Wayland, or the
        // window was never dragged after a restore): keep whatever the
        // previous run stored rather than overwriting it with nothing.
        if let Some(pos) = self.window_windowed_pos {
            let x = pos.x.round() as i32;
            let y = pos.y.round() as i32;
            self.persist_setting("window_pos_x", &x.to_string());
            self.persist_setting("window_pos_y", &y.to_string());
        }
        self.persist_setting(
            "window_maximized",
            if self.cur_maximized() { "true" } else { "false" },
        );
        self.persist_setting(
            "window_fullscreen",
            if self.cur_fullscreen() { "true" } else { "false" },
        );
        self.persist_setting(
            "window_fullscreen_immersive",
            if self.cur_immersive() { "true" } else { "false" },
        );
    }

    /// Persist the current column template (visibility + order + widths) so
    /// new panes/tabs inherit it across restarts.
    pub(crate) fn persist_sftp_columns(&self) {
        self.persist_setting("sftp_columns", &self.sftp_chrome.columns_template.visibility_storage());
        self.persist_setting("sftp_col_order", &self.sftp_chrome.columns_template.order_storage());
        self.persist_setting("sftp_col_widths", &self.sftp_chrome.columns_template.width_storage());
    }

    /// Snapshot the currently-pinned tabs (those with a reopenable spec) to
    /// the `pinned_tabs` setting so they reappear, dormant, next launch.
    /// Cloud / ephemeral pinned tabs have no spec and are skipped.
    pub(crate) fn persist_pinned_tabs(&mut self) {
        self.for_each_open_vault(Self::persist_pinned_tabs_here);
    }

    /// [`Self::persist_pinned_tabs`] for the vault `update` works on: its
    /// own tabs into its own `pinned_tabs` row.
    fn persist_pinned_tabs_here(&self, _in_front: bool) {
        // De-duplicate by pin identity: a dormant placeholder and its
        // freshly-reopened live tab can briefly coexist (or a missed
        // replacement can leave both around), and persisting both
        // turns into duplicate chips on the next boot.
        let mut seen = std::collections::HashSet::new();
        // Persist in `tab_order` (the drag-reorderable display order) so the
        // restored pinned sequence matches what the user arranged, across both
        // terminal and SFTP tabs.
        let mut specs: Vec<crate::state::PinnedTabSpec> = Vec::new();
        // Every window's tabs of this vault: the next launch has one
        // window, and a tab that was in an extra one comes back in it.
        for r in &self.vault_strip_refs() {
            let spec = match r {
                crate::state::TabRef::Terminal(id) => self
                    .tabs
                    .iter()
                    .find(|t| t._id == *id)
                    .filter(|t| t.pinned)
                    .and_then(|t| t.pin_spec()),
                crate::state::TabRef::Sftp(id) => self
                    .sftp_tabs
                    .iter()
                    .position(|t| t.id == *id)
                    .filter(|&i| self.sftp_tabs[i].pinned)
                    .and_then(|i| self.sftp_pin_spec(i)),
                // Transient by design (issue #120): a restart should open
                // on real work, not on the settings screen.
                crate::state::TabRef::Panel(_) => None,
            };
            if let Some(spec) = spec
                && seen.insert(spec.dedupe_key())
            {
                specs.push(spec);
            }
        }
        let json = serde_json::to_string(&specs).unwrap_or_else(|_| "[]".into());
        self.persist_setting("pinned_tabs", &json);
    }

    /// Snapshot the tabs that are merely OPEN into the `open_tabs`
    /// setting, so the next launch can put the strip back (issue #206).
    ///
    /// What it may hold is exactly what a pin may hold, and for the same
    /// reason: this row lives in `settings`, which is read WITHOUT
    /// unlocking the vault, so a saved host is a uuid and the label the
    /// user gave it, and an ad-hoc quick-connect target, being a
    /// `user@host` its owner deliberately chose not to save, is not
    /// written down at all. `pin_spec` already draws that line, so the
    /// snapshot is its answer rather than a second opinion.
    ///
    /// Pinned tabs are skipped because `pinned_tabs` restores them
    /// already, and a tab in both lists would come back twice. Panels
    /// are skipped for the reason they are skipped there: a restart
    /// opens on real work, not on the settings screen.
    ///
    /// Nothing is written while the setting is off, and the toggle
    /// clears the row on its way out, so a user who never asked for this
    /// has no list of their hosts sitting next to a locked vault.
    pub(crate) fn persist_open_tabs(&mut self) {
        self.for_each_open_vault(Self::persist_open_tabs_here);
    }

    /// [`Self::persist_open_tabs`] for the vault `update` works on: its
    /// own tabs into its own `open_tabs` row, under its own preference.
    /// `in_front`: the vault is the one of the window in the fields, so
    /// the chip in front is one of its own.
    fn persist_open_tabs_here(&self, in_front: bool) {
        if !self.vaults.cur().prefs.restore_tabs_on_launch {
            return;
        }
        let mut specs: Vec<crate::state::PinnedTabSpec> = Vec::new();
        // Every window's tabs of this vault: the next launch has one
        // window, and a tab that was in an extra one comes back in it.
        for r in &self.vault_strip_refs() {
            let spec = match r {
                crate::state::TabRef::Terminal(id) => self
                    .tabs
                    .iter()
                    .find(|t| t._id == *id)
                    .filter(|t| !t.pinned)
                    .and_then(|t| t.pin_spec()),
                crate::state::TabRef::Sftp(id) => self
                    .sftp_tabs
                    .iter()
                    .position(|t| t.id == *id)
                    .filter(|&i| !self.sftp_tabs[i].pinned)
                    .and_then(|i| self.sftp_pin_spec(i)),
                crate::state::TabRef::Panel(_) => None,
            };
            if let Some(spec) = spec {
                specs.push(spec);
            }
        }
        let json = serde_json::to_string(&specs).unwrap_or_else(|_| "[]".into());
        self.persist_setting("open_tabs", &json);
        // The chip to land on, only while the user asked to land there
        // (issue #229): the row is cleared when either preference goes
        // off, so an absent write here is what keeps it cleared. The chip
        // in front is the window's in the fields; a vault written from
        // another vault's window keeps the row it had.
        if self.vaults.cur().prefs.restore_last_active_tab && in_front {
            let active = self
                .active_strip_ref()
                .and_then(|a| serde_json::to_string(&a).ok())
                .unwrap_or_default();
            self.persist_setting("open_tabs_active", &active);
        }
    }

    /// The chip on screen, named the way `open_tabs_active` names one
    /// (issue #229): a terminal or SFTP tab that has a spec, keyed and
    /// counted in strip order. `None` on Hosts and the other vault
    /// views, and on a tab nothing can restore (a quick connect, an SSM
    /// session): landing there means landing on Hosts, which is what a
    /// strip with no active chip already does. A PANEL tab (Settings,
    /// the network tools) answers with the most recent real chip
    /// instead: a panel is a chip in the strip that boot never brings
    /// back, so the user parked on it has not left the strip the way
    /// Home leaves it, and the tab they came from is the honest answer
    /// to "where were you".
    pub(crate) fn active_strip_ref(&self) -> Option<crate::state::ActiveTabRef> {
        let target = self.active_strip_target()?;
        let key = self.strip_ref_key(&target)?;
        let mut nth = 0;
        for r in &self.tab_order {
            if *r == target {
                return Some(crate::state::ActiveTabRef { key, nth });
            }
            if self.strip_ref_key(r).as_deref() == Some(key.as_str()) {
                nth += 1;
            }
        }
        None
    }

    /// The strip entry [`Self::active_strip_ref`] describes, before it is
    /// named: cheap (no spec is built), which is what lets the
    /// per-update signature hash it instead of the full reference.
    fn active_strip_target(&self) -> Option<crate::state::TabRef> {
        let target = match self.cur_view() {
            crate::state::View::Terminal => {
                crate::state::TabRef::Terminal(self.tabs.get(self.cur_active_tab()?)?._id)
            }
            crate::state::View::Sftp => {
                crate::state::TabRef::Sftp(self.sftp_tabs.get(self.active_sftp?)?.id)
            }
            view if crate::state::PanelKind::for_view(view).is_some() => *self
                .tab_mru
                .iter()
                .find(|r| !matches!(r, crate::state::TabRef::Panel(_)))?,
            _ => return None,
        };
        Some(target)
    }

    /// The spec key a strip entry restores under, if it restores at
    /// all: what `persist_open_tabs` and the pin snapshot write, read
    /// back off the live tab, so a live tab and its dormant twin count
    /// the same.
    fn strip_ref_key(&self, r: &crate::state::TabRef) -> Option<String> {
        match r {
            crate::state::TabRef::Terminal(id) => self
                .tabs
                .iter()
                .find(|t| t._id == *id)
                .and_then(|t| t.pin_spec())
                .map(|s| s.dedupe_key()),
            crate::state::TabRef::Sftp(id) => self
                .sftp_tabs
                .iter()
                .position(|t| t.id == *id)
                .and_then(|i| self.sftp_pin_spec(i))
                .map(|s| s.dedupe_key()),
            crate::state::TabRef::Panel(_) => None,
        }
    }

    /// The strip entry an `open_tabs_active` row names in the strip as
    /// restored: the `nth` chip whose spec key matches. `None` once the
    /// chip it named is gone (its host deleted, its list cleared).
    fn resolve_strip_ref(
        &self,
        active: &crate::state::ActiveTabRef,
    ) -> Option<crate::state::TabRef> {
        self.tab_order
            .iter()
            .filter(|r| self.strip_ref_key(r).as_deref() == Some(active.key.as_str()))
            .nth(active.nth)
            .copied()
    }

    /// Take the snapshot again when the strip has actually changed.
    ///
    /// Called after every `update` (next to `reconcile_tab_order`), so
    /// the signature is what keeps it from being a disk write per
    /// message: the same shape `refresh_jumplist` uses for the same
    /// reason. It covers every path that opens or closes a tab, present
    /// and future, instead of a call at each of the eight sites that
    /// push one, which is the arrangement `persist_pinned_tabs` has and
    /// the reason a ninth site would silently not persist.
    ///
    /// The strip's identity is chip ids plus their pinned flags: order,
    /// membership and which of the two lists a tab belongs to. It
    /// deliberately does NOT cover labels (an auto-titled tab would
    /// write to disk on every prompt) nor which pane of a split has
    /// focus, both of which the snapshot does read. `persist_before_exit`
    /// takes an unconditional one for exactly that reason. The active
    /// chip joins it only while the user asked to land there (issue
    /// #229): a tab switch is a gesture, not a prompt, so a write per
    /// switch is the right price, and it is what lets a headless test
    /// see the landing at all (the harness restart skips the exit
    /// snapshot).
    pub(crate) fn persist_open_tabs_if_changed(&mut self) {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        if !self.vaults.all().any(|v| v.prefs.restore_tabs_on_launch) {
            return;
        }
        // One pass over each list, not a search per strip entry: this
        // runs after EVERY update, output batches included, so it must
        // stay linear in the number of tabs.
        let pinned_ids: std::collections::HashSet<uuid::Uuid> = self
            .tabs
            .iter()
            .filter(|t| t.pinned)
            .map(|t| t._id)
            .chain(self.sftp_tabs.iter().filter(|t| t.pinned).map(|t| t.id))
            .collect();
        let mut h = DefaultHasher::new();
        for r in &self.all_strip_refs() {
            r.strip_id().hash(&mut h);
            let pinned = match r {
                crate::state::TabRef::Terminal(id) | crate::state::TabRef::Sftp(id) => {
                    pinned_ids.contains(id)
                }
                crate::state::TabRef::Panel(_) => false,
            };
            pinned.hash(&mut h);
        }
        // The active chip by identity, not by its spec key and ordinal:
        // the strip itself is already in the hash, so which entry is
        // active is all that can still move the reference, and naming
        // it builds no spec. The key is computed on the write only.
        if self.vaults.cur().prefs.restore_last_active_tab {
            self.active_strip_target().map(|r| r.strip_id()).hash(&mut h);
        }
        let signature = h.finish();
        if signature == self.open_tabs_signature {
            return;
        }
        self.open_tabs_signature = signature;
        self.persist_open_tabs();
    }

    /// Every strip entry of every window (shown or parked) whose tab
    /// belongs to the vault `update` works on. A tab not claimed yet is
    /// the current vault's (it is claimed by this update's reconcile).
    pub(crate) fn vault_strip_refs(&self) -> Vec<crate::state::TabRef> {
        let vault = self.vaults.current_id();
        self.all_strip_refs()
            .into_iter()
            .filter(|r| match r {
                crate::state::TabRef::Terminal(id) | crate::state::TabRef::Sftp(id) => {
                    self.vault_of_tab(*id).is_none_or(|v| v == vault)
                }
                crate::state::TabRef::Panel(_) => false,
            })
            .collect()
    }

    /// Run `f` once for every open vault, each time with that vault as
    /// the one `update` works on (the window in the fields stays). The
    /// flag says whether it is that window's own vault.
    pub(crate) fn for_each_open_vault(&mut self, f: impl Fn(&Self, bool)) {
        let current = self.vaults.current_id();
        f(self, true);
        for id in self.vaults.ids().filter(|id| *id != current).collect::<Vec<_>>() {
            let previous = self.vaults.act_on(id);
            f(self, false);
            self.vaults.act_back(previous);
        }
    }

    /// [`Self::for_each_open_vault`] for a pass that changes the app:
    /// `f` runs once per open vault, acting on it, and what each run
    /// answers is collected.
    pub(crate) fn on_each_open_vault<T>(&mut self, mut f: impl FnMut(&mut Self) -> Option<T>) -> Vec<T> {
        let current = self.vaults.current_id();
        let mut out: Vec<T> = f(self).into_iter().collect();
        for id in self.vaults.ids().filter(|id| *id != current).collect::<Vec<_>>() {
            let previous = self.vaults.act_on(id);
            out.extend(f(self));
            self.vaults.act_back(previous);
        }
        out
    }

    /// Run `f` with vault `vault` as the one `update` works on and keep
    /// the work it starts on that vault: the update's own tagging would
    /// give its follow-ups the vault acting when the update ENDS.
    pub(crate) fn task_on_vault(
        &mut self,
        vault: uuid::Uuid,
        f: impl FnOnce(&mut Self) -> Task<Message>,
    ) -> Task<Message> {
        let previous = self.vaults.act_on(vault);
        let task = f(self).map(move |m| m.on_vault(vault));
        self.vaults.act_back(previous);
        task
    }

    /// Recreate last session's non-pinned tabs as dormant placeholders,
    /// once per process (issue #206), and decide what the launch owes
    /// them beyond that (issue #229).
    ///
    /// They come back DORMANT: a restored chip is the same placeholder
    /// a pin restores as, and by default it connects when it is
    /// selected. "Connect at launch" is the other answer, and the
    /// reason it can exist without eleven host-key prompts at once is
    /// that it does not dial here: it QUEUES, in strip order, for
    /// `advance_launch_dials` to drain one dial at a time. It is still
    /// opt-in, because a strip that refills itself is a change to what
    /// launching the app means.
    pub(crate) fn restore_open_tabs_dormant(&mut self) {
        // Set before the setting is consulted, not after: turning the
        // preference on mid-session must not make the next re-run of
        // `load_data_from_vault` (a connection save, a sync round)
        // paste the previous session's strip over the current one.
        if std::mem::replace(&mut self.vaults.cur_mut().open_tabs_restored, true) {
            return;
        }
        if !self.vaults.cur().prefs.restore_tabs_on_launch {
            return;
        }
        let json = self
            .vaults.cur().store
            .as_ref()
            .and_then(|v| v.get_setting("open_tabs").ok().flatten());
        // Read before the list is walked: the pins are already in the
        // strip, so a landing on one of them resolves even when the
        // list itself is empty.
        let active: Option<crate::state::ActiveTabRef> = self
            .vaults.cur().prefs
            .restore_last_active_tab
            .then_some(self.vaults.cur().store.as_ref())
            .flatten()
            .and_then(|v| v.get_setting("open_tabs_active").ok().flatten())
            .and_then(|s| serde_json::from_str(&s).ok());
        let specs: Vec<crate::state::PinnedTabSpec> = json
            .as_deref()
            .map(|j| serde_json::from_str(j).unwrap_or_default())
            .unwrap_or_default();
        // No deduplication against the pins, on purpose. The writer
        // (`persist_open_tabs`) skips pinned tabs, so an entry here that
        // names the same host as a pin can only be a SECOND, unpinned tab
        // on it, which is legitimate and was open. Dropping it brought
        // back one chip fewer than the strip had, every time.
        for spec in specs {
            let label = spec.label().to_string();
            if matches!(spec, crate::state::PinnedTabSpec::Sftp { .. }) {
                let tab = crate::state::SftpTab::new_dormant(label, spec);
                self.tab_order.push(crate::state::TabRef::Sftp(tab.id));
                self.sftp_tabs.push(tab);
            } else {
                let queued = self.launch_dials_wanted() && self.has_in_place_dial(&spec);
                let tab = crate::state::TerminalTab::new_dormant(
                    label,
                    spec,
                    if queued {
                        "restored_tab_queued_hint"
                    } else {
                        "restored_tab_dormant_hint"
                    },
                );
                self.tab_order.push(crate::state::TabRef::Terminal(tab._id));
                self.tabs.push(tab);
            }
        }
        // Like the pins above, the chips sit in the strip and the app
        // opens on Hosts unless the user asked otherwise: restoring
        // what was open is not the same promise as resuming where they
        // left off, so both halves of that (the dial, the landing) are
        // their own preference (issue #229).
        //
        // The queue walks the STRIP, pins included: a pin is a restored
        // tab too, and a strip that came back half live would read as
        // half broken. Only what has an in-place dial is queued (a
        // saved host, a local shell); an SFTP tab re-mounts on focus
        // and a cloud tab spawns through a plugin into a tab of its
        // own, so both keep connecting when selected, and the setting's
        // description says so.
        if self.launch_dials_wanted() {
            self.vaults.cur_mut().launch_dials = self
                .tab_order
                .iter()
                .filter_map(|r| match r {
                    crate::state::TabRef::Terminal(id) => Some(*id),
                    _ => None,
                })
                .filter(|id| {
                    self.tabs.iter().any(|t| {
                        t._id == *id
                            && t.pending_reopen.as_ref().is_some_and(|s| self.has_in_place_dial(s))
                    })
                })
                .collect();
        }
        self.vaults.cur_mut().launch_landing = active.as_ref().and_then(|a| self.resolve_strip_ref(a));
    }

    /// Whether the restore owes its tabs a dial (issue #229): the
    /// restore is on AND the user picked "at launch". Read at restore
    /// time only; a pick changed mid-session applies to the next launch,
    /// like the restore toggle itself.
    fn launch_dials_wanted(&self) -> bool {
        self.vaults.cur().prefs.restore_tabs_on_launch
            && self.vaults.cur().prefs.restore_tabs_connect == "launch"
    }

    /// Recreate pinned tabs as dormant placeholders at boot. They show in the
    /// strip with their saved label but hold no live session; selecting one
    /// the first time reopens it (see `reopen_dormant_tab`). Called once data
    /// is loaded so the reopen path can resolve host ids.
    pub(crate) fn restore_pinned_tabs_dormant(&mut self) {
        let json = self
            .vaults.cur().store
            .as_ref()
            .and_then(|v| v.get_setting("pinned_tabs").ok().flatten());
        let Some(json) = json else { return };
        let specs: Vec<crate::state::PinnedTabSpec> =
            serde_json::from_str(&json).unwrap_or_default();
        if specs.is_empty() {
            return;
        }
        // Heal any duplicates an older version persisted: one chip
        // per pin identity.
        let mut seen = std::collections::HashSet::new();
        // Pre-seed with pinned tabs already in the strip so a *re-run* of
        // `load_data_from_vault` (it fires on connection save, vault reload,
        // sync, ...) doesn't recreate dormant duplicates of live/dormant tabs
        // that already exist.
        for t in self.tabs.iter().filter(|t| t.pinned) {
            if let Some(s) = t.pin_spec() {
                seen.insert(s.dedupe_key());
            }
        }
        let existing_sftp_keys: Vec<String> = (0..self.sftp_tabs.len())
            .filter(|&i| self.sftp_tabs[i].pinned)
            .filter_map(|i| self.sftp_pin_spec(i).map(|s| s.dedupe_key()))
            .collect();
        seen.extend(existing_sftp_keys);
        for spec in specs {
            if !seen.insert(spec.dedupe_key()) {
                continue;
            }
            let label = spec.label().to_string();
            if matches!(spec, crate::state::PinnedTabSpec::Sftp { .. }) {
                // SFTP pinned tabs restore into `sftp_tabs` as dormant chips;
                // they re-mount their panes on first focus (see SelectSftpTab).
                let mut tab = crate::state::SftpTab::new_dormant(label, spec);
                tab.pinned = true;
                // Seed `tab_order` in the persisted (interleaved terminal+SFTP)
                // order so the restored strip matches what was saved, instead of
                // reconcile grouping all terminals before all SFTP tabs.
                self.tab_order.push(crate::state::TabRef::Sftp(tab.id));
                self.sftp_tabs.push(tab);
            } else {
                // The queue is seeded once, on the FIRST restore of the
                // process; a pin recreated by a later re-run is not in
                // it and connects on select like it always did.
                let hint = if !self.vaults.cur().open_tabs_restored
                    && self.launch_dials_wanted()
                    && self.has_in_place_dial(&spec)
                {
                    "restored_tab_queued_hint"
                } else {
                    "pinned_tab_dormant_hint"
                };
                let tab = crate::state::TerminalTab::new_dormant_pinned(label, spec, hint);
                self.tab_order.push(crate::state::TabRef::Terminal(tab._id));
                self.tabs.push(tab);
            }
        }
        // The tabs sit dormant in the strip; the app still boots to its
        // default view (Hosts). We deliberately do not focus a pinned tab or
        // switch to the terminal: opening always lands on Hosts, and a
        // dormant tab only connects on an explicit select.
    }
}

impl Oryxis {
    /// [`spec_has_in_place_dial`], plus the one thing the spec cannot
    /// say: a saved host edited into a remote desktop since the snapshot
    /// is refused by `dial_dormant_in_place`, so its chip must not
    /// promise a dial either.
    fn has_in_place_dial(&self, spec: &crate::state::PinnedTabSpec) -> bool {
        if let crate::state::PinnedTabSpec::Host { id, .. } = spec
            && self.vaults.cur().connections.iter().any(|c| {
                c.id == *id
                    && (c.protocol
                        == oryxis_core::models::connection::ConnectionProtocol::RemoteDesktop
                        // A launch dial is one nobody started, so it may not
                        // ask for a touch: a security-key host connects when
                        // its chip is selected, and its hint says so.
                        || self.host_signs_with_token(c))
            })
        {
            return false;
        }
        spec_has_in_place_dial(spec)
    }
}

/// Whether a restored spec is one the "connect at launch" queue dials
/// (a saved host, a local shell). The queue and the hint a chip shows
/// both ask this, so a cloud or SFTP chip, which keeps connecting on
/// select, never promises a dial that is not coming.
fn spec_has_in_place_dial(spec: &crate::state::PinnedTabSpec) -> bool {
    matches!(
        spec,
        crate::state::PinnedTabSpec::Host { .. } | crate::state::PinnedTabSpec::LocalShell { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::spec_has_in_place_dial;
    use crate::state::{PinnedTabSpec, SftpPaneSpec};

    #[test]
    fn only_hosts_and_local_shells_are_dialled_at_launch() {
        let id = uuid::Uuid::new_v4();
        assert!(spec_has_in_place_dial(&PinnedTabSpec::Host { id, label: "h".into() }));
        assert!(spec_has_in_place_dial(&PinnedTabSpec::LocalShell {
            program: "bash".into(),
            args: vec![],
            label: "sh".into(),
        }));
        // These keep connecting on select, so their chips must not wear
        // the "connecting at launch" hint.
        assert!(!spec_has_in_place_dial(&PinnedTabSpec::KubectlExec {
            group_id: id,
            namespace: "ns".into(),
            pod: "p".into(),
            container: "c".into(),
            label: "k".into(),
        }));
        assert!(!spec_has_in_place_dial(&PinnedTabSpec::Sftp {
            left: SftpPaneSpec::Local,
            right: SftpPaneSpec::Remote(id),
            label: "s".into(),
        }));
    }
}
