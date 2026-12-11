//! Embedded remote desktop panes (EMBEDDED_RDP_PLAN.md): the session's
//! news and end, and the harness's door to one. The session itself runs
//! on a thread of its own (`oryxis_rdp::start`); what reaches the app is
//! `ForPane` messages about the pane it draws into.

use iced::Task;
use uuid::Uuid;

use crate::app::{Message, Oryxis};
#[cfg(feature = "harness")]
use crate::app::RemoteDesktopMessage;
use crate::state::RemoteDesktopStatus;

mod certificate;
mod dial;
mod gateway;
mod pointer;
pub(crate) mod power;
mod transport;
mod vnc;

pub(crate) use dial::request_size;

/// Set by every clipboard write of the app (`write_clipboard_text`), taken
/// by `remote_desktop_clipboard_sync`: the desktop in front gets the new
/// text even though the keyboard never left it.
static APP_WROTE_CLIPBOARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The app wrote the system clipboard (see [`APP_WROTE_CLIPBOARD`]).
pub(crate) fn note_app_clipboard_write() {
    APP_WROTE_CLIPBOARD.store(true, std::sync::atomic::Ordering::Release);
}

/// X's Delete keysym: what Ctrl+Alt+End sends, as mstsc does.
const XK_DELETE: u32 = 0xffff;

/// Ctrl+Alt+End (the navigation End, no Shift nor Windows key): sent to a
/// desktop as Ctrl+Alt+Del, mstsc's convention, since this machine's own
/// Ctrl+Alt+Del never reaches the app.
fn ctrl_alt_end(physical_key: &iced::keyboard::key::Physical, modifiers: &iced::keyboard::Modifiers) -> bool {
    matches!(physical_key, iced::keyboard::key::Physical::Code(iced::keyboard::key::Code::End))
        && modifiers.control()
        && modifiers.alt()
        && !modifiers.shift()
        && !modifiers.logo()
}


impl Oryxis {
    /// The messages that report a harness session's news and end, each
    /// about `pane_id` on its generation `seq`, so they run in the window
    /// that shows the pane's tab. (A host's dial forwards its own.)
    #[cfg(feature = "harness")]
    fn embedded_desktop_tasks(
        pane_id: Uuid,
        seq: u64,
        events: tokio::sync::mpsc::UnboundedReceiver<oryxis_rdp::RdpEvent>,
        finished: std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<oryxis_rdp::SessionEnd, oryxis_rdp::RdpError>> + Send>,
        >,
    ) -> Task<Message> {
        let news = Task::stream(tokio_stream::wrappers::UnboundedReceiverStream::new(events)).map(move |event| {
            Message::ForPane(
                pane_id,
                Box::new(Message::RemoteDesktop(RemoteDesktopMessage::EmbeddedDesktopEvent(pane_id, seq, event))),
            )
        });
        let end = Task::perform(finished, move |ended| {
            Message::ForPane(
                pane_id,
                Box::new(Message::RemoteDesktop(RemoteDesktopMessage::EmbeddedDesktopEnded(
                    pane_id,
                    seq,
                    dial::end_of(ended),
                ))),
            )
        });
        Task::batch([news, end])
    }

    pub(crate) fn embedded_desktop_event(&mut self, pane_id: Uuid, seq: u64, event: oryxis_rdp::RdpEvent) -> Task<Message> {
        // The pane's vault acts (a `ForPane` message): its bell setting.
        let bell_mode = self.vaults.cur().prefs.bell_mode;
        let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut()) else {
            return Task::none();
        };
        if desktop.seq != seq {
            return Task::none();
        }
        match event {
            oryxis_rdp::RdpEvent::Connected { width, height } => {
                desktop.status = RemoteDesktopStatus::Connected { width, height };
                // A new connection says again what its pointer takes.
                desktop.relative_pointer = false;
                // Up: the password typed for it is not kept any longer.
                desktop.forget_typed_passwords();
                // The desktop can read and change a folder of this
                // machine: said once per dial, whether or not the status
                // bar is shown.
                if let Some(name) = desktop.shared_folder.clone().filter(|_| !desktop.folder_announced) {
                    desktop.folder_announced = true;
                    let said = crate::i18n::t("remote_desktop_folder_shared").replace("{name}", &name);
                    return self.show_toast_secs(said, 6);
                }
            }
            oryxis_rdp::RdpEvent::SharedFolderUnavailable(reason) => {
                desktop.shared_folder = None;
                let said = format!("{}: {reason}", crate::i18n::t("remote_desktop_folder_unavailable"));
                return self.show_toast_secs(said, 8);
            }
            // The surface changed: the update this message is ends in a
            // redraw, which is all a change needs.
            oryxis_rdp::RdpEvent::Changed => {}
            oryxis_rdp::RdpEvent::LoggedOn => tracing::debug!(%pane_id, "rdp: logged on"),
            oryxis_rdp::RdpEvent::Reconnecting { attempt, of } => {
                desktop.status = RemoteDesktopStatus::Reconnecting { attempt, of };
                // The session that comes back is a new connection: the
                // next key it gets brings the lock keys along first, as
                // when the keyboard comes back to it.
                if self.rdp_keys_to == Some(pane_id) {
                    self.rdp_keys_to = None;
                }
            }
            // The desktop copied text: this machine's clipboard takes it,
            // through the runtime like every clipboard write.
            oryxis_rdp::RdpEvent::RemoteClipboard(text) => {
                if desktop.clipboard {
                    return crate::dispatch_global::write_clipboard_text(text);
                }
            }
            oryxis_rdp::RdpEvent::PowerControl => desktop.power = true,
            // Movement or positions: a click holds the pointer for the
            // former; the hold is let go by the housekeeping otherwise.
            oryxis_rdp::RdpEvent::RelativePointer(relative) => {
                tracing::info!(%pane_id, relative, "remote desktop: the machine's pointer");
                desktop.relative_pointer = relative;
            }
            oryxis_rdp::RdpEvent::Redirected { host, port } => {
                tracing::info!(%pane_id, %host, port, "vnc: the server sent the session elsewhere");
            }
            oryxis_rdp::RdpEvent::PowerRefused => {
                return self.show_toast_secs(crate::i18n::t("remote_desktop_power_refused").to_string(), 6);
            }
            // The desktop's bell does what the terminal's does.
            oryxis_rdp::RdpEvent::Bell => match bell_mode {
                crate::util::BellMode::Off => {}
                crate::util::BellMode::Beep => crate::util::play_system_beep(),
                crate::util::BellMode::Flash => {
                    desktop.bell_flash = true;
                    return Task::perform(tokio::time::sleep(std::time::Duration::from_millis(120)), move |_| {
                        Message::Terminal(crate::app::TerminalMessage::TerminalBellFlashEnd(pane_id))
                    });
                }
            },
        }
        Task::none()
    }

    /// This machine's clipboard text, read for a desktop about to get the
    /// keyboard: handed to its session, which announces it unless the
    /// server has it already.
    pub(crate) fn embedded_desktop_clipboard(&mut self, pane_id: Uuid, seq: u64, text: Option<String>) {
        let Some(desktop) = self.pane_by_id(pane_id).and_then(|p| p.desktop()) else {
            return;
        };
        if desktop.seq != seq || !desktop.clipboard || !matches!(desktop.status, RemoteDesktopStatus::Connected { .. }) {
            return;
        }
        if let Some(text) = text.filter(|t| !t.is_empty()) {
            desktop.input.send(oryxis_rdp::RdpInput::LocalClipboard(text));
        }
    }

    /// Hand this machine's clipboard to the desktop in front of the
    /// focused window before it gets a key: read when that desktop
    /// changes (a click into it, a tab switch, the window coming back
    /// from another program) and when the app itself wrote the
    /// clipboard. There is no clipboard-changed event to listen to, so
    /// the moments the keyboard can reach the desktop are the ones that
    /// count; a key typed into it is then already preceded by the text.
    pub(crate) fn remote_desktop_clipboard_sync(&mut self) -> Task<Message> {
        if APP_WROTE_CLIPBOARD.swap(false, std::sync::atomic::Ordering::AcqRel) {
            self.rdp_clip_synced = None;
        }
        let window = self.cur_window();
        if !self.cur_focused() {
            // The keyboard went to another program (or another window):
            // the clipboard may change there.
            if self.rdp_clip_synced.is_some_and(|(w, ..)| w == window) {
                self.rdp_clip_synced = None;
            }
            return Task::none();
        }
        let front = (self.cur_view() == crate::state::View::Terminal)
            .then(|| self.cur_active_tab().and_then(|idx| self.tabs.get(idx)))
            .flatten()
            .filter(|tab| !tab.files_mode)
            .map(|tab| tab.active())
            .and_then(|pane| {
                let desktop = pane.desktop()?;
                (desktop.clipboard && matches!(desktop.status, RemoteDesktopStatus::Connected { .. }))
                    .then_some((pane.id, desktop.seq))
            });
        let Some((pane_id, seq)) = front else {
            if self.rdp_clip_synced.is_some_and(|(w, ..)| w == window) {
                self.rdp_clip_synced = None;
            }
            return Task::none();
        };
        if self.rdp_clip_synced == Some((window, pane_id, seq)) {
            return Task::none();
        }
        self.rdp_clip_synced = Some((window, pane_id, seq));
        crate::dispatch_global::read_clipboard_text(move |text| {
            Message::ForPane(
                pane_id,
                Box::new(Message::RemoteDesktop(crate::app::RemoteDesktopMessage::EmbeddedDesktopClipboard(pane_id, seq, text))),
            )
        })
    }

    /// Ctrl+Alt+Del to the desktop of `pane_id`, while it is connected:
    /// the chord pressed and let go in order, as a keyboard would.
    pub(crate) fn send_ctrl_alt_del(&self, pane_id: Uuid) {
        use oryxis_rdp::RdpInput::{KeyPressed, KeyReleased};
        const CTRL: u8 = 0x1D;
        const ALT: u8 = 0x38;
        const DELETE: u8 = 0x53;
        let Some(desktop) = self.pane_by_id(pane_id).and_then(|p| p.desktop()) else {
            return;
        };
        if !matches!(desktop.status, RemoteDesktopStatus::Connected { .. }) {
            return;
        }
        // The keysyms a VNC desktop reads: Control_L, Alt_L, Delete.
        const XK_CONTROL: u32 = 0xffe3;
        const XK_ALT: u32 = 0xffe9;
        const XK_DELETE: u32 = 0xffff;
        for input in [
            KeyPressed { code: CTRL, extended: false, keysym: XK_CONTROL },
            KeyPressed { code: ALT, extended: false, keysym: XK_ALT },
            KeyPressed { code: DELETE, extended: true, keysym: XK_DELETE },
            KeyReleased { code: DELETE, extended: true, keysym: XK_DELETE },
            KeyReleased { code: ALT, extended: false, keysym: XK_ALT },
            KeyReleased { code: CTRL, extended: false, keysym: XK_CONTROL },
        ] {
            desktop.input.send(input);
        }
    }

    /// The remote desktop pane the keyboard reaches now: the focused pane
    /// of the tab in front, connected, with nothing else owning the keys
    /// (a focused field, a modal, the sidebar ring).
    fn remote_desktop_key_target(&self, captured: bool) -> Option<Uuid> {
        self.remote_desktop_key_target_where(captured, true)
    }

    /// [`Self::remote_desktop_key_target`], asking the pointer's position
    /// (over the sidebar) only when `pointer` is set: a held pointer is
    /// the desktop's wherever the cursor drifts.
    fn remote_desktop_key_target_where(&self, captured: bool, pointer: bool) -> Option<Uuid> {
        if captured
            || self.any_modal_blocks_input()
            || self.keynav.sidebar_selected.is_some()
            || self.cur_view() != crate::state::View::Terminal
            // The same rule as the shell's: keys with the pointer over the
            // sidebar are the sidebar's.
            || (pointer && self.cursor_over_sidebar())
            // A chord recorder over the terminal view takes the next key.
            || self.vaults.cur().snippet_form.hotkey_capturing
            || self.vaults.cur().editor_form.hotkey_capturing
            // A menu or a dialog over the desktop owns the keyboard while
            // it is up (its Esc, arrows and Enter), blocking or not.
            || self.cur_overlay().is_some()
            || self.cur_card_context_menu().is_some()
            || self.cur_burger_open()
            || (self.floats_here() && crate::state::Modal::ALL.iter().any(|&m| self.is_modal_open(m)))
        {
            return None;
        }
        let tab = self.tabs.get(self.cur_active_tab()?)?;
        if tab.files_mode {
            return None;
        }
        let pane = tab.active();
        matches!(pane.desktop()?.status, RemoteDesktopStatus::Connected { .. }).then_some(pane.id)
    }

    /// Tell the desktop that took the last key to let go of everything,
    /// and forget it.
    fn release_remote_desktop_keys(&mut self) {
        if let Some(pane_id) = self.rdp_keys_to.take()
            && let Some(desktop) = self.pane_by_id(pane_id).and_then(|p| p.desktop())
        {
            desktop.input.send(oryxis_rdp::RdpInput::ReleaseAll);
        }
    }

    /// Every remote desktop lets go of what it holds: the window lost the
    /// keyboard, so no release will come.
    pub(crate) fn release_remote_desktop_keys_everywhere(&mut self) {
        self.rdp_keys_to = None;
        for desktop in self.tabs.iter().flat_map(|t| t.pane_grid.panes.values()).filter_map(|p| p.desktop()) {
            desktop.input.send(oryxis_rdp::RdpInput::ReleaseAll);
        }
    }

    /// Whether a key press is one of the app's own window, tab and pane
    /// chords, which a remote desktop pane leaves to the app unless it
    /// captures everything. Matched through `hotkeys::chord_key` like
    /// every chord, and by the table's own rule over a session: a bare
    /// Ctrl+letter chord is the session's (the table would yield it, and
    /// the key would reach nobody).
    fn is_app_chord(
        &self,
        key: &iced::keyboard::Key,
        physical_key: &iced::keyboard::key::Physical,
        modifiers: &iced::keyboard::Modifiers,
    ) -> bool {
        use crate::hotkeys::HotkeyAction as A;
        const KEPT: &[A] = &[
            A::ShowNewTabPicker,
            A::ShowTabJump,
            A::ShowCommandPalette,
            A::NewWindow,
            A::CloseActiveTab,
            A::OpenSettings,
            A::SwitchToTabSlot,
            A::CycleTabs,
            A::ToggleFullscreen,
            A::SplitPaneVertical,
            A::SplitPaneHorizontal,
            A::FocusPaneLeft,
            A::FocusPaneRight,
            A::FocusPaneUp,
            A::FocusPaneDown,
            A::ToggleMaximizePane,
            A::MovePaneToNewTab,
            A::ToggleSidebar,
            // Bound by the user (they ship unbound): a chord for the
            // desktop's own verbs is meant for the app, never the server.
            A::RemoteDesktopCtrlAltDel,
            A::RemoteDesktopSystemClient,
        ];
        // Ctrl+Tab cycles tabs outside the table (`tab_cycle.rs`).
        if modifiers.control() && matches!(key, iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab)) {
            return true;
        }
        let key = crate::hotkeys::chord_key(key, physical_key, modifiers);
        KEPT.iter().any(|action| {
            self.hotkey_bindings
                .get(action)
                .is_some_and(|binds| {
                    binds.match_event_where(&key, modifiers, |b| !b.is_terminal_control_sequence()).is_some()
                })
        })
    }

    /// Whether the keyboard reaches a desktop that takes every key: the
    /// app's own Ctrl+Tab stands down for it.
    pub(crate) fn remote_desktop_captures_all(&self) -> bool {
        self.remote_desktop_key_target(false)
            .and_then(|id| self.pane_by_id(id))
            .and_then(|p| p.desktop())
            .is_some_and(|d| d.capture_all)
    }

    /// A key for the focused remote desktop pane: `Some` when the pane
    /// took it (forwarded, or the capture toggle), `None` when it goes on
    /// to the app. Runs after the menu, ring and modal layers and before
    /// the hotkey table, so a desktop capturing everything gets every
    /// app chord.
    pub(crate) fn route_key_to_remote_desktop(
        &mut self,
        event: &iced::keyboard::Event,
        captured: bool,
    ) -> Option<Task<Message>> {
        use iced::keyboard::{Event as Kb, Key, key::Named, key::Physical};
        use oryxis_rdp::RdpInput;
        let target = self.remote_desktop_key_target(captured);
        // Keys going elsewhere now (another pane took the focus, a menu
        // opened): whatever the last desktop holds would never see its
        // release.
        if self.rdp_keys_to.is_some()
            && self.rdp_keys_to != target
            && matches!(event, Kb::KeyPressed { .. } | Kb::KeyReleased { .. })
        {
            self.release_remote_desktop_keys();
        }
        let target = target?;
        match event {
            Kb::KeyPressed { key, modified_key, physical_key, location, modifiers, text, repeat, .. } => {
                let keysym = crate::remote_desktop_keys::keysym(key, modified_key, text.as_deref(), *location);
                let toggle = matches!(key, Key::Named(Named::Enter))
                    && modifiers.control()
                    && modifiers.alt()
                    && !modifiers.shift()
                    && !modifiers.logo();
                let capture_all = self.pane_by_id(target).and_then(|p| p.desktop()).is_some_and(|d| d.capture_all);
                // Ctrl+Alt+G gives the held pointer back (the desktop has
                // had Ctrl and Alt; their releases follow as usual). On a
                // desktop taking movement it is the app's whether held or
                // not: its OS repeats after the release would otherwise
                // reach the machine as a bare G.
                if self.desktop_takes_motion(target) && pointer::is_pointer_release_chord(key, physical_key, modifiers) {
                    return Some(self.release_desktop_pointer());
                }
                if toggle {
                    self.release_remote_desktop_keys();
                    if let Some(desktop) = self.pane_by_id_mut(target).and_then(|p| p.desktop_mut()) {
                        desktop.capture_all = !desktop.capture_all;
                        desktop.input.send(RdpInput::ReleaseAll);
                    }
                    return Some(Task::none());
                }
                if !capture_all && self.is_app_chord(key, physical_key, modifiers) {
                    self.release_remote_desktop_keys();
                    return None;
                }
                // Ctrl+Alt+End is Ctrl+Alt+Del, as mstsc has it: the local
                // system keeps its own Ctrl+Alt+Del, so Windows asks for
                // this chord in a remote session.
                let end_as_delete = ctrl_alt_end(physical_key, modifiers);
                if end_as_delete && let Some(d) = self.pane_by_id_mut(target).and_then(|p| p.desktop_mut()) {
                    d.end_as_delete = true;
                }
                let desktop = self.pane_by_id(target).and_then(|p| p.desktop())?;
                // The keyboard comes back to this desktop: it takes this
                // machine's lock keys first (a Caps Lock toggled while the
                // keys were elsewhere). A lock key that brought it back is
                // in that state already, and is not sent again on top.
                if self.rdp_keys_to != Some(target)
                    && let Some(locks) = crate::remote_desktop_keys::local_lock_keys()
                {
                    desktop.input.send(RdpInput::SyncLocks { caps: locks.caps, num: locks.num, scroll: locks.scroll });
                    if matches!(
                        physical_key,
                        Physical::Code(
                            iced::keyboard::key::Code::CapsLock
                                | iced::keyboard::key::Code::NumLock
                                | iced::keyboard::key::Code::ScrollLock
                        )
                    ) {
                        self.rdp_keys_to = Some(target);
                        return Some(Task::none());
                    }
                }
                let physical_key = if end_as_delete {
                    &Physical::Code(iced::keyboard::key::Code::Delete)
                } else {
                    physical_key
                };
                let keysym = if end_as_delete { XK_DELETE } else { keysym };
                match physical_key {
                    Physical::Code(code) if let Some((code, extended)) = crate::remote_desktop_keys::scancode(*code) => {
                        desktop.input.send(if *repeat {
                            RdpInput::KeyRepeated { code, extended, keysym }
                        } else {
                            RdpInput::KeyPressed { code, extended, keysym }
                        });
                    }
                    // Pause has no single scan code: Ctrl + NumLock is
                    // what a server reads as Pause (FreeRDP's mapping), and
                    // with Ctrl already down NumLock alone (Break).
                    Physical::Code(iced::keyboard::key::Code::Pause) => {
                        // A VNC desktop reads the Pause keysym off the
                        // NumLock event; the Ctrl around it carries none.
                        const CTRL: u8 = 0x1D;
                        const NUM_LOCK: u8 = 0x45;
                        const XK_PAUSE: u32 = 0xff13;
                        let wrap = !modifiers.control();
                        if wrap {
                            desktop.input.send(RdpInput::KeyPressed { code: CTRL, extended: false, keysym: 0 });
                        }
                        desktop.input.send(RdpInput::KeyPressed { code: NUM_LOCK, extended: false, keysym: XK_PAUSE });
                        desktop.input.send(RdpInput::KeyReleased { code: NUM_LOCK, extended: false, keysym: XK_PAUSE });
                        if wrap {
                            desktop.input.send(RdpInput::KeyReleased { code: CTRL, extended: false, keysym: 0 });
                        }
                    }
                    // No scan code for this key: the character it typed,
                    // if any, goes as a Unicode key.
                    _ => {
                        for c in text.as_deref().unwrap_or_default().chars().filter(|c| !c.is_control()) {
                            desktop.input.send(RdpInput::UnicodePressed(c));
                            desktop.input.send(RdpInput::UnicodeReleased(c));
                        }
                    }
                }
                self.rdp_keys_to = Some(target);
                Some(Task::none())
            }
            Kb::KeyReleased { key, modified_key, physical_key, location, .. } => {
                // Only the desktop that took the press hears the release.
                if self.rdp_keys_to != Some(target) {
                    return None;
                }
                // The End that went as Delete lets go of Delete, whatever
                // is held now.
                let end_as_delete = matches!(physical_key, Physical::Code(iced::keyboard::key::Code::End))
                    && self
                        .pane_by_id_mut(target)
                        .and_then(|p| p.desktop_mut())
                        .is_some_and(|d| std::mem::take(&mut d.end_as_delete));
                let physical_key = if end_as_delete {
                    &Physical::Code(iced::keyboard::key::Code::Delete)
                } else {
                    physical_key
                };
                let desktop = self.pane_by_id(target).and_then(|p| p.desktop())?;
                if let Physical::Code(code) = physical_key
                    && let Some((code, extended)) = crate::remote_desktop_keys::scancode(*code)
                {
                    // A VNC session lets go of the keysym it pressed for
                    // this key; this one only stands in when it has none.
                    let keysym = if end_as_delete {
                        XK_DELETE
                    } else {
                        crate::remote_desktop_keys::keysym(key, modified_key, None, *location)
                    };
                    desktop.input.send(RdpInput::KeyReleased { code, extended, keysym });
                }
                Some(Task::none())
            }
            Kb::ModifiersChanged(_) => None,
        }
    }

    /// `pane rdp host "Label"`: start the RDP test server and save a
    /// Remote Desktop host pointing at it, with the server's login, so a
    /// test opens it from its card. The certificate is NOT pinned: the
    /// test answers the question a user would.
    #[cfg(feature = "harness")]
    pub(crate) fn harness_rdp_host(&mut self, label: String, password: Option<&str>, via_ssh: Option<&str>) {
        use oryxis_core::models::connection::ConnectionProtocol;
        let server = match crate::harness::rdp_test_server() {
            Ok(server) => server,
            Err(error) => {
                tracing::error!("pane rdp host: {error}");
                self.set_toast(error);
                return;
            }
        };
        let mut conn = oryxis_core::models::Connection::new(label, "127.0.0.1");
        conn.protocol = ConnectionProtocol::RemoteDesktop;
        conn.rd_kind = oryxis_core::models::remote_desktop::RemoteDesktopKind::Rdp;
        conn.port = server.port;
        conn.username = Some(crate::harness::RDP_TEST_USER.into());
        let gateway = via_ssh.and_then(|target| harness_gateway(&conn.label, target));
        if via_ssh.is_some() && gateway.is_none() {
            self.set_toast("pane rdp host: via ssh wants user@host:port".to_string());
            return;
        }
        conn.rd_gateway_id = gateway.as_ref().map(|gw| gw.id);
        let saved = self.vaults.cur().store.as_ref().map(|store| {
            if let Some(gw) = &gateway {
                store.save_connection(gw, None)?;
            }
            store.save_connection(&conn, password)
        });
        match saved {
            Some(Ok(())) => self.load_vault_entities(),
            Some(Err(error)) => self.set_toast(format!("pane rdp host: {error}")),
            None => self.set_toast("pane rdp host: no vault open".to_string()),
        }
    }

    /// `pane vnc host "Label"`: start a VNC test server and save a VNC host
    /// pointing at it, its password stored unless `password` is `None`.
    #[cfg(feature = "harness")]
    pub(crate) fn harness_vnc_host(
        &mut self,
        label: String,
        password: Option<&str>,
        open: bool,
        via_ssh: Option<&str>,
        server: crate::harness::VncTestServer,
    ) {
        use crate::harness::VncTestServer;
        use oryxis_core::models::connection::ConnectionProtocol;
        let started = match server {
            VncTestServer::Xvnc => crate::harness::vnc_test_server(open),
            VncTestServer::Files => crate::harness::vnc_files_test_server(),
            VncTestServer::Machine => crate::harness::vnc_machine_test_server(),
        };
        let port = match started {
            Ok(port) => port,
            Err(error) => {
                tracing::error!("pane vnc host: {error}");
                self.set_toast(error);
                return;
            }
        };
        let mut conn = oryxis_core::models::Connection::new(label, "127.0.0.1");
        conn.protocol = ConnectionProtocol::RemoteDesktop;
        conn.rd_kind = oryxis_core::models::remote_desktop::RemoteDesktopKind::Vnc;
        conn.port = port;
        let gateway = via_ssh.and_then(|target| harness_gateway(&conn.label, target));
        if via_ssh.is_some() && gateway.is_none() {
            self.set_toast("pane vnc host: via ssh wants user@host:port".to_string());
            return;
        }
        conn.rd_gateway_id = gateway.as_ref().map(|gw| gw.id);
        let saved = self.vaults.cur().store.as_ref().map(|store| {
            if let Some(gw) = &gateway {
                store.save_connection(gw, None)?;
            }
            store.save_connection(&conn, password)
        });
        match saved {
            Some(Ok(())) => self.load_vault_entities(),
            Some(Err(error)) => self.set_toast(format!("pane vnc host: {error}")),
            None => self.set_toast("pane vnc host: no vault open".to_string()),
        }
    }

    /// `pane rdp`: an embedded session to the RDP test server, which the
    /// app starts itself from `ORYXIS_RDP_TEST_SERVER` (the binary built
    /// from crates/oryxis-rdp/test-server) and stops when it exits.
    #[cfg(feature = "harness")]
    pub(crate) fn harness_embedded_desktop(&mut self) -> Task<Message> {
        use std::sync::Arc;

        let server = match crate::harness::rdp_test_server() {
            Ok(server) => server,
            Err(error) => {
                tracing::error!("pane rdp: {error}");
                self.set_toast(error);
                return Task::none();
            }
        };
        let mut desktop = crate::state::RemoteDesktopPane::dialing();
        let surface = Arc::clone(&desktop.surface);
        let wake = Arc::clone(&desktop.wake);
        let (events, heard) = tokio::sync::mpsc::unbounded_channel();
        let port = server.port;
        let open = move || async move {
            let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
            let local = stream.local_addr()?;
            Ok((stream, local))
        };
        let fingerprint = server.fingerprint.clone();
        let check: oryxis_rdp::CertificateCheck = Arc::new(move |cert| cert.sha256 == fingerprint);
        let config = oryxis_rdp::RdpConfig {
            server_name: "localhost".into(),
            username: crate::harness::RDP_TEST_USER.into(),
            password: oryxis_rdp::Password::new(crate::harness::RDP_TEST_PASSWORD),
            domain: None,
            desktop_width: 640,
            desktop_height: 480,
            client_name: "oryxis".into(),
            keyboard_layout: crate::remote_desktop_keys::local_keyboard_layout(),
            scale_percent: crate::widgets::remote_desktop_scale_percent(self.cur_scale_factor()),
            display_control: true,
            reconnect: oryxis_rdp::ReconnectPolicy::default(),
            clipboard: true,
            // The harness has no output device to play on.
            audio: oryxis_rdp::RemoteAudio::Off,
            shared_folder: None,
            graphics_pipeline: true,
            openh264_library: None,
            rd_gateway: None,
            kerberos: None,
            kdc_tunnel: None,
            entra: None,
        };
        let session = match oryxis_rdp::start(open, config, check, Arc::clone(&surface), events, Arc::clone(&wake)) {
            Ok(session) => session,
            Err(error) => {
                self.set_toast(error.to_string());
                return Task::none();
            }
        };
        crate::harness::remember_rdp_test_surface(Arc::clone(&desktop.surface));
        desktop.attach(crate::state::StartedSession { stop: session.stop, input: session.input, files: None });
        let pane = crate::state::Pane::remote_desktop(
            "RDP test desktop".to_string(),
            crate::state::PaneOrigin::Ephemeral,
            desktop,
        );
        let pane_id = pane.id;
        let opened = self.harness_place_pane(pane);
        Task::batch([opened, Self::embedded_desktop_tasks(pane_id, 0, heard, session.finished)])
    }
}

/// The SSH gateway's transport is a direct-tcpip channel's stream: it has
/// to be a stream a session can run over.
#[cfg(test)]
#[allow(dead_code)]
fn an_ssh_channel_stream_is_an_rdp_stream(stream: russh::ChannelStream<russh::client::Msg>) {
    fn runs_over<S: oryxis_rdp::RdpStream>(_: S) {}
    runs_over(stream);
}

/// `via ssh "user@host:port"` of the harness's desktop hosts: an SSH host
/// saved as the gateway, logging in with whatever the agent offers
/// (`Auto`).
#[cfg(feature = "harness")]
fn harness_gateway(label: &str, target: &str) -> Option<oryxis_core::models::Connection> {
    let (user, endpoint) = target.split_once('@')?;
    let (host, port) = endpoint.rsplit_once(':')?;
    let mut gw = oryxis_core::models::Connection::new(format!("{label} gateway"), host);
    gw.port = port.parse().ok()?;
    gw.username = Some(user.to_owned());
    Some(gw)
}

#[cfg(test)]
mod key_tests {
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Physical};

    #[test]
    fn ctrl_alt_end_is_the_secure_attention_chord_and_nothing_else_is() {
        let end = Physical::Code(Code::End);
        assert!(super::ctrl_alt_end(&end, &(Modifiers::CTRL | Modifiers::ALT)));
        for mods in [Modifiers::CTRL, Modifiers::ALT, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT, Modifiers::CTRL | Modifiers::ALT | Modifiers::LOGO] {
            assert!(!super::ctrl_alt_end(&end, &mods), "{mods:?}");
        }
        assert!(!super::ctrl_alt_end(&Physical::Code(Code::Home), &(Modifiers::CTRL | Modifiers::ALT)));
        // What goes instead: the extended Delete, as Ctrl+Alt+Del is sent.
        assert_eq!(crate::remote_desktop_keys::scancode(Code::Delete), Some((0x53, true)));
    }
}
