//! The snapshot in the person's own cloud account: a OneDrive or Dropbox
//! app folder, or a GitHub repository they chose, each vault in a folder
//! of its own there ([`Target::folder`]), so one account carries several
//! vaults without their snapshots meeting.
//!
//! Nothing of Oryxis's sits in between. The person signs in with the
//! provider (OAuth for a desktop app, `oryxis_oauth`), the grant stays on
//! this device sealed in the vault, and the provider only ever holds the
//! same encrypted snapshot every other transport writes: sealed with the
//! group passphrase, so the provider reads ciphertext.
//!
//! One round for every provider ([`sync_round`]): read the snapshot and
//! the signature beside it, merge, and write back only when the vault
//! says something the remote does not (the signature is
//! [`crate::vault_signature`], the Git transport's reason: an unchanged
//! vault re-seals to different bytes, and writing them every five minutes
//! would bury GitHub's history and spend a OneDrive's version quota).
//! Every write is a compare-and-swap against what was read: a eTag
//! (OneDrive), a rev (Dropbox), a branch head (GitHub). Losing it means
//! another device wrote first, so the round starts over on top of theirs.

mod dropbox;
mod github;
mod http;
mod onedrive;
#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use oryxis_vault::VaultStore;

pub use github::{install_url, new_repository_url, Repository};

/// The snapshot's name in the app folder or the repository: the same
/// name every other transport writes.
pub const SNAPSHOT_NAME: &str = "oryxis-sync.bin";
/// Beside it, the [`crate::vault_signature`] of the vault it was built
/// from (a hash of ids and timestamps: nothing the snapshot does not
/// already hold sealed). The Git transport writes the same file.
pub const SIGNATURE_NAME: &str = "oryxis-sync.sig";

/// The longest folder name a vault may sync in. CHOSEN: long enough for
/// any vault's name, short enough for every provider's path limits.
pub const MAX_FOLDER: usize = 64;
/// The folder suggested for a vault whose name leaves nothing usable.
pub const FALLBACK_FOLDER: &str = "vault";

/// Whether `folder` may name a vault's folder: ONE path segment of
/// lower-case ASCII letters, digits, `-`, `_` and `.`, neither starting
/// nor ending with a dot (`.`, `..`, hidden names, and the trailing dot
/// OneDrive refuses), at most [`MAX_FOLDER`] bytes, and none of the
/// names OneDrive refuses (Windows' device names, with or without an
/// extension, `desktop.ini`, anything with `_vti_`). Lower case because
/// OneDrive and Dropbox fold case and GitHub does not: two devices that
/// typed `Work` and `work` must land in the same folder.
pub fn check_folder(folder: &str) -> Result<(), CloudError> {
    const DEVICE_NAMES: &[&str] = &["con", "prn", "aux", "nul"];
    let stem = folder.split('.').next().unwrap_or_default();
    let numbered_device = |prefix: &str| {
        stem.strip_prefix(prefix).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
    };
    let reserved = DEVICE_NAMES.contains(&stem)
        || numbered_device("com")
        || numbered_device("lpt")
        || folder == "desktop.ini"
        || folder.contains("_vti_");
    let valid = !folder.is_empty()
        && folder.len() <= MAX_FOLDER
        && !folder.starts_with('.')
        && !folder.ends_with('.')
        && !reserved
        && folder.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.'));
    if valid {
        Ok(())
    } else {
        Err(CloudError::Service(format!("{folder:?} is not a folder name")))
    }
}

/// A Latin letter with a diacritic, as its plain letter; anything else
/// as itself.
fn fold_latin(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => 'i',
        'ł' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ř' => 'r',
        'ś' | 'š' | 'ş' => 's',
        'ť' | 'ţ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    }
}

/// What a typed folder name becomes as it is typed: lower case, a space
/// as `-`, accents dropped, any other character left out, cut at
/// [`MAX_FOLDER`]. What the field shows is what the round uses. May
/// still fail [`check_folder`] (empty, a dot at either end).
pub fn folder_typed(input: &str) -> String {
    input
        .chars()
        .flat_map(char::to_lowercase)
        .map(fold_latin)
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.') => Some(c),
            _ => None,
        })
        .take(MAX_FOLDER)
        .collect()
}

/// The folder suggested for a vault named `name`: [`folder_typed`] with
/// runs of `-` collapsed and dots and dashes trimmed at both ends,
/// [`FALLBACK_FOLDER`] when nothing is left (a name in a script with no
/// Latin letters). Always passes [`check_folder`].
pub fn folder_from_name(name: &str) -> String {
    let mut folded = String::new();
    for c in folder_typed(name).chars() {
        if c == '-' && folded.ends_with('-') {
            continue;
        }
        folded.push(c);
    }
    let trimmed = folded.trim_matches(['-', '.']);
    if check_folder(trimmed).is_ok() { trimmed.to_owned() } else { FALLBACK_FOLDER.to_owned() }
}

/// Lost compare-and-swaps before a round gives up: the Git and WebDAV
/// transports' budget.
const WRITE_ATTEMPTS: usize = 3;
/// The largest snapshot a round reads. CHOSEN: a vault's entities are
/// kilobytes to a few megabytes; the cap only keeps a hostile or broken
/// answer from filling memory.
const MAX_SNAPSHOT: usize = 128 * 1024 * 1024;
/// The largest signature file read (a hex SHA-256).
const MAX_SIGNATURE: usize = 1024;
/// Pages a folder listing follows. CHOSEN: far past any vault count;
/// the bound only stops a loop on a server that keeps answering.
const LIST_PAGES: usize = 50;
/// An access token this close to its end is renewed first.
const RENEW_MARGIN: Duration = Duration::from_secs(120);

/// The services a vault can sync through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    OneDrive,
    Dropbox,
    GitHub,
}

impl Provider {
    pub const ALL: [Provider; 3] = [Provider::OneDrive, Provider::Dropbox, Provider::GitHub];

    /// The `sync_transport` value, and the stem of its settings keys.
    pub fn token(self) -> &'static str {
        match self {
            Provider::OneDrive => "onedrive",
            Provider::Dropbox => "dropbox",
            Provider::GitHub => "github",
        }
    }

    pub fn from_token(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.token() == token)
    }

    /// The service's own name (a brand: never translated).
    pub fn name(self) -> &'static str {
        match self {
            Provider::OneDrive => "OneDrive",
            Provider::Dropbox => "Dropbox",
            Provider::GitHub => "GitHub",
        }
    }

    /// How this provider signs a person in.
    pub fn sign_in_kind(self) -> SignInKind {
        match self {
            Provider::OneDrive | Provider::Dropbox => SignInKind::Browser,
            Provider::GitHub => SignInKind::DeviceCode,
        }
    }
}

/// The two ways a sign-in runs (see `oryxis_oauth`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInKind {
    /// The browser comes back to a loopback port with a code.
    Browser,
    /// The person types a code on the provider's page.
    DeviceCode,
}

/// Where a provider's requests go. [`Endpoints::of`] is the real
/// service; the tests point them at a server played on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub authorize: String,
    pub token: String,
    /// GitHub's device code endpoint; empty elsewhere.
    pub device: String,
    /// The API root.
    pub api: String,
    /// Dropbox's content root (downloads and uploads); the API root
    /// elsewhere.
    pub content: String,
}

impl Endpoints {
    pub fn of(provider: Provider) -> Self {
        let s = str::to_owned;
        match provider {
            Provider::OneDrive => Self {
                authorize: s("https://login.microsoftonline.com/common/oauth2/v2.0/authorize"),
                token: s("https://login.microsoftonline.com/common/oauth2/v2.0/token"),
                device: String::new(),
                api: s("https://graph.microsoft.com/v1.0"),
                content: s("https://graph.microsoft.com/v1.0"),
            },
            Provider::Dropbox => Self {
                authorize: s("https://www.dropbox.com/oauth2/authorize"),
                token: s("https://api.dropboxapi.com/oauth2/token"),
                device: String::new(),
                api: s("https://api.dropboxapi.com"),
                content: s("https://content.dropboxapi.com"),
            },
            Provider::GitHub => Self {
                authorize: String::new(),
                token: s("https://github.com/login/oauth/access_token"),
                device: s("https://github.com/login/device/code"),
                api: s("https://api.github.com"),
                content: s("https://api.github.com"),
            },
        }
    }
}

/// The app registration a provider signs in as: Oryxis's own, public
/// client ids (not secrets), baked into the build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub provider: Provider,
    pub client_id: String,
    /// GitHub's app slug, for the installation page.
    pub slug: Option<String>,
    pub endpoints: Endpoints,
}

impl App {
    /// Oryxis's registration for `provider`, `None` when this build was
    /// made without one (a fork, a local build).
    pub fn oryxis(provider: Provider) -> Option<Self> {
        let (client_id, slug) = match provider {
            Provider::OneDrive => (option_env!("ORYXIS_ONEDRIVE_CLIENT_ID"), None),
            Provider::Dropbox => (option_env!("ORYXIS_DROPBOX_APP_KEY"), None),
            Provider::GitHub => (option_env!("ORYXIS_GITHUB_CLIENT_ID"), option_env!("ORYXIS_GITHUB_APP_SLUG")),
        };
        let client_id = client_id.map(str::trim).filter(|id| !id.is_empty())?;
        // GitHub without its slug could sign in but never send the person
        // to the installation page, which the repository list needs.
        let slug = match provider {
            Provider::GitHub => Some(slug.map(str::trim).filter(|s| !s.is_empty())?.to_owned()),
            _ => None,
        };
        Some(Self { provider, client_id: client_id.to_owned(), slug, endpoints: Endpoints::of(provider) })
    }
}

/// Who the grant belongs to: the stable id that makes the sync TARGET
/// (an app folder is per account; for GitHub the repository is the
/// target and this is the person) and the name the card shows. Kept as
/// plain JSON beside the sealed grant, readable with the vault locked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
}

/// The access a sign-in granted, as this device holds it.
pub struct Grant {
    refresh_token: Option<Zeroizing<String>>,
    access_token: Option<Zeroizing<String>>,
    /// `None` = the provider gave no lifetime (GitHub without expiring
    /// tokens): the token lives until revoked. Wall-clock time, not an
    /// `Instant`: a monotonic clock stops while a laptop sleeps (Linux,
    /// macOS), and a token "still valid" after a night asleep is not.
    expires_at: Option<SystemTime>,
    /// A token the vault does not hold yet (a fresh sign-in, a rotation
    /// whose save failed): saved before it is used.
    unsaved: bool,
}

impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grant")
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "<redacted>"))
            .field("access_token", &self.access_token.as_ref().map(|_| "<redacted>"))
            .finish_non_exhaustive()
    }
}

/// What the vault keeps: the refresh token, or (only when the provider
/// gave none) the access token, which then does not expire.
#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    access_token: Option<String>,
}

impl Drop for Stored {
    fn drop(&mut self) {
        use zeroize::Zeroize as _;
        for secret in [&mut self.refresh_token, &mut self.access_token].into_iter().flatten() {
            secret.zeroize();
        }
    }
}

impl Grant {
    /// A sign-in's tokens, not saved yet.
    pub fn from_tokens(tokens: oryxis_oauth::Tokens) -> Self {
        let expires_at = tokens.expires_in.map(|lifetime| SystemTime::now() + lifetime);
        Self { refresh_token: tokens.refresh_token, access_token: Some(tokens.access_token), expires_at, unsaved: true }
    }

    /// What [`Self::stored`] wrote, read back. A refresh token is renewed
    /// on first use; a lone access token is used as is.
    pub fn from_stored(stored: &str) -> Option<Self> {
        let mut parsed: Stored = serde_json::from_str(stored).ok()?;
        let refresh_token = parsed.refresh_token.take().filter(|t| !t.is_empty()).map(Zeroizing::new);
        let access_token = match refresh_token {
            Some(_) => None,
            None => Some(Zeroizing::new(parsed.access_token.take().filter(|t| !t.is_empty())?)),
        };
        Some(Self { refresh_token, access_token, expires_at: None, unsaved: false })
    }

    /// The text the vault seals.
    pub fn stored(&self) -> Zeroizing<String> {
        let stored = match &self.refresh_token {
            Some(refresh) => Stored { refresh_token: Some(refresh.to_string()), access_token: None },
            None => Stored { refresh_token: None, access_token: self.access_token.as_deref().map(String::to_owned) },
        };
        Zeroizing::new(serde_json::to_string(&stored).unwrap_or_default())
    }

    /// Whether the vault already holds what this grant would save.
    pub fn is_saved(&self) -> bool {
        !self.unsaved
    }

    /// The vault now holds it.
    pub fn mark_saved(&mut self) {
        self.unsaved = false;
    }

    /// The access token, when it can be used as is.
    fn usable_access(&self) -> Option<Zeroizing<String>> {
        let token = self.access_token.as_ref()?;
        let fresh = match (self.expires_at, &self.refresh_token) {
            (Some(end), _) => SystemTime::now() + RENEW_MARGIN < end,
            // No lifetime and nothing to renew with: a token that does
            // not expire. No lifetime but a refresh token: one read back
            // from the vault, renewed before use.
            (None, None) => true,
            (None, Some(_)) => false,
        };
        fresh.then(|| token.clone())
    }
}

/// The grant shared between the app's state and the round or sign-in
/// task that renews it: a renewed token never rides a message.
pub type SharedGrant = Arc<Mutex<Option<Grant>>>;

/// Why a cloud round or request did not get through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudError {
    /// No account is connected on this device.
    NotConnected,
    /// The grant is gone (revoked, expired): only a new sign-in helps.
    SignInAgain,
    /// The API refused the ACCESS token (401). Not the grant's end: the
    /// round renews once and tries again; only a renewal the token
    /// endpoint refuses is [`CloudError::SignInAgain`].
    Unauthorized,
    /// The service could not be reached.
    Network(String),
    /// The repository is gone, or the grant does not reach it.
    NoAccess,
    /// Another device kept writing first.
    Busy,
    /// The service answered something the round cannot use.
    Service(String),
    /// The snapshot did not merge (a wrong passphrase, a damaged file),
    /// or the vault failed.
    Sync(String),
    /// A renewed grant could not be saved in the vault.
    Save(String),
}

impl fmt::Display for CloudError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CloudError::NotConnected => f.write_str("no account is connected"),
            CloudError::SignInAgain => f.write_str("the account's access is gone; sign in again"),
            CloudError::Unauthorized => f.write_str("the service refused the access token"),
            CloudError::Network(text) => write!(f, "unreachable: {text}"),
            CloudError::NoAccess => f.write_str("the repository is gone or out of reach"),
            CloudError::Busy => f.write_str("another device kept writing"),
            CloudError::Service(text) | CloudError::Sync(text) | CloudError::Save(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for CloudError {}

impl From<oryxis_oauth::Error> for CloudError {
    fn from(e: oryxis_oauth::Error) -> Self {
        if e.needs_sign_in() {
            return CloudError::SignInAgain;
        }
        match e {
            oryxis_oauth::Error::Network(text) => CloudError::Network(text),
            other => CloudError::Service(other.to_string()),
        }
    }
}

/// How a round reaches the provider: the app, the shared grant, and how
/// a renewed grant is saved (the round's own vault handle, BEFORE the
/// renewed token is used: GitHub retires a refresh token the moment it
/// is spent, so a renewal that is never saved is a lost sign-in).
pub struct Auth<'a> {
    pub app: &'a App,
    pub grant: &'a SharedGrant,
    pub save: &'a (dyn Fn(&str) -> Result<(), String> + Send + Sync),
}

impl Auth<'_> {
    /// A bearer token to call the API with, renewed when it is due.
    ///
    /// Renewals of one provider are SERIALIZED (`RENEWING`): GitHub and
    /// Microsoft retire a refresh token the moment it is spent, so two
    /// tasks renewing with the same one would leave the loser holding a
    /// dead token. Whoever waits re-reads the grant under the lock and
    /// takes the winner's fresh access token.
    pub async fn bearer(&self) -> Result<Zeroizing<String>, CloudError> {
        let _renewing = renewing(self.app.provider).lock().await;
        let (usable, refresh, unsaved) = {
            let slot = self.grant.lock().map_err(|_| CloudError::Save("the grant is poisoned".into()))?;
            let grant = slot.as_ref().ok_or(CloudError::NotConnected)?;
            (grant.usable_access(), grant.refresh_token.clone(), grant.unsaved)
        };
        if let Some(token) = usable {
            if unsaved {
                self.save_now()?;
            }
            return Ok(token);
        }
        let refresh = refresh.ok_or(CloudError::SignInAgain)?;
        let extra = refresh_extra(self.app.provider);
        let renewed = oryxis_oauth::token::refresh(&self.app.endpoints.token, &self.app.client_id, &refresh, &extra).await?;
        let rotated = renewed.refresh_token.as_ref().is_some_and(|new| new.as_str() != refresh.as_str());
        let access = renewed.access_token.clone();
        {
            let mut slot = self.grant.lock().map_err(|_| CloudError::Save("the grant is poisoned".into()))?;
            // Emptied meanwhile: Disconnect, which means forget it. The
            // renewal is dropped with it.
            let grant = slot.as_mut().ok_or(CloudError::NotConnected)?;
            grant.access_token = Some(renewed.access_token);
            grant.expires_at = renewed.expires_in.map(|lifetime| SystemTime::now() + lifetime);
            if rotated {
                grant.refresh_token = renewed.refresh_token;
                grant.unsaved = true;
            }
        }
        if rotated || unsaved {
            self.save_now()?;
        }
        Ok(access)
    }

    /// The API refused the access token: forget it, so the next
    /// [`Self::bearer`] renews. `false` when there is nothing to renew
    /// with (a token that was the whole grant): then the grant is over.
    pub fn forget_access(&self) -> bool {
        let Ok(mut slot) = self.grant.lock() else { return false };
        match slot.as_mut() {
            Some(grant) if grant.refresh_token.is_some() => {
                grant.access_token = None;
                grant.expires_at = None;
                true
            }
            _ => false,
        }
    }

    /// Run `call` with a bearer token; when the API refuses the token
    /// (401), renew once and run it again. A second refusal, or nothing
    /// to renew with, is the grant's end.
    async fn with_bearer<T, F, Fut>(&self, mut call: F) -> Result<T, CloudError>
    where
        F: FnMut(Zeroizing<String>) -> Fut,
        Fut: std::future::Future<Output = Result<T, CloudError>>,
    {
        let bearer = self.bearer().await?;
        match call(bearer).await {
            Err(CloudError::Unauthorized) if self.forget_access() => {
                let bearer = self.bearer().await?;
                call(bearer).await.map_err(|e| if e == CloudError::Unauthorized { CloudError::SignInAgain } else { e })
            }
            Err(CloudError::Unauthorized) => Err(CloudError::SignInAgain),
            other => other,
        }
    }

    /// Save the grant as it is now; on success it counts as saved.
    fn save_now(&self) -> Result<(), CloudError> {
        let stored = {
            let slot = self.grant.lock().map_err(|_| CloudError::Save("the grant is poisoned".into()))?;
            slot.as_ref().ok_or(CloudError::NotConnected)?.stored()
        };
        (self.save)(&stored).map_err(CloudError::Save)?;
        if let Ok(mut slot) = self.grant.lock() {
            if let Some(grant) = slot.as_mut() {
                grant.unsaved = false;
            }
        }
        Ok(())
    }
}

/// One renewal at a time per provider (see [`Auth::bearer`]).
fn renewing(provider: Provider) -> &'static tokio::sync::Mutex<()> {
    static LOCKS: [tokio::sync::Mutex<()>; 3] =
        [tokio::sync::Mutex::const_new(()), tokio::sync::Mutex::const_new(()), tokio::sync::Mutex::const_new(())];
    &LOCKS[Provider::ALL.iter().position(|p| *p == provider).unwrap_or(0)]
}

/// What a provider's refresh request needs beyond the standard.
fn refresh_extra(provider: Provider) -> Vec<(&'static str, &'static str)> {
    match provider {
        // Microsoft's v2 endpoint asks the scopes again on a refresh.
        Provider::OneDrive => vec![("scope", onedrive::SCOPE)],
        Provider::Dropbox | Provider::GitHub => Vec::new(),
    }
}

/// The account's space a vault's folder lives in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// The account's app folder (OneDrive, Dropbox).
    AppFolder,
    /// A repository, `owner/name` (GitHub).
    Repository(String),
}

/// Where a round reads and writes: a folder of the vault's own in a
/// place. Devices of one vault agree on the folder by NAME (a vault's
/// registry id is per device).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub place: Place,
    /// One segment, [`check_folder`].
    pub folder: String,
}

/// A provider together with where it reads and writes, checked once.
#[derive(Clone, Copy)]
enum Backend<'a> {
    OneDrive,
    Dropbox,
    GitHub(&'a str),
}

impl<'a> Backend<'a> {
    fn of(provider: Provider, place: &'a Place) -> Result<Self, CloudError> {
        match (provider, place) {
            (Provider::OneDrive, Place::AppFolder) => Ok(Backend::OneDrive),
            (Provider::Dropbox, Place::AppFolder) => Ok(Backend::Dropbox),
            (Provider::GitHub, Place::Repository(repo)) => {
                github::check_repo_name(repo)?;
                Ok(Backend::GitHub(repo))
            }
            (Provider::GitHub, Place::AppFolder) => Err(CloudError::NoAccess),
            (_, Place::Repository(_)) => Err(CloudError::Service("only GitHub syncs into a repository".into())),
        }
    }
}

/// A file of a vault's folder, as the provider's path below its place.
fn file_in(folder: &str, name: &str) -> String {
    format!("{folder}/{name}")
}

/// What a read found.
pub(crate) struct Remote {
    pub snapshot: Option<Vec<u8>>,
    pub signature: Option<String>,
    pub version: Version,
}

/// What a write is checked against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Version {
    /// Nothing there yet: the write may only CREATE.
    Absent,
    /// The eTag, rev or branch head the read saw.
    Tag(String),
}

/// How a write ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Wrote {
    Done,
    /// Someone wrote since the read: read again and merge.
    Conflict,
    /// A first step landed (GitHub's first commit into an empty
    /// repository): read again and finish.
    Again,
}

/// One round: read, merge, and write back under a precondition when
/// the vault holds something the remote does not. Returns how many
/// records the remote snapshot carried.
pub async fn sync_round(
    target: &Target,
    auth: &Auth<'_>,
    vault: Arc<Mutex<VaultStore>>,
    secret: [u8; 32],
    device: &str,
) -> Result<usize, CloudError> {
    let provider = auth.app.provider;
    let backend = Backend::of(provider, &target.place)?;
    check_folder(&target.folder)?;
    let folder = target.folder.as_str();
    let client = http::Client::new(auth.app)?;
    let mut conflicts = 0;
    // `Again` advances without a conflict; bounded all the same.
    for _ in 0..WRITE_ATTEMPTS * 2 {
        let remote = auth
            .with_bearer(|bearer| {
                let client = &client;
                async move {
                    match backend {
                        Backend::OneDrive => onedrive::read(client, &bearer, folder).await,
                        Backend::Dropbox => dropbox::read(client, &bearer, folder).await,
                        Backend::GitHub(repo) => github::read(client, &bearer, repo, folder).await,
                    }
                }
            })
            .await?;

        let handle = Arc::clone(&vault);
        let blob = remote.snapshot.clone();
        let (pulled, signature) = tokio::task::spawn_blocking(move || {
            let pulled = match blob {
                Some(blob) => crate::merge_snapshot(&handle, &blob, &secret).map_err(|e| CloudError::Sync(e.to_string()))?,
                None => 0,
            };
            let signature = crate::vault_signature(&handle).map_err(|e| CloudError::Sync(e.to_string()))?;
            Ok::<_, CloudError>((pulled, signature))
        })
        .await
        .map_err(|e| CloudError::Sync(format!("join: {e}")))??;

        if remote.snapshot.is_some() && remote.signature.as_deref() == Some(signature.as_str()) {
            // The remote already describes exactly this vault.
            return Ok(pulled);
        }

        let handle = Arc::clone(&vault);
        let rebuilt = tokio::task::spawn_blocking(move || {
            crate::build_full_snapshot(&handle, &secret).map_err(|e| CloudError::Sync(e.to_string()))
        })
        .await
        .map_err(|e| CloudError::Sync(format!("join: {e}")))??;

        let wrote = auth
            .with_bearer(|bearer| {
                let (client, rebuilt, signature, version) = (&client, rebuilt.clone(), &signature, &remote.version);
                async move {
                    match backend {
                        Backend::OneDrive => onedrive::write(client, &bearer, folder, rebuilt, signature, version).await,
                        Backend::Dropbox => dropbox::write(client, &bearer, folder, rebuilt, signature, version).await,
                        Backend::GitHub(repo) => github::write(client, &bearer, github::InRepo { repo, folder }, rebuilt, signature, version, device).await,
                    }
                }
            })
            .await?;
        match wrote {
            Wrote::Done => return Ok(pulled),
            Wrote::Again => {}
            Wrote::Conflict => {
                conflicts += 1;
                tracing::info!(provider = provider.token(), conflicts, "cloud sync: another device wrote first, merging again");
                if conflicts >= WRITE_ATTEMPTS {
                    return Err(CloudError::Busy);
                }
            }
        }
    }
    Err(CloudError::Busy)
}

/// Who signed in, read with the fresh grant right after the sign-in.
/// `id_token` is OneDrive's OpenID token (the account's name).
pub async fn account(app: &App, bearer: &str, id_token: Option<&str>) -> Result<Account, CloudError> {
    let client = http::Client::new(app)?;
    match app.provider {
        Provider::OneDrive => onedrive::account(&client, bearer, id_token).await,
        Provider::Dropbox => dropbox::account(&client, bearer).await,
        Provider::GitHub => github::account(&client, bearer).await,
    }
}

/// The repositories the GitHub app is installed on and the person can
/// reach, by full name.
pub async fn repositories(auth: &Auth<'_>) -> Result<Vec<Repository>, CloudError> {
    if auth.app.provider != Provider::GitHub {
        return Ok(Vec::new());
    }
    let client = http::Client::new(auth.app)?;
    auth.with_bearer(|bearer| {
        let client = &client;
        async move { github::repositories(client, &bearer).await }
    })
    .await
}

/// The vault folders already in `place`, sorted: what a second device
/// picks from, so it joins the folder the first one writes instead of
/// starting an empty one under a name its own vault suggested. In an app
/// folder every folder counts (nothing else writes there); in a
/// repository only one that holds a snapshot. Names [`check_folder`]
/// refuses are left out.
pub async fn folders(place: &Place, auth: &Auth<'_>) -> Result<Vec<String>, CloudError> {
    let backend = Backend::of(auth.app.provider, place)?;
    let client = http::Client::new(auth.app)?;
    let mut found = auth
        .with_bearer(|bearer| {
            let client = &client;
            async move {
                match backend {
                    Backend::OneDrive => onedrive::folders(client, &bearer).await,
                    Backend::Dropbox => dropbox::folders(client, &bearer).await,
                    Backend::GitHub(repo) => github::folders(client, &bearer, repo).await,
                }
            }
        })
        .await?;
    found.retain(|f| check_folder(f).is_ok());
    found.sort();
    found.dedup();
    Ok(found)
}

/// Give the grant back to the provider when it offers a way to
/// (Dropbox). Best effort: the device forgets it either way.
pub async fn revoke(app: &App, grant: &SharedGrant) {
    if app.provider != Provider::Dropbox {
        return;
    }
    let noop = |_: &str| Ok(());
    let auth = Auth { app, grant, save: &noop };
    let Ok(bearer) = auth.bearer().await else { return };
    let Ok(client) = http::Client::new(app) else { return };
    dropbox::revoke(&client, &bearer).await;
}

/// The browser sign-in's request for `app` (OneDrive, Dropbox).
pub fn authorization_request(app: &App) -> Option<oryxis_oauth::AuthorizationRequest> {
    match app.provider {
        Provider::OneDrive => Some(onedrive::authorization_request(app)),
        Provider::Dropbox => Some(dropbox::authorization_request(app)),
        Provider::GitHub => None,
    }
}
