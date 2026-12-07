//! Standalone port-forward rule entity: CRUD, the editor panel and
//! tunnel start/stop lifecycle, wrapped by [`crate::messages::Message::PortForward`].

use std::sync::Arc;
use uuid::Uuid;
use oryxis_ssh::{ForwardConn, ForwardSession};
use oryxis_core::models::port_forward_rule::ForwardKind;

#[derive(Debug, Clone)]
pub enum PortForwardMessage {
    ShowPortForwardPanel,
    HidePortForwardPanel,
    PfLabelChanged(String),
    PfKindChanged(ForwardKind),
    PfHostChanged(Uuid),
    PfListenHostChanged(String),
    PfListenPortChanged(String),
    PfTargetHostChanged(String),
    PfTargetPortChanged(String),
    PfAutoStartToggled(bool),
    SavePortForwardRule,
    EditPortForwardRule(usize),
    /// Open the card's kebab menu (Edit / Delete).
    ShowPortForwardMenu(usize),
    /// Ask first. Every affordance that removes a rule goes through
    /// here; `DeletePortForwardRule` is only ever reached by confirming.
    RequestDeletePortForwardRule(usize),
    DeletePortForwardRule(usize),
    /// Toggle a rule on: opens a dedicated PTY-less SSH session.
    StartPortForward(Uuid),
    /// Toggle a rule off: drops its `ForwardSession` (cancels the tunnel).
    StopPortForward(Uuid),
    /// The shared per-host forward connection came up (or failed), keyed
    /// by the HOST's connection id. On success every rule queued for that
    /// host attaches onto it; on failure they all fail together (one dial,
    /// one error). See `dispatch_port_forwards::PfHostConn`.
    PortForwardConnReady(Uuid, Result<ForwardConn, String>),
    /// The shared-connection dial for a host ended with neither a
    /// connection nor a surfaced error (the legacy-algorithm dialog took
    /// over): unwinds the queued rules' in-flight state so the dialog's
    /// retry can start over.
    PortForwardConnAborted(Uuid),
    /// A line the command proxy of a host's manual dial printed while the
    /// dial waits on it (host id), for the banner over the cards.
    PortForwardProxyOutput(Uuid, oryxis_ssh::ProxyOutputLine),
    /// The banner's Cancel: stop every rule waiting on that host's dial
    /// and abort the dial (host id).
    PortForwardCancelHostDial(Uuid),
    /// The legacy-algorithm dialog's retry for a shared dial (host id,
    /// initiating rule id): restarts the initiator AND every sibling
    /// rule that was queued behind the aborted dial, so a manual rule
    /// toggled on mid-dial rides the retried connection instead of
    /// silently staying off.
    PortForwardHostRetry(Uuid, Uuid),
    /// Result of a `StartPortForward` attach attempt (rule id).
    PortForwardStarted(Uuid, Result<Arc<ForwardSession>, String>),
    /// Periodic liveness sweep; drops forwards whose connection died.
    PortForwardLivenessTick,
    /// Periodic sweep that re-attempts `auto_start` rules that failed to
    /// come up (or dropped): self-heals the KeePassXC-key-not-ready and
    /// network-loss cases with a capped exponential backoff.
    PortForwardRetryTick,
    /// The agent census the retry tick asked for (sorted
    /// `<endpoint> <fingerprint>` lines, see `oryxis_ssh::agent_key_census`).
    /// A reading that differs from the previous one means the keys moved,
    /// which makes every pending rule due immediately instead of waiting
    /// out a backoff that has already climbed to its ceiling.
    PortForwardAgentCensus(Vec<String>),
    PortForwardCardHovered(usize),
    PortForwardCardUnhovered(usize),
    PortForwardSearchChanged(String),
}
