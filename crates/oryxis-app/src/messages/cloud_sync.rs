//! The cloud sync transports (OneDrive, Dropbox, GitHub), wrapped by
//! [`crate::messages::Message::CloudSync`]. Handled by
//! `Oryxis::handle_cloud_sync` (`dispatch_cloud_sync.rs`).
//!
//! No variant carries a token: a sign-in puts its grant into the
//! provider's `SharedGrant` before it reports, and a round saves a
//! renewed one through its own vault handle.

use oryxis_sync::cloud::{Account, Provider, Repository};

#[derive(Debug, Clone)]
pub enum CloudSyncMessage {
    /// "Connect": start the provider's sign-in.
    CloudConnect(Provider),
    /// "Cancel" on a sign-in under way.
    CloudCancelSignIn(Provider),
    /// The browser sign-in's port is open; the address the browser was
    /// sent to (the card offers it again). Tagged with the sign-in's
    /// sequence, like every sign-in message.
    CloudSignInUrl(Provider, u64, String),
    /// GitHub's device flow: the code to type, and where.
    CloudDeviceCode(Provider, u64, String, String),
    /// The sign-in ended: who signed in (the grant is already in the
    /// provider's shared slot), or why not.
    CloudSignedIn(Provider, u64, Result<Account, String>),
    /// Open the sign-in page again (the browser closed, or never opened).
    CloudOpenSignInPage(Provider),
    /// "Disconnect": forget the account and its grant on this device.
    CloudDisconnect(Provider),
    /// "Sync now".
    CloudSyncNow(Provider),
    /// A round ended: records pulled, or what went wrong.
    CloudRoundFinished(Provider, Result<usize, CloudFailure>),
    /// GitHub: list the repositories the app is installed on.
    GithubLoadRepos,
    GithubReposLoaded(Result<Vec<Repository>, String>),
    /// GitHub: open the new-repository page, filled in for a private
    /// sync repository.
    GithubCreateRepo,
    /// GitHub: open the page that installs the app on repositories (or,
    /// once installed, changes which ones it reaches).
    GithubInstallApp,
    /// GitHub: the repository chosen in the picker (`owner/name`).
    GithubRepoPicked(String),
    /// List the vault folders already in the provider's place.
    CloudLoadFolders(Provider),
    /// What the listing found, for the place it listed (GitHub: the
    /// repository, so an answer for another one is dropped).
    CloudFoldersLoaded(Provider, Option<String>, Result<Vec<String>, String>),
    /// The folder field typed into: a draft, stored only when chosen.
    CloudFolderTyped(String),
    /// A folder picked among those listed for this provider, or the
    /// field's name confirmed.
    CloudFolderChosen(Provider, String),
}

/// Why a round did not get through, as the card says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudFailure {
    pub text: String,
    /// The grant is gone: the card offers "Connect" again.
    pub sign_in_again: bool,
}
