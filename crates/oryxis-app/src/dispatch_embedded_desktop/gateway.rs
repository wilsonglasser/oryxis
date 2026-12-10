//! The SSH host a remote desktop is reached through: its own dial
//! (credentials, route, algorithms) resolved once in `update`, and the
//! prompts that dial raises, bridged into the app's shared modals. The
//! embedded desktop opens a channel over it; the external launcher (VNC,
//! and the system client) binds a local port on it.

use oryxis_core::models::Connection;
use oryxis_ssh::SshEngine;

use crate::app::{Message, Oryxis, SshMessage};

/// Everything a gateway dial needs, read from the vault on the UI thread
/// and carried into the dial task.
pub(crate) struct GatewayRoute {
    /// The gateway host as dialled: group inheritance applied, the jump
    /// chain expanded.
    pub gw: Connection,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub certificate: Option<String>,
    pub resolver: Option<oryxis_ssh::ConnectionResolver>,
    pinned_agent: Option<String>,
    totp_secret: Option<String>,
    host_key_check: oryxis_ssh::HostKeyCheckCallback,
    keepalive: Option<std::time::Duration>,
    /// The command proxies this device has approved, for a dial nobody
    /// watches (a reconnect): it may run only those.
    trusted_proxy_commands: std::collections::HashSet<String>,
}

/// The prompts of one dial, before they are served: the engine's ask
/// channels and the receivers [`PromptBridges::serve`] answers them from.
/// One per dial: the shared response slots (`host_key_response_tx`,
/// `kbi_response_tx`, `proxy_command_response_tx`) are pointed at this
/// dial when it is made.
pub(crate) struct PromptBridges {
    asks: DialAsks,
    served: ServedPrompts,
}

/// What a dial asks through: the engine's three channels. The kbi one
/// also carries the remote desktop's own password question, so one modal
/// and one answer slot serve the gateway's 2FA and the desktop login.
#[derive(Clone)]
pub(crate) struct DialAsks {
    pub hk_ask: oryxis_ssh::HostKeyAskSender,
    pub kbi_ask: oryxis_ssh::KbiAskSender,
    pub pc_ask: oryxis_ssh::ProxyCommandAskSender,
}

struct ServedPrompts {
    hk_ask_rx: tokio::sync::mpsc::Receiver<(oryxis_ssh::HostKeyQuery, tokio::sync::oneshot::Sender<bool>)>,
    hk_resp_rx: tokio::sync::mpsc::Receiver<bool>,
    kbi_ask_rx: tokio::sync::mpsc::Receiver<(
        oryxis_ssh::KbiQuery,
        tokio::sync::oneshot::Sender<Option<Vec<String>>>,
    )>,
    kbi_resp_rx: tokio::sync::mpsc::Receiver<Option<Vec<String>>>,
    pc_ask_rx: tokio::sync::mpsc::Receiver<(oryxis_ssh::ProxyCommandQuery, tokio::sync::oneshot::Sender<bool>)>,
    pc_resp_rx: tokio::sync::mpsc::Receiver<bool>,
}

impl Oryxis {
    /// The saved SSH host `rd_gateway_id` names, `None` when unset; a
    /// missing or non-SSH id degrades to a direct connection with a
    /// warning (never an error), as `resolve_proxy` treats a dangling id.
    pub(crate) fn remote_desktop_gateway(&self, conn: &Connection) -> Option<Connection> {
        let gateway = super::super::dispatch_remote_desktop::resolve_rd_gateway(
            conn.rd_gateway_id,
            &self.vaults.cur().connections,
        )
        .cloned();
        if conn.rd_gateway_id.is_some() && gateway.is_none() {
            tracing::warn!(
                "remote-desktop gateway {:?} missing or not SSH; connecting directly",
                conn.rd_gateway_id
            );
        }
        gateway
    }

    /// Resolve the gateway's OWN dial (distinct from the desktop login):
    /// the same working copy every connect path dials, group inheritance
    /// (D4) plus the effective proxy, so the gateway authenticates like a
    /// tab to it would.
    pub(crate) fn gateway_route(&self, mut gw: Connection) -> GatewayRoute {
        self.apply_group_inheritance(&mut gw);
        let (password, private_key, certificate) = self.resolve_credentials(&gw);
        let pinned_agent = self.pinned_agent_public(&gw);
        let totp_secret = self
            .vaults
            .cur()
            .store
            .as_ref()
            .and_then(|v| v.get_connection_totp_secret(&gw.id).ok().flatten());
        let resolver = self.make_jump_resolver(&mut gw);
        let host_key_check = self.make_host_key_check();
        let keepalive = self.effective_keepalive(&gw);
        let trusted_proxy_commands = self.trusted_proxy_commands();
        GatewayRoute {
            gw,
            password,
            private_key,
            certificate,
            resolver,
            pinned_agent,
            totp_secret,
            host_key_check,
            keepalive,
            trusted_proxy_commands,
        }
    }

    /// Ask channels for one gateway dial, with the app's response slots
    /// pointed at it. A dial is a foreground, one-at-a-time user action
    /// (the launch queues hold the next one while this one asks), which is
    /// what the single slots assume.
    pub(crate) fn prompt_bridges(&mut self) -> PromptBridges {
        let (hk_ask, hk_ask_rx) = tokio::sync::mpsc::channel(1);
        let (hk_resp_tx, hk_resp_rx) = tokio::sync::mpsc::channel::<bool>(1);
        self.host_key_response_tx = Some(hk_resp_tx);
        let (kbi_ask, kbi_ask_rx) = tokio::sync::mpsc::channel(1);
        let (kbi_resp_tx, kbi_resp_rx) = tokio::sync::mpsc::channel::<Option<Vec<String>>>(1);
        self.kbi_response_tx = Some(kbi_resp_tx);
        let (pc_ask, pc_ask_rx) = tokio::sync::mpsc::channel(1);
        let (pc_resp_tx, pc_resp_rx) = tokio::sync::mpsc::channel::<bool>(1);
        self.proxy_command_response_tx = Some(pc_resp_tx);
        PromptBridges {
            asks: DialAsks { hk_ask, kbi_ask, pc_ask },
            served: ServedPrompts { hk_ask_rx, hk_resp_rx, kbi_ask_rx, kbi_resp_rx, pc_ask_rx, pc_resp_rx },
        }
    }
}

impl GatewayRoute {
    /// The engine for this gateway, asking through `bridges`. Person-started
    /// (a security key may be touched), strict about the host key.
    pub(crate) fn engine(&self, asks: &DialAsks) -> SshEngine {
        SshEngine::new()
            .with_host_key_check(self.host_key_check.clone())
            .with_host_key_ask(asks.hk_ask.clone())
            .with_proxy_command_ask(asks.pc_ask.clone())
            .with_kbi_ask(asks.kbi_ask.clone())
            .with_totp_secret(self.totp_secret.as_deref())
            .with_password_prompt_labels(
                crate::i18n::t("auth_password_prompt_title").to_string(),
                crate::i18n::t("password").to_string(),
            )
            .with_security_key_prompts(crate::connect_methods::security_key_prompts(None))
            .with_keepalive(self.keepalive)
            .with_address_family(self.gw.address_family)
            .with_rekey_limit_mb(self.gw.rekey_limit_mb)
            .with_pinned_agent_key(self.pinned_agent.as_deref())
            .with_strict_host_key(true)
            .with_algorithm_overrides(
                self.gw.ciphers.clone(),
                self.gw.kex.clone(),
                self.gw.macs.clone(),
                self.gw.host_key_algorithms.clone(),
            )
    }

    /// The engine for dialling this gateway again with nobody asked: a
    /// remote desktop's reconnect. No prompt reaches the person (the
    /// app's answer slots may be another dial's by then), so the host key
    /// must already be trusted, a command proxy already approved, a
    /// second factor answerable from the stored TOTP secret, and no
    /// security key is touched; anything else refuses, and the session
    /// ends asking for a Restart.
    fn unattended_engine(&self) -> SshEngine {
        SshEngine::new()
            .with_host_key_check(self.host_key_check.clone())
            .with_proxy_command_ask(oryxis_ssh::trusted_only_proxy_command_ask(self.trusted_proxy_commands.clone()))
            .with_totp_secret(self.totp_secret.as_deref())
            .with_keepalive(self.keepalive)
            .with_address_family(self.gw.address_family)
            .with_rekey_limit_mb(self.gw.rekey_limit_mb)
            .with_pinned_agent_key(self.pinned_agent.as_deref())
            .with_strict_host_key(true)
            .with_algorithm_overrides(
                self.gw.ciphers.clone(),
                self.gw.kex.clone(),
                self.gw.macs.clone(),
                self.gw.host_key_algorithms.clone(),
            )
    }

    /// The key material for the gateway's login.
    pub(crate) fn key_material(&self) -> Option<oryxis_ssh::KeyMaterial<'_>> {
        self.private_key
            .as_deref()
            .map(|pem| oryxis_ssh::KeyMaterial::new(pem, self.certificate.as_deref()))
    }
}

/// A remote desktop's way to the server through its gateway, for the
/// life of the session: the first channel comes from the user's dial,
/// every later one (a reconnect) from the same SSH connection while it
/// lives, else from a new one dialled with nobody asked
/// ([`GatewayRoute::unattended_engine`]). The dials run on the app's
/// runtime: the session's thread only waits for the stream.
#[derive(Clone)]
pub(crate) struct GatewayReopen {
    route: std::sync::Arc<GatewayRoute>,
    connection: std::sync::Arc<tokio::sync::Mutex<oryxis_ssh::ForwardConn>>,
    host: String,
    port: u16,
    runtime: tokio::runtime::Handle,
}

impl GatewayReopen {
    pub(crate) fn new(route: GatewayRoute, connection: oryxis_ssh::ForwardConn, host: String, port: u16) -> Self {
        Self {
            route: std::sync::Arc::new(route),
            connection: std::sync::Arc::new(tokio::sync::Mutex::new(connection)),
            host,
            port,
            runtime: tokio::runtime::Handle::current(),
        }
    }

    /// A new channel to the desktop. The error's kind says whether trying
    /// again may help (the network: a dial that did not get through, a
    /// desktop the gateway cannot reach yet) or not (a gateway that wants
    /// the person: its text says so).
    pub(crate) async fn open(&self) -> std::io::Result<oryxis_ssh::TunnelStream> {
        self.open_to(self.host.clone(), self.port).await
    }

    /// A new channel to `host:port` on the desktop's side of the gateway
    /// (the desktop, or the domain's KDC for Kerberos), on the same
    /// connection, redialled unattended when it is gone.
    pub(crate) async fn open_to(&self, host: String, port: u16) -> std::io::Result<oryxis_ssh::TunnelStream> {
        let this = self.clone();
        let opened = self.runtime.spawn(async move {
            let mut connection = this.connection.lock().await;
            if !connection.is_alive() {
                let route = &this.route;
                let fresh = route
                    .unattended_engine()
                    .connect_forward_conn(&route.gw, route.password.as_deref(), route.key_material(), route.resolver.as_ref())
                    .await;
                *connection = fresh.map_err(|error| {
                    let detail = format!("{}: {error}", crate::i18n::t("remote_desktop_gateway_needs_you"));
                    match error.is_network() {
                        true => std::io::Error::new(std::io::ErrorKind::ConnectionAborted, detail),
                        false => std::io::Error::other(detail),
                    }
                })?;
            }
            // The desktop not answering the gateway (rebooting) is worth
            // another try; it says so as a refusal.
            connection
                .open_tunnel(&host, port)
                .await
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::ConnectionRefused, error.to_string()))
        });
        opened.await.map_err(|error| std::io::Error::other(error.to_string()))?
    }
}

impl PromptBridges {
    /// Serve the asks for as long as the dial holds them: each becomes
    /// the shared modal's message (passed through `wrap`, so a pane's
    /// dial asks in the window that shows the pane), and the modal's
    /// answer goes back to the asker. Returns the ask channels and the
    /// serving tasks, which end when every ask channel is dropped.
    pub(crate) fn serve(
        self,
        sender: iced::futures::channel::mpsc::Sender<Message>,
        wrap: impl Fn(Message) -> Message + Clone + Send + Sync + 'static,
    ) -> (DialAsks, Vec<tokio::task::JoinHandle<()>>) {
        use iced::futures::SinkExt;
        let PromptBridges { asks, served } = self;
        let ServedPrompts { mut hk_ask_rx, mut hk_resp_rx, mut kbi_ask_rx, mut kbi_resp_rx, mut pc_ask_rx, mut pc_resp_rx } =
            served;

        let (mut hk_sender, hk_wrap) = (sender.clone(), wrap.clone());
        let hk = tokio::spawn(async move {
            while let Some((query, resp_tx)) = hk_ask_rx.recv().await {
                let _ = hk_sender.send(hk_wrap(Message::Ssh(SshMessage::SshHostKeyVerify(query)))).await;
                let accepted = hk_resp_rx.recv().await.unwrap_or(false);
                let _ = resp_tx.send(accepted);
            }
        });
        let (mut kbi_sender, kbi_wrap) = (sender.clone(), wrap.clone());
        let kbi = tokio::spawn(async move {
            while let Some((query, resp_tx)) = kbi_ask_rx.recv().await {
                let _ = kbi_sender.send(kbi_wrap(Message::Ssh(SshMessage::SshKbiPrompt(None, query)))).await;
                let answers = kbi_resp_rx.recv().await.unwrap_or(None);
                let _ = resp_tx.send(answers);
            }
        });
        let mut pc_sender = sender;
        let pc = tokio::spawn(async move {
            while let Some((query, resp_tx)) = pc_ask_rx.recv().await {
                let _ = pc_sender
                    .send(wrap(Message::Ssh(SshMessage::SshProxyCommandVerify(
                        Box::new(query),
                        crate::state::ProxyConsentMode::Ask,
                    ))))
                    .await;
                let approved = pc_resp_rx.recv().await.unwrap_or(false);
                let _ = resp_tx.send(approved);
            }
        });
        (asks, vec![hk, kbi, pc])
    }
}
