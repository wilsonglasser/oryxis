//! The sync setup assistant on Settings > Sync, wrapped by
//! [`crate::messages::Message::SyncSetup`]. Handled by
//! `Oryxis::handle_sync_setup` (`dispatch_sync_setup.rs`). The steps
//! drive the page's own messages (`SyncMessage::TransportChanged`, the
//! transports' rounds); these only move between steps.

use crate::state::SyncSetupRole;

#[derive(Debug, Clone)]
pub enum SyncSetupMessage {
    /// "Set up again" on the page: the assistant from its first step.
    SetupAgain,
    /// The first step's "Start".
    SetupBegin,
    /// First device, or joining devices that already sync.
    SetupRolePicked(SyncSetupRole),
    SetupStepBack,
    SetupStepNext,
    /// Leave the assistant for the page; it does not come back by itself.
    SkipSyncSetup,
    /// The last step's "Finish".
    FinishSyncSetup,
}
