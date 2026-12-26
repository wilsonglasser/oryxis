//! `impl Oryxis` block for SSH-connect plumbing, credential resolution,
//! jump-host resolver assembly, and the host-key verification callback.
//! Pulled out of `app.rs` to keep the main module from drifting past
//! ten thousand lines.

use std::sync::{Arc, Mutex};

use oryxis_core::models::connection::{AuthMethod, Connection};

use crate::app::Oryxis;

/// Whether this host's auth method ever offers a private key of its
/// own. `Agent` is absent: its key lives in the agent process, and a
/// local PEM would be a second credential the user did not pick.
///
/// `SecurityKey` is present: the hardware key IS this host's key, and the
/// vault row (or the disk file) holds the credential handle the engine
/// signs with.
pub(crate) fn conn_uses_key(conn: &Connection) -> bool {
    matches!(
        conn.auth_method,
        AuthMethod::Key | AuthMethod::Auto | AuthMethod::Certificate | AuthMethod::SecurityKey
    )
}

/// Which `~/.ssh` default names the disk-key scan may pick for a host.
///
/// - `SecurityKey` scans only the `_sk` files: a software key there would
///   be picked first ("first usable wins") and then refused by the method,
///   a failure that reads as "my key is broken".
/// - `Key` / `Certificate` take the `_sk` files after every software key,
///   where this build can sign with a token at all: the method is "this
///   key", and a machine whose only key is a token handle means that one.
/// - `Auto` never scans them. Its point is to fall through to the agent
///   and the password, and a token that is not plugged in holds the dial
///   on the OS prompt for the whole auth budget before `Auto` could move
///   on. A handle PICKED for an `Auto` host still signs; only the guess is
///   off.
///
/// An explicit `identity_file` is never filtered: typing a path is the
/// choice of key.
pub(crate) fn disk_key_wanted(auth: &AuthMethod) -> oryxis_vault::DiskKeyWanted {
    use oryxis_vault::DiskKeyWanted;
    match auth {
        AuthMethod::SecurityKey => DiskKeyWanted::SecurityKey,
        AuthMethod::Key | AuthMethod::Certificate
            if oryxis_ssh::sk::native_signing_supported() =>
        {
            DiskKeyWanted::SoftwareThenSecurityKey
        }
        _ => DiskKeyWanted::Software,
    }
}

/// The security-key half of an attended dial
/// (`SshEngine::with_security_key_prompts`): the words the PIN is asked
/// with, and where "touch your key" goes. Only the dial sites a person
/// drives call this; every other dial keeps the engine's refusal.
pub(crate) fn security_key_prompts(
    notices: Option<tokio::sync::mpsc::UnboundedSender<oryxis_ssh::SecurityKeyNotice>>,
) -> oryxis_ssh::SecurityKeyPrompts {
    oryxis_ssh::SecurityKeyPrompts {
        pin_title: crate::i18n::t("sk_pin_title").to_string(),
        pin_label: crate::i18n::t("sk_pin_label").to_string(),
        pin_retry: crate::i18n::t("sk_pin_retry").to_string(),
        notices,
    }
}

/// What the card (or the pane) says while the token waits on a person.
pub(crate) fn security_key_notice_text(notice: oryxis_ssh::SecurityKeyNotice) -> &'static str {
    match notice {
        oryxis_ssh::SecurityKeyNotice::Touch => crate::i18n::t("sk_touch_notice"),
        oryxis_ssh::SecurityKeyNotice::Verify => crate::i18n::t("sk_verify_notice"),
    }
}

impl Oryxis {
    /// The OpenSSH certificate attached to key `kid`, if any (B2). Read
    /// from the in-memory key list; resolved alongside the private key so
    /// a certificate can never be paired with the wrong key.
    pub(crate) fn key_certificate(&self, kid: &uuid::Uuid) -> Option<String> {
        self.vaults.cur().keys
            .iter()
            .find(|k| k.id == *kid)
            .and_then(|k| k.certificate.clone())
    }

    /// The public line of the vault key this connection references
    /// (its own `key_id`, or the linked identity's), for the agent-auth
    /// pin (B3): agent auth offers a matching agent identity first. Any
    /// key qualifies, not only security keys; a dangling reference is
    /// simply no pin (mirrors the dangling proxy-identity rule).
    pub(crate) fn pinned_agent_public(&self, conn: &Connection) -> Option<String> {
        let kid = conn.key_id.or_else(|| {
            conn.identity_id.and_then(|iid| {
                self.vaults.cur().identities.iter().find(|i| i.id == iid).and_then(|i| i.key_id)
            })
        })?;
        self.vaults.cur().keys
            .iter()
            .find(|k| k.id == kid)
            .map(|k| k.public_key.clone())
            .filter(|p| !p.trim().is_empty())
    }

    /// Whether connecting to `conn` would ask a person to touch a security
    /// key: the Security Key method, or a key (vault row or the `~/.ssh`
    /// file the host would pick) that is a token handle.
    ///
    /// Dials nobody started (the auto-reconnect sweep, "connect at launch")
    /// skip such hosts and leave them to a click: a prompt that appears on
    /// its own is the one people learn to touch without reading.
    pub(crate) fn host_signs_with_token(&self, conn: &Connection) -> bool {
        if conn.auth_method == AuthMethod::SecurityKey {
            return true;
        }
        if !conn_uses_key(conn) {
            return false;
        }
        let kid = conn.key_id.or_else(|| {
            conn.identity_id.and_then(|iid| {
                self.vaults.cur().identities.iter().find(|i| i.id == iid).and_then(|i| i.key_id)
            })
        });
        if let Some(key) = kid.and_then(|kid| self.vaults.cur().keys.iter().find(|k| k.id == kid)) {
            return key.algorithm.is_security_key() && key.has_private;
        }
        oryxis_vault::resolve_disk_key(
            conn.use_disk_key,
            conn.identity_file.as_deref(),
            disk_key_wanted(&conn.auth_method),
        )
        .material()
        .is_some_and(|(pem, _)| oryxis_ssh::SkCredential::from_openssh_private(&pem).is_ok())
    }

    /// Resolve `(password, private_key_pem, certificate)` for a connection,
    /// same rules as `|v| Message::Ssh(SshMessage::ConnectSsh(v))`: prefer identity-linked
    /// credentials, fall back to per-connection vault entries. The
    /// certificate is resolved from the SAME key as the pem.
    ///
    /// A host with `use_disk_key` fills a still-empty key slot from
    /// `~/.ssh` (`oryxis_vault::resolve_disk_key`). It runs LAST on
    /// purpose: the vault is the app's own answer to "which key is this
    /// host's", and the disk is only ever the gap it leaves. Jump hops
    /// route through here too (`make_jump_resolver` calls this per hop),
    /// so a bastion reads its OWN `identity_file`, never the target's.
    pub(crate) fn resolve_credentials(
        &self,
        conn: &Connection,
    ) -> (Option<String>, Option<String>, Option<String>) {
        let (pw, pk, cert) = self.resolve_vault_credentials(conn);
        match pk {
            Some(pem) => (pw, Some(pem), cert),
            // Same gate as the vault key below: on a method that never
            // offers a key, reading one off disk would be work nobody
            // asked for (and a file access per connect).
            //
            // The certificate comes from the disk key too (its
            // `<key>-cert.pub` sibling), never from the vault: the pair
            // must always describe ONE key, which is the whole reason
            // `KeyMaterial` bundles them.
            None if conn_uses_key(conn) => {
                match oryxis_vault::resolve_disk_key(
                    conn.use_disk_key,
                    conn.identity_file.as_deref(),
                    disk_key_wanted(&conn.auth_method),
                )
                .material()
                {
                    Some((pem, disk_cert)) => (pw, Some(pem), disk_cert),
                    None => (pw, None, cert),
                }
            }
            None => (pw, None, cert),
        }
    }

    /// The vault half of `resolve_credentials`, unchanged: identity-linked
    /// credentials first, per-connection vault entries second.
    fn resolve_vault_credentials(
        &self,
        conn: &Connection,
    ) -> (Option<String>, Option<String>, Option<String>) {
        if let Some(iid) = conn.identity_id {
            let id_pw = self
                .vaults.cur().store
                .as_ref()
                .and_then(|v| v.get_identity_password(&iid).ok().flatten());
            let kid = self
                .vaults.cur().identities
                .iter()
                .find(|i| i.id == iid)
                .and_then(|i| i.key_id);
            let id_key = kid.and_then(|kid| {
                self.vaults.cur().store
                    .as_ref()
                    .and_then(|v| v.get_key_private(&kid).ok().flatten())
            });
            let id_cert = kid.and_then(|kid| self.key_certificate(&kid));
            (id_pw, id_key, id_cert)
        } else {
            let pw = self
                .vaults.cur().store
                .as_ref()
                .and_then(|v| v.get_connection_password(&conn.id).ok().flatten());
            let (pk, cert) = if conn_uses_key(conn) {
                let pk = conn.key_id.and_then(|kid| {
                    self.vaults.cur().store
                        .as_ref()
                        .and_then(|v| v.get_key_private(&kid).ok().flatten())
                });
                let cert = conn.key_id.and_then(|kid| self.key_certificate(&kid));
                (pk, cert)
            } else {
                (None, None)
            };
            (pw, pk, cert)
        }
    }

    /// Expand nested hop routes onto the connect working copy (issue
    /// #184): a hop that itself sits behind a jump chain is reached
    /// through its own route first, the way OpenSSH follows a hop's
    /// `ProxyJump` recursively. The engine keeps dialing a flat list;
    /// this rewrite is what makes the list the full route, and it runs
    /// on the working copy only, never on a row that is saved back.
    pub(crate) fn expand_jump_chain(&self, conn: &mut Connection) {
        if conn.jump_chain.is_empty() {
            return;
        }
        conn.jump_chain = oryxis_core::jump_route::expanded_jump_chain(
            conn.id,
            &conn.jump_chain,
            &self.vaults.cur().connections,
        );
    }

    /// Build a `ConnectionResolver` covering the jump-host chain of the
    /// given connection. `None` when there's no chain.
    ///
    /// Takes the working copy mutably because it first expands nested
    /// hop routes onto `jump_chain` (see
    /// [`expand_jump_chain`](Self::expand_jump_chain)): the expansion
    /// lives here so no dial site can forget it, and the connect
    /// progress hop count reads the expanded route for free.
    ///
    /// The engine authenticates each hop from the resolver's OWN rows
    /// (`connect_via_jump_hosts` reads username, port, algorithms off
    /// them), so every hop gets the same working copy a direct connect
    /// would dial: group inheritance (D4) applied, the effective proxy
    /// collapsed onto `proxy`, an inherited identity's username filling
    /// an empty field. Hop credentials mirror `resolve_credentials`
    /// (identity-linked first, per-connection fields second) for the
    /// same reason: a bastion must not authenticate differently
    /// depending on whether it is dialed directly or as a hop.
    pub(crate) fn make_jump_resolver(
        &self,
        conn: &mut Connection,
    ) -> Option<oryxis_ssh::ConnectionResolver> {
        self.expand_jump_chain(conn);
        if conn.jump_chain.is_empty() {
            return None;
        }
        // Only the jump-chain hosts are ever looked up by the engine, so
        // the resolver carries just those RESOLVED rows rather than a
        // clone of the whole vault (wasted work on large vaults).
        let mut connections = Vec::with_capacity(conn.jump_chain.len());
        let mut passwords = std::collections::HashMap::new();
        let mut keys = std::collections::HashMap::new();
        let mut certificates = std::collections::HashMap::new();
        let mut proxies = std::collections::HashMap::new();
        let mut totp_secrets = std::collections::HashMap::new();
        for jid in &conn.jump_chain {
            // A dangling hop id stays a resolver miss, reported by the
            // engine as "jump host not found" like before.
            let Some(hop) = self.vaults.cur().connections.iter().find(|c| c.id == *jid) else {
                continue;
            };
            let mut hop = hop.clone();
            self.apply_group_inheritance(&mut hop);
            let (pw, pk, cert) = self.resolve_credentials(&hop);
            if let Some(pw) = pw {
                passwords.insert(*jid, pw);
            }
            if let Some(pk) = pk {
                keys.insert(*jid, pk);
            }
            if let Some(cert) = cert {
                certificates.insert(*jid, cert);
            }
            // Only matters for the first jump (later hops travel inside
            // the tunnel) but we hydrate every jump's entry, cheap and
            // keeps the resolver self-contained.
            if let Some(p) = hop.proxy.clone() {
                proxies.insert(*jid, p);
            }
            // The hop's OWN second factor: the engine answers a bastion's
            // OTP round with this, never with the target's secret.
            if let Some(secret) = self
                .vaults.cur().store
                .as_ref()
                .and_then(|v| v.get_connection_totp_secret(jid).ok().flatten())
            {
                totp_secrets.insert(*jid, secret);
            }
            connections.push(hop);
        }
        Some(oryxis_ssh::ConnectionResolver {
            connections,
            passwords,
            private_keys: keys,
            certificates,
            proxies,
            totp_secrets,
        })
    }

    /// Everything a dial with NOBODY WATCHING needs, resolved while
    /// `&self` is in hand, so the connect can run inside a task.
    ///
    /// Unattended means the two prompts an interactive dial may raise
    /// are answered in advance: the host key is checked STRICTLY (an
    /// unknown or changed key is a refusal, never a question), and a
    /// command proxy is answered from the approvals snapshot
    /// (`TrustedOnly`). Both are the rule every background flow already
    /// follows (the SFTP sync round, boot forwards, the monitor); the
    /// user clears either by connecting to the host once from a tab.
    ///
    /// `conn` is the WORKING COPY, with group inheritance already
    /// applied by the caller (`apply_group_inheritance`), because the
    /// callers also read the resolved row for their own purposes (a
    /// label match, the hostname of the endpoint being adopted).
    pub(crate) fn prepare_unattended_dial(&self, mut conn: Connection) -> UnattendedDial {
        let (password, private_key, certificate) = self.resolve_credentials(&conn);
        // Agent-auth pin (B3), same rule as the tab connect.
        let pinned_agent = self.pinned_agent_public(&conn);
        let totp_secret = self
            .vaults.cur().store
            .as_ref()
            .and_then(|v| v.get_connection_totp_secret(&conn.id).ok().flatten());
        let resolver = self.make_jump_resolver(&mut conn);
        let engine = oryxis_ssh::SshEngine::new()
            .with_host_key_check(self.make_host_key_check())
            .with_strict_host_key(true)
            .with_proxy_command_ask(oryxis_ssh::trusted_only_proxy_command_ask(
                self.trusted_proxy_commands(),
            ))
            .with_totp_secret(totp_secret.as_deref())
            .with_keepalive(self.effective_keepalive(&conn))
            .with_address_family(conn.address_family)
            .with_rekey_limit_mb(conn.rekey_limit_mb)
            .with_pinned_agent_key(pinned_agent.as_deref())
            .with_algorithm_overrides(
                conn.ciphers.clone(),
                conn.kex.clone(),
                conn.macs.clone(),
                conn.host_key_algorithms.clone(),
            )
            .with_connect_timeout(self.sftp_connect_timeout())
            .with_auth_timeout(self.sftp_auth_timeout())
            .with_session_timeout(self.sftp_session_timeout());
        UnattendedDial {
            conn,
            password,
            private_key,
            certificate,
            engine,
            resolver,
            op_timeout: self.sftp_op_timeout(),
        }
    }

    /// Build the host-key verification callback against the in-memory
    /// `known_hosts` snapshot. Read-only, known-host writes still happen
    /// in the connect handler itself.
    pub(crate) fn make_host_key_check(&self) -> oryxis_ssh::HostKeyCheckCallback {
        let snapshot = Arc::new(Mutex::new(self.vaults.cur().known_hosts.clone()));
        Arc::new(move |host, port, key_type, fingerprint| {
            let hosts = match snapshot.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            known_host_status(&hosts, host, port, key_type, fingerprint)
        })
    }

    /// Find a connection by its display label, looking at saved hosts
    /// first and quick-connect entries second (so a label collision always
    /// resolves to the vault-backed host). The label-keyed reconnect and
    /// status paths use this to cover ad-hoc tabs too.
    pub(crate) fn any_connection_by_label(&self, label: &str) -> Option<&Connection> {
        self.vaults.cur().connections
            .iter()
            .find(|c| c.label == label)
            .or_else(|| {
                self.vaults.cur().quick_connects
                    .values()
                    .map(|e| &e.conn)
                    .find(|c| c.label == label)
            })
    }

    /// Drop quick-connect entries no longer referenced by any pane or by
    /// an in-flight connection progress. Called after closing tabs/panes
    /// so typed credentials don't outlive the session that used them.
    pub(crate) fn prune_quick_connects(&mut self) {
        if self.vaults.cur().quick_connects.is_empty() {
            return;
        }
        let mut live: std::collections::HashSet<uuid::Uuid> = std::collections::HashSet::new();
        for tab in &self.tabs {
            for pane in tab.pane_grid.panes.values() {
                if let crate::state::PaneOrigin::QuickHost(id) = &pane.origin {
                    live.insert(*id);
                }
            }
        }
        if let Some(progress) = &self.connecting
            && let crate::state::ProgressOrigin::Quick(id) = progress.origin
        {
            live.insert(id);
        }
        self.vaults.cur_mut().quick_connects.retain(|id, _| live.contains(id));
    }

    /// Whether `conn` answers the credential parameter itself: a key of
    /// its own, or a stored password (the cached set, never a query:
    /// this runs inside `view()`). The gate `effective_login` applies to
    /// a group's identity default, answered here from app state the way
    /// the vault answers it from its column.
    pub(crate) fn host_answers_credentials(&self, conn: &Connection) -> bool {
        conn.key_id.is_some() || self.vaults.cur().connections_with_password.contains(&conn.id)
    }

    /// The login `conn` will dial with once its groups have had their
    /// say (D4): the SAME ordering `apply_group_inheritance` collapses
    /// onto the dial copy, computed from the lists the app holds. Cheap
    /// enough for `view()`: an ancestry walk over a handful of groups
    /// and a lookup or two, no database behind it.
    ///
    /// Everything that SAYS who a host logs in as reads this, never the
    /// raw field: the card subtitle, the hosts trees, the tab's second
    /// line, the OS badge's username hint, the copied URL, the privacy
    /// mask. A host that inherits `deploy` from its folder dialled as
    /// deploy while every one of those said root (issue #242).
    pub(crate) fn effective_login(
        &self,
        conn: &Connection,
    ) -> oryxis_core::models::inheritance::EffectiveLogin {
        let chain = conn
            .group_id
            .map(|gid| oryxis_core::models::Group::ancestry(&self.vaults.cur().groups, gid).chain)
            .unwrap_or_default();
        oryxis_core::models::inheritance::effective_login(
            conn,
            &chain,
            &self.vaults.cur().identities,
            self.host_answers_credentials(conn),
        )
    }

    /// The effective username alone, `None` when nothing names one (the
    /// engine then logs in as `DEFAULT_USERNAME`, and so says the label).
    pub(crate) fn effective_username(&self, conn: &Connection) -> Option<String> {
        // The host's own always wins, and most hosts have one: no walk up
        // the groups for them (every view asks this of every host).
        if let Some(own) = conn.username.as_deref().filter(|u| !u.is_empty()) {
            return Some(own.to_string());
        }
        self.effective_login(conn).username.map(|(u, _)| u)
    }

    /// `util::host_address_label` over the effective login: the one
    /// address string the card, the trees and the tab share.
    pub(crate) fn host_address_label(&self, conn: &Connection) -> String {
        crate::util::host_address_label(conn, self.effective_username(conn).as_deref())
    }

    /// Canonical `ssh://` URL for a saved host ("Copy SSH URL" card
    /// action). Mirrors connect-time username resolution (a group's
    /// default or the linked identity's username fills an empty field,
    /// `effective_login`); the default port 22 is omitted and IPv6 hosts
    /// take brackets, both via `SshTarget`.
    pub(crate) fn host_ssh_url(&self, conn: &Connection) -> String {
        use oryxis_core::models::connection::ConnectionProtocol;
        // Serial has no network URL; hand back the bare port path so the
        // copy action still yields something meaningful (the caller only
        // offers this on SSH/Telnet hosts, but stay honest if reached).
        // Local reaches no endpoint at all, so its label is the only
        // truthful answer.
        if conn.protocol == ConnectionProtocol::Serial {
            return conn.hostname.clone();
        }
        if conn.protocol == ConnectionProtocol::Local {
            return conn.label.clone();
        }
        let username = self.effective_username(conn);
        // Telnet's default port is 23, SSH's is 22: omit the port only
        // when it matches the scheme's default. RemoteDesktop hosts carry
        // an rdp/vnc endpoint; use the kind's scheme (the copy action is
        // only offered on SSH/Telnet, but stay honest if reached).
        let (scheme, default_port) = match conn.protocol {
            // `telnets` when TLS is on, so pasting the URL back into
            // quick connect restores the tunnel and not a cleartext
            // session on the same port.
            ConnectionProtocol::Telnet => {
                match conn.telnet.map(|t| t.tls).unwrap_or(false) {
                    true => ("telnets", 992),
                    false => ("telnet", 23),
                }
            }
            // Raw has no conventional port, so `default_port` is one it
            // can never equal: the port always shows, which is the only
            // way the URL round-trips (`raw://host` alone is not a
            // target).
            ConnectionProtocol::Raw => ("raw", 0),
            ConnectionProtocol::RemoteDesktop => match conn.rd_kind {
                oryxis_core::models::remote_desktop::RemoteDesktopKind::Rdp => ("rdp", 3389),
                oryxis_core::models::remote_desktop::RemoteDesktopKind::Vnc => ("vnc", 5900),
            },
            ConnectionProtocol::Ssh
            | ConnectionProtocol::Serial
            | ConnectionProtocol::Local => ("ssh", 22),
        };
        let target = oryxis_core::ssh_target::SshTarget {
            username,
            // A shareable URL never carries the stored password, and
            // `canonical` would not render one anyway.
            password: None,
            host: conn.hostname.clone(),
            port: (conn.port != default_port).then_some(conn.port),
        };
        format!("{scheme}://{}", target.canonical())
    }

    /// Overlay a quick-connect entry's typed credentials on top of the
    /// vault hydration (which always misses for ephemeral ids): password,
    /// TOTP secret, and the inline-proxy password `resolve_proxy` cannot
    /// know. Vault-sourced values (a linked identity, a saved proxy
    /// identity) keep precedence, matching saved-host semantics.
    pub(crate) fn apply_quick_entry_secrets(
        &self,
        quick_id: uuid::Uuid,
        conn: &mut Connection,
        password: &mut Option<String>,
        totp_secret: &mut Option<String>,
    ) {
        let Some(entry) = self.vaults.cur().quick_connects.get(&quick_id) else {
            return;
        };
        if password.is_none() {
            *password = entry.password.clone();
        }
        if totp_secret.is_none() {
            *totp_secret = entry.totp_secret.clone();
        }
        if conn.proxy_identity_id.is_none()
            && let Some(proxy) = conn.proxy.as_mut()
            && proxy.password.is_none()
        {
            proxy.password = entry.proxy_password.clone();
        }
    }

    /// Parse the given input as an ad-hoc quick-connect target and build
    /// the ephemeral `Connection` for it. `None` when the input is not
    /// offered as a target: it must parse AND carry an explicit marker
    /// (`@`, a port, an IP literal) or be a bare hostname matching no
    /// saved host, so ordinary label searches never grow a spurious
    /// quick-connect row.
    pub(crate) fn quick_connect_target(&self, input: &str) -> Option<Connection> {
        use oryxis_core::models::connection::ConnectionProtocol as Proto;
        self.quick_connect_target_as(input, Proto::Ssh)
    }

    /// The dashboard's quick connect, where the card's protocol badges
    /// are on screen and can answer for a line that named no scheme.
    ///
    /// Separate from [`quick_connect_target`](Self::quick_connect_target)
    /// on purpose: the badge belongs to that one card. Reading the
    /// field everywhere would let a Telnet pick made on the dashboard
    /// silently apply in the new-tab picker and the tab-jump palette,
    /// where there is no badge to see it or to undo it.
    pub(crate) fn dashboard_quick_connect_target(&self, input: &str) -> Option<Connection> {
        self.quick_connect_target_as(input, self.quick_connect_protocol)
    }

    /// Shared body: `fallback` is the protocol for a line that named no
    /// `scheme://`. A typed scheme always wins over it.
    fn quick_connect_target_as(
        &self,
        input: &str,
        fallback: oryxis_core::models::connection::ConnectionProtocol,
    ) -> Option<Connection> {
        use oryxis_core::models::connection::ConnectionProtocol as Proto;
        use oryxis_core::quick_target::{QuickEndpoint, QuickTarget};
        let parsed = QuickTarget::parse(input)?;
        let protocol = parsed.protocol.unwrap_or(fallback);
        let target = match parsed.endpoint {
            // A serial device is its own kind of target: no user, no
            // port, and the line parameters (baud) ride the connection.
            QuickEndpoint::Serial { device, baud } => {
                let mut conn = Connection::new(device.clone(), &device);
                conn.protocol = Proto::Serial;
                let mut params = oryxis_core::models::serial::SerialParams::default();
                if let Some(baud) = baud {
                    params.baud = baud;
                }
                conn.serial = Some(params);
                return Some(conn);
            }
            QuickEndpoint::Network(target) => target,
        };
        // Raw needs a port and has no default worth inventing (console
        // servers number their lines per vendor), so a Raw target
        // without one is not offered rather than dialled somewhere
        // arbitrary.
        if protocol == Proto::Raw && target.port.is_none() {
            return None;
        }
        let needle = target.host.to_lowercase();
        let matches_saved = self.vaults.cur().connections.iter().any(|c| {
            c.label.to_lowercase().contains(&needle)
                || c.hostname.to_lowercase().contains(&needle)
        });
        // A typed scheme IS the explicit marker: `telnet://web01` says
        // connect, whatever else the vault happens to hold under that
        // name.
        if parsed.protocol.is_none() && !quick_connect_offerable(&target, matches_saved) {
            return None;
        }
        // Raw and Serial authenticate nobody, so they never borrow the
        // local OS user the SSH/Telnet default fills in.
        let username = match protocol.uses_credentials() {
            true => target.username.clone().or_else(oryxis_core::ssh_target::local_username),
            false => None,
        };
        let resolved = oryxis_core::ssh_target::SshTarget {
            username: username.clone(),
            ..target
        };
        let mut conn = Connection::new(resolved.canonical(), &resolved.host);
        conn.protocol = protocol;
        conn.port = resolved
            .port
            .or_else(|| protocol.default_port())
            .unwrap_or(conn.port);
        conn.username = username;
        if parsed.tls {
            conn.telnet = Some(oryxis_core::models::telnet::TelnetOptions {
                tls: true,
                // An ad-hoc dial never skips verification: the escape is
                // a per-host decision made in the editor, on a host the
                // user chose to keep.
                tls_insecure: false,
            });
        }
        Some(conn)
    }

    /// Which protocols the quick-connect card offers as badges for the
    /// current input, and which one is selected.
    ///
    /// Only shown while the typed text names no scheme: with
    /// `telnet://` in front of it the question is already answered, and
    /// a picker that could contradict the text would be a second
    /// source of truth. Raw appears only once the text carries a port,
    /// because that is the one thing it cannot do without.
    pub(crate) fn quick_connect_badges(
        &self,
        input: &str,
    ) -> Option<(Vec<oryxis_core::models::connection::ConnectionProtocol>, oryxis_core::models::connection::ConnectionProtocol)>
    {
        use oryxis_core::models::connection::ConnectionProtocol as Proto;
        use oryxis_core::quick_target::{QuickEndpoint, QuickTarget};
        let parsed = QuickTarget::parse(input)?;
        if parsed.protocol.is_some() {
            return None;
        }
        let QuickEndpoint::Network(target) = &parsed.endpoint else {
            return None;
        };
        let mut options = vec![Proto::Ssh, Proto::Telnet];
        if target.port.is_some() {
            options.push(Proto::Raw);
        }
        let selected = if options.contains(&self.quick_connect_protocol) {
            self.quick_connect_protocol
        } else {
            Proto::Ssh
        };
        Some((options, selected))
    }
}

/// Pure gate for offering quick connect (free of `self` so it unit-tests):
/// explicit targets (a username, a port, an IP-literal host) always offer;
/// a bare hostname offers only when it matches no saved host, so ordinary
/// label searches never grow a spurious quick-connect row.
pub(crate) fn quick_connect_offerable(
    target: &oryxis_core::ssh_target::SshTarget,
    matches_saved_host: bool,
) -> bool {
    target.is_explicit() || !matches_saved_host
}

/// A dial prepared by [`Oryxis::prepare_unattended_dial`]: the engine
/// with every unattended answer baked in, the credentials, and the
/// jump-chain resolver. Consumed by one connect inside a task.
pub(crate) struct UnattendedDial {
    conn: Connection,
    password: Option<String>,
    private_key: Option<String>,
    certificate: Option<String>,
    engine: oryxis_ssh::SshEngine,
    resolver: Option<oryxis_ssh::ConnectionResolver>,
    /// The per-operation budget the SFTP browser follows, applied to
    /// the client the dial opens.
    op_timeout: std::time::Duration,
}

impl UnattendedDial {
    /// Connect and open an SFTP client on the new session. The client
    /// owns the connection (exec channels included), so it is the one
    /// handle a background flow needs. Errors are the engine's own
    /// messages, stringified for the status line they end up in.
    pub(crate) async fn open_sftp(self) -> Result<oryxis_ssh::SftpClient, String> {
        let (session, _rx) = self
            .engine
            .connect_with_resolver(
                &self.conn,
                self.password.as_deref(),
                self.private_key
                    .as_deref()
                    .map(|pem| oryxis_ssh::KeyMaterial::new(pem, self.certificate.as_deref())),
                80,
                24,
                self.resolver.as_ref(),
            )
            .await
            .map_err(|e| e.to_string())?;
        let client = session
            .open_sftp_owned()
            .await
            .map_err(|e| e.to_string())?;
        client.set_op_timeout(self.op_timeout);
        Ok(client)
    }
}

#[cfg(test)]
mod tests {
    use super::{conn_uses_key, disk_key_wanted, quick_connect_offerable};
    use oryxis_core::models::connection::{AuthMethod, Connection};
    use oryxis_core::ssh_target::SshTarget;

    fn parsed(s: &str) -> SshTarget {
        SshTarget::parse(s).expect("test input must parse")
    }

    #[test]
    fn explicit_targets_always_offer() {
        // A username, a port, or an IP literal is an unambiguous connect
        // intent, even when a saved host also matches the text.
        for s in ["root@web01", "web01:2222", "10.0.0.5", "::1"] {
            assert!(quick_connect_offerable(&parsed(s), true), "{s}");
            assert!(quick_connect_offerable(&parsed(s), false), "{s}");
        }
    }

    #[test]
    fn bare_hostname_defers_to_saved_matches() {
        // Typing a plain word is a search first: only offer the ad-hoc
        // row when nothing saved matches it.
        let t = parsed("staging");
        assert!(!quick_connect_offerable(&t, true));
        assert!(quick_connect_offerable(&t, false));
    }

    fn host(auth: AuthMethod) -> Connection {
        let mut conn = Connection::new("h", "h.example");
        conn.auth_method = auth;
        conn
    }

    #[test]
    fn a_key_offering_method_is_what_resolves_a_vault_key() {
        // The methods that name a key of their own, including the
        // hardware-only one, whose vault row holds the token handle.
        for auth in [
            AuthMethod::Key,
            AuthMethod::Auto,
            AuthMethod::Certificate,
            AuthMethod::SecurityKey,
        ] {
            let name = format!("{auth:?}");
            assert!(conn_uses_key(&host(auth)), "{name} should offer a key");
        }
        // `Agent`'s key lives in the agent process, and the rest carry no
        // key at all: resolving one would be a credential nobody picked.
        for auth in [
            AuthMethod::Agent,
            AuthMethod::Password,
            AuthMethod::Interactive,
            AuthMethod::PasswordPrompt,
        ] {
            let name = format!("{auth:?}");
            assert!(!conn_uses_key(&host(auth)), "{name} should not offer a key");
        }
    }

    #[test]
    fn the_disk_scan_takes_what_the_method_wants() {
        use oryxis_vault::DiskKeyWanted;
        assert_eq!(disk_key_wanted(&AuthMethod::SecurityKey), DiskKeyWanted::SecurityKey);
        let explicit_key = if oryxis_ssh::sk::native_signing_supported() {
            DiskKeyWanted::SoftwareThenSecurityKey
        } else {
            DiskKeyWanted::Software
        };
        assert_eq!(disk_key_wanted(&AuthMethod::Key), explicit_key);
        assert_eq!(disk_key_wanted(&AuthMethod::Certificate), explicit_key);
        // `Auto` never guesses a token: a missing one would hold the dial
        // on the OS prompt past the point `Auto` could fall through.
        assert_eq!(disk_key_wanted(&AuthMethod::Auto), DiskKeyWanted::Software);
    }
}

/// What the pinned keys say about the one a server just offered.
///
/// An endpoint pinned under another algorithm is `Changed`, never
/// `Unknown`: a man in the middle who speaks only that other algorithm
/// would otherwise get the first-connection question, with no word that a
/// different key is already trusted there. A server that really switched
/// asks once; accepting pins the new key beside the old one.
pub(crate) fn known_host_status(
    hosts: &[oryxis_core::models::known_host::KnownHost],
    host: &str,
    port: u16,
    key_type: &str,
    fingerprint: &str,
) -> oryxis_ssh::HostKeyStatus {
    let pinned = || hosts.iter().filter(|h| h.hostname == host && h.port == port);
    match pinned().find(|h| h.key_type == key_type).or_else(|| pinned().next()) {
        Some(h) if h.key_type == key_type && h.fingerprint == fingerprint => {
            oryxis_ssh::HostKeyStatus::Known
        }
        Some(h) => oryxis_ssh::HostKeyStatus::Changed {
            old_key_type: h.key_type.clone(),
            old_fingerprint: h.fingerprint.clone(),
        },
        None => oryxis_ssh::HostKeyStatus::Unknown,
    }
}

#[cfg(test)]
mod known_host_status_tests {
    use super::known_host_status;
    use oryxis_core::models::known_host::KnownHost;
    use oryxis_ssh::HostKeyStatus;

    #[test]
    fn another_algorithm_on_a_pinned_endpoint_is_a_change() {
        let mut hosts = vec![KnownHost::new("web", 22, "ssh-ed25519", "SHA256:a")];
        let ask = |hosts: &[KnownHost], host, port, kind, fp| known_host_status(hosts, host, port, kind, fp);

        assert!(matches!(ask(&hosts, "web", 22, "ssh-ed25519", "SHA256:a"), HostKeyStatus::Known));
        for (kind, fp) in [("ssh-ed25519", "SHA256:x"), ("ssh-rsa", "SHA256:b")] {
            match ask(&hosts, "web", 22, kind, fp) {
                HostKeyStatus::Changed { old_key_type, old_fingerprint } => {
                    assert_eq!((old_key_type.as_str(), old_fingerprint.as_str()), ("ssh-ed25519", "SHA256:a"));
                }
                _ => panic!("{kind} {fp} must be a change"),
            }
        }
        assert!(matches!(ask(&hosts, "web", 2222, "ssh-rsa", "SHA256:b"), HostKeyStatus::Unknown));
        assert!(matches!(ask(&hosts, "db", 22, "ssh-rsa", "SHA256:b"), HostKeyStatus::Unknown));

        // Accepted once, both keys are known from then on.
        hosts.push(KnownHost::new("web", 22, "ssh-rsa", "SHA256:b"));
        assert!(matches!(ask(&hosts, "web", 22, "ssh-rsa", "SHA256:b"), HostKeyStatus::Known));
        assert!(matches!(ask(&hosts, "web", 22, "ssh-ed25519", "SHA256:a"), HostKeyStatus::Known));
    }
}
