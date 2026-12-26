//! The cloud sync transports: the encrypted snapshot in the person's
//! own OneDrive or Dropbox app folder, or in a GitHub repository they
//! chose (`oryxis_sync::cloud`).
//!
//! Nothing of Oryxis's sits between this device and the provider: the
//! sign-in is OAuth for a desktop app (the browser comes back to a
//! loopback port, or the person types a code on GitHub's page), the
//! grant is sealed in the vault (`set_sync_cloud_grant`), and the
//! provider receives the same ciphertext every snapshot transport
//! writes. A grant never rides a message: the sign-in task puts it in
//! the provider's `SharedGrant`, and a round that renews it saves it
//! through its own vault handle before using it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use iced::Task;
use oryxis_sync::cloud::{self, App, Auth, CloudError, Grant, Place, Provider, Target};
use oryxis_vault::VaultStore;

use crate::app::{CloudSyncMessage, Message, Oryxis};
use crate::dispatch_sync::SyncRoundTrigger;
use crate::i18n::t;
use crate::messages::CloudFailure;
use crate::state::CloudSignIn;

/// The plain settings row holding who a provider's grant belongs to
/// (`oryxis_sync::cloud::Account` as JSON). Spelled out per provider so
/// the settings scope test sees every key.
pub(crate) fn account_key(provider: Provider) -> &'static str {
    match provider {
        Provider::OneDrive => "sync_onedrive_account",
        Provider::Dropbox => "sync_dropbox_account",
        Provider::GitHub => "sync_github_account",
    }
}

/// GitHub's chosen repository (`owner/name`).
pub(crate) const GITHUB_REPO_KEY: &str = "sync_github_repo";

/// The vault's own folder in the app folder or the repository, once
/// chosen (`oryxis_sync::cloud::check_folder`); absent = not chosen yet.
pub(crate) const CLOUD_FOLDER_KEY: &str = "sync_cloud_folder";
/// Where that folder was chosen (`sync_targets::cloud_place_key`).
pub(crate) const CLOUD_FOLDER_PLACE_KEY: &str = "sync_cloud_folder_place";

/// Whether a listing settles a folder not chosen in this place yet (a
/// suggestion, a draft, or one chosen in another place): a valid name,
/// and the place holds no vault folder yet or one by that very name.
/// Anything else is the person's pick (another device of this vault may
/// write under a name this device's vault did not suggest).
fn listing_settles(settled: bool, folder: &str, listed: &Result<Vec<String>, String>) -> bool {
    !settled
        && cloud::check_folder(folder).is_ok()
        && matches!(listed, Ok(found) if found.is_empty() || found.iter().any(|f| f == folder))
}

/// A provider's name in a sentence ("Connect {provider}").
fn named(key: &str, provider: Provider) -> String {
    t(key).replace("{provider}", provider.name())
}

/// What a sign-in failure says.
fn describe_sign_in(provider: Provider, error: &oryxis_oauth::Error) -> String {
    match error {
        oryxis_oauth::Error::TimedOut => t("cloud_sync_signin_timeout").to_string(),
        oryxis_oauth::Error::Refused { code, .. } if code == "access_denied" => named("cloud_sync_signin_denied", provider),
        other => t("cloud_sync_signin_failed").replace("{error}", &other.to_string()),
    }
}

/// What a round's failure says, and whether only a new sign-in helps.
fn describe_round(provider: Provider, error: CloudError) -> CloudFailure {
    let sign_in_again = error == CloudError::SignInAgain;
    let text = match error {
        CloudError::NotConnected => named("cloud_sync_not_connected", provider),
        CloudError::SignInAgain | CloudError::Unauthorized => named("cloud_sync_sign_in_again", provider),
        CloudError::Network(e) => named("cloud_sync_unreachable", provider).replace("{error}", &e),
        CloudError::NoAccess if provider == Provider::GitHub => t("github_sync_repo_gone").to_string(),
        CloudError::NoAccess => named("cloud_sync_no_access", provider),
        CloudError::Busy => t("cloud_sync_busy").to_string(),
        CloudError::Service(e) => named("cloud_sync_refused", provider).replace("{error}", &e),
        // The merge's own words: the passphrase recovery hint reads them.
        CloudError::Sync(e) => e,
        CloudError::Save(e) => t("cloud_sync_save_failed").replace("{error}", &e),
    };
    CloudFailure { text, sign_in_again }
}

/// A vault handle of the task's own, unlocked on a worker (Argon2id is
/// about a second): the round merges through it, and a renewed grant is
/// saved through it.
async fn own_vault(db_path: PathBuf, master_password: Option<zeroize::Zeroizing<String>>) -> Result<Arc<Mutex<VaultStore>>, String> {
    tokio::task::spawn_blocking(move || {
        let mut vault = VaultStore::open(&db_path).map_err(|e| e.to_string())?;
        match master_password.as_deref() {
            Some(pw) => vault.unlock(pw).map_err(|e| e.to_string())?,
            None => vault.open_without_password().map_err(|e| e.to_string())?,
        }
        Ok::<_, String>(Arc::new(Mutex::new(vault)))
    })
    .await
    .map_err(|e| format!("join: {e}"))?
}

/// The saver a task hands `Auth`: the grant sealed in the vault the task
/// opened.
fn saver(vault: Arc<Mutex<VaultStore>>, provider: Provider) -> impl Fn(&str) -> Result<(), String> + Send + Sync {
    move |stored: &str| {
        vault
            .lock()
            .map_err(|_| "the vault handle is poisoned".to_string())?
            .set_sync_cloud_grant(provider.token(), stored)
            .map_err(|e| e.to_string())
    }
}

impl Oryxis {
    pub(crate) fn handle_cloud_sync(&mut self, message: CloudSyncMessage) -> Task<Message> {
        match message {
            CloudSyncMessage::CloudConnect(provider) => return self.start_cloud_sign_in(provider),
            CloudSyncMessage::CloudCancelSignIn(provider) => {
                let form = self.vaults.cur_mut().sync.cloud_mut(provider);
                form.end_sign_in();
                form.sign_in_error = None;
            }
            CloudSyncMessage::CloudSignInUrl(provider, seq, url) => {
                let form = self.vaults.cur_mut().sync.cloud_mut(provider);
                if form.sign_in_seq == seq {
                    if let Err(e) = crate::util::open_in_browser(&url) {
                        tracing::warn!("cloud sync: the browser did not open: {e}");
                    }
                    form.sign_in = CloudSignIn::Browser { url };
                }
            }
            CloudSyncMessage::CloudDeviceCode(provider, seq, code, uri) => {
                let form = self.vaults.cur_mut().sync.cloud_mut(provider);
                if form.sign_in_seq == seq {
                    if let Err(e) = crate::util::open_in_browser(&uri) {
                        tracing::warn!("cloud sync: the browser did not open: {e}");
                    }
                    form.sign_in = CloudSignIn::Device { code, uri };
                }
            }
            CloudSyncMessage::CloudSignedIn(provider, seq, result) => {
                if self.vaults.cur().sync.cloud(provider).sign_in_seq != seq {
                    return Task::none();
                }
                return self.finish_cloud_sign_in(provider, result);
            }
            CloudSyncMessage::CloudOpenSignInPage(provider) => {
                let page = match &self.vaults.cur().sync.cloud(provider).sign_in {
                    CloudSignIn::Browser { url } => Some(url.clone()),
                    CloudSignIn::Device { uri, .. } => Some(uri.clone()),
                    CloudSignIn::Idle | CloudSignIn::Starting => None,
                };
                if let Some(page) = page
                    && let Err(e) = crate::util::open_in_browser(&page)
                {
                    tracing::warn!("cloud sync: the browser did not open: {e}");
                }
            }
            CloudSyncMessage::CloudDisconnect(provider) => return self.forget_cloud_account(provider),
            CloudSyncMessage::CloudSyncNow(provider) => {
                return self.run_cloud_sync_round(provider, SyncRoundTrigger::Manual);
            }
            CloudSyncMessage::CloudRoundFinished(provider, result) => {
                self.vaults.cur_mut().sync.cloud_mut(provider).in_progress = false;
                // Store the key that sealed this round's snapshot, or
                // drop it: either way the armed key is spent here.
                self.settle_sync_passphrase(result.is_ok());
                if result.is_ok() {
                    // The round merged on its own vault handle, so the
                    // in-memory lists are stale until this.
                    self.load_data_from_vault();
                }
                if let Err(failure) = &result
                    && failure.sign_in_again
                {
                    // The grant is dead: the card offers Connect again.
                    self.drop_cloud_grant(provider);
                }
                // A round that went through wrote this vault's folder: the
                // listing holds it from now on without asking again.
                if result.is_ok() {
                    let folder = self.vaults.cur().sync.cloud_folder.clone();
                    if let Some(Ok(found)) = &mut self.vaults.cur_mut().sync.cloud_mut(provider).folders
                        && !found.contains(&folder)
                    {
                        found.push(folder);
                        found.sort();
                    }
                }
                self.vaults.cur_mut().sync.last_pulled = result.as_ref().ok().copied();
                self.vaults.cur_mut().sync.cloud_mut(provider).status = Some(match result {
                    Ok(pulled) => Ok(t("snapshot_sync_ok").replace("{n}", &pulled.to_string())),
                    Err(failure) => Err(failure.text),
                });
            }
            CloudSyncMessage::GithubLoadRepos => return self.load_github_repos(),
            CloudSyncMessage::CloudLoadFolders(provider) => return self.load_cloud_folders(provider),
            CloudSyncMessage::CloudFoldersLoaded(provider, repo, result) => {
                return self.cloud_folders_loaded(provider, repo, result);
            }
            CloudSyncMessage::CloudFolderTyped(typed) => {
                // A draft: nothing is stored and no round runs on it
                // until it is chosen (a half-typed name never becomes a
                // folder).
                let sync = &mut self.vaults.cur_mut().sync;
                sync.cloud_folder = cloud::folder_typed(&typed);
                sync.cloud_folder_saved = false;
                for provider in Provider::ALL {
                    sync.cloud_mut(provider).status = None;
                }
            }
            CloudSyncMessage::CloudFolderChosen(provider, folder) => {
                self.settle_cloud_folder(provider, folder);
                // Chosen while "Sync now" waited on it: go.
                if std::mem::take(&mut self.vaults.cur_mut().sync.cloud_mut(provider).round_after_listing)
                    && self.cloud_folder_settled(provider)
                {
                    return self.run_cloud_sync_round(provider, SyncRoundTrigger::Manual);
                }
            }
            CloudSyncMessage::GithubReposLoaded(result) => {
                let form = &mut self.vaults.cur_mut().sync.github;
                form.repos_loading = false;
                // Found what the trip to GitHub was for: the next return
                // to the window lists nothing again.
                if result.as_ref().is_ok_and(|repos| !repos.is_empty()) {
                    form.repos_on_return = false;
                }
                // One repository and none chosen: that one, which is the
                // only answer the picker could get.
                let only = match &result {
                    Ok(repos) if repos.len() == 1 && form.repo.is_empty() => Some(repos[0].full_name.clone()),
                    _ => None,
                };
                form.repos = Some(result);
                if let Some(repo) = only {
                    return self.pick_github_repo(repo);
                }
            }
            CloudSyncMessage::GithubRepoPicked(repo) => return self.pick_github_repo(repo),
            CloudSyncMessage::GithubCreateRepo => {
                self.vaults.cur_mut().sync.github.repos_on_return = true;
                return Task::done(Message::OpenUrl(cloud::new_repository_url()));
            }
            CloudSyncMessage::GithubInstallApp => {
                let Some(slug) = App::oryxis(Provider::GitHub).and_then(|app| app.slug) else {
                    return Task::none();
                };
                self.vaults.cur_mut().sync.github.repos_on_return = true;
                return Task::done(Message::OpenUrl(cloud::install_url(&slug)));
            }
        }
        Task::none()
    }

    /// A repository chosen: its own vault folders are listed (the last
    /// repository's mean nothing here).
    fn pick_github_repo(&mut self, repo: String) -> Task<Message> {
        let form = &mut self.vaults.cur_mut().sync.github;
        if form.repo == repo {
            return Task::none();
        }
        form.repo = repo.clone();
        form.status = None;
        form.folders = None;
        form.folders_loading = false;
        if let Some(vault) = &self.vaults.cur().store {
            let _ = vault.set_setting(GITHUB_REPO_KEY, &repo);
        }
        self.load_cloud_folders(Provider::GitHub)
    }

    /// `provider`'s place as one key (`sync_targets::cloud_place_key`).
    fn cloud_place_key(&self, provider: Provider) -> Option<String> {
        let form = self.vaults.cur().sync.cloud(provider);
        let account = form.account.as_ref().map(|a| a.id.as_str()).unwrap_or_default();
        crate::sync_targets::cloud_place_key(provider.token(), account, &self.vaults.cur().sync.github.repo)
    }

    /// Whether the folder shown is the one CHOSEN for `provider`'s place
    /// now: chosen, and chosen in this account or repository.
    pub(crate) fn cloud_folder_settled(&self, provider: Provider) -> bool {
        let sync = &self.vaults.cur().sync;
        sync.cloud_folder_saved && self.cloud_place_key(provider).is_some_and(|place| place == sync.cloud_folder_place)
    }

    /// Choose `folder` for `provider`'s place: stored with the place, so
    /// another account or repository asks again. An invalid name, or no
    /// place yet, chooses nothing.
    fn settle_cloud_folder(&mut self, provider: Provider, folder: String) {
        let Some(place) = self.cloud_place_key(provider) else { return };
        if cloud::check_folder(&folder).is_err() {
            return;
        }
        let sync = &mut self.vaults.cur_mut().sync;
        sync.cloud_folder = folder.clone();
        sync.cloud_folder_saved = true;
        sync.cloud_folder_place = place.clone();
        for provider in Provider::ALL {
            sync.cloud_mut(provider).status = None;
        }
        if let Some(vault) = &self.vaults.cur().store {
            let _ = vault.set_setting(CLOUD_FOLDER_KEY, &folder);
            let _ = vault.set_setting(CLOUD_FOLDER_PLACE_KEY, &place);
        }
    }

    /// Where `provider` keeps vault folders for this vault: the app
    /// folder, or GitHub's chosen repository (`None` until chosen).
    fn cloud_place(&self, provider: Provider) -> Option<Place> {
        match provider {
            Provider::OneDrive | Provider::Dropbox => Some(Place::AppFolder),
            Provider::GitHub => {
                let repo = self.vaults.cur().sync.github.repo.trim().to_string();
                (!repo.is_empty()).then_some(Place::Repository(repo))
            }
        }
    }

    /// List the vault folders already in `provider`'s place.
    fn load_cloud_folders(&mut self, provider: Provider) -> Task<Message> {
        let Some(app) = App::oryxis(provider) else {
            return Task::none();
        };
        let form = self.vaults.cur().sync.cloud(provider);
        if !form.connected() || form.folders_loading {
            return Task::none();
        }
        let Some(place) = self.cloud_place(provider) else {
            return Task::none();
        };
        let Some(vault) = &self.vaults.cur().store else {
            return Task::none();
        };
        let db_path = vault.db_path().to_path_buf();
        let master_password = self.vaults.cur().master_password.clone();
        let grant = Arc::clone(&form.grant);
        let repo = match &place {
            Place::Repository(repo) => Some(repo.clone()),
            Place::AppFolder => None,
        };
        self.vaults.cur_mut().sync.cloud_mut(provider).folders_loading = true;
        Task::perform(
            async move {
                let vault = own_vault(db_path, master_password).await?;
                let save = saver(vault, provider);
                let auth = Auth { app: &app, grant: &grant, save: &save };
                cloud::folders(&place, &auth).await.map_err(|e| describe_round(provider, e).text)
            },
            move |result| Message::CloudSync(CloudSyncMessage::CloudFoldersLoaded(provider, repo.clone(), result)),
        )
    }

    /// The listing came back. A folder only SUGGESTED is settled here
    /// when nothing can go wrong with it: the place holds no vault folder
    /// yet, or holds one by that very name. Otherwise the card asks the
    /// person to pick (another device of this vault may write under a
    /// name this device's vault name did not suggest).
    fn cloud_folders_loaded(&mut self, provider: Provider, repo: Option<String>, result: Result<Vec<String>, String>) -> Task<Message> {
        if provider == Provider::GitHub && repo.as_deref() != Some(self.vaults.cur().sync.github.repo.trim()) {
            // The answer for a repository no longer chosen.
            self.vaults.cur_mut().sync.github.folders_loading = false;
            return Task::none();
        }
        let settles = listing_settles(self.cloud_folder_settled(provider), &self.vaults.cur().sync.cloud_folder, &result);
        let failed = result.as_ref().err().cloned();
        let form = self.vaults.cur_mut().sync.cloud_mut(provider);
        form.folders_loading = false;
        form.folders = Some(result);
        let waiting = std::mem::take(&mut form.round_after_listing);
        if settles {
            let folder = self.vaults.cur().sync.cloud_folder.clone();
            self.settle_cloud_folder(provider, folder);
        }
        if !waiting {
            return Task::none();
        }
        if self.cloud_folder_settled(provider) {
            return self.run_cloud_sync_round(provider, SyncRoundTrigger::Manual);
        }
        let text = failed.unwrap_or_else(|| t("cloud_sync_folder_unsettled").to_string());
        self.vaults.cur_mut().sync.cloud_mut(provider).status = Some(Err(text));
        Task::none()
    }

    /// Start `provider`'s sign-in: the browser for OneDrive and Dropbox,
    /// a device code for GitHub. One task streams the steps; dropping it
    /// (Cancel, a lock, a new sign-in) closes the port or stops the poll.
    fn start_cloud_sign_in(&mut self, provider: Provider) -> Task<Message> {
        let form = self.vaults.cur_mut().sync.cloud_mut(provider);
        form.end_sign_in();
        form.sign_in_error = None;
        let Some(app) = App::oryxis(provider) else {
            form.sign_in_error = Some(named("cloud_sync_unavailable", provider));
            return Task::none();
        };
        form.sign_in = CloudSignIn::Starting;
        let seq = form.sign_in_seq;
        let grant = Arc::clone(&form.grant);
        let page = oryxis_oauth::Page {
            done: t("cloud_sync_page_done").to_string(),
            failed: t("cloud_sync_page_failed").to_string(),
        };
        let stream = iced::stream::channel::<Message>(8, move |mut sender: iced::futures::channel::mpsc::Sender<Message>| async move {
            use iced::futures::SinkExt as _;
            let wrap = |m| Message::CloudSync(m);
            let tokens = match provider.sign_in_kind() {
                cloud::SignInKind::Browser => {
                    let pending = match cloud::authorization_request(&app) {
                        Some(request) => request.begin().await,
                        None => Err(oryxis_oauth::Error::Other("no browser sign-in".into())),
                    };
                    match pending {
                        Ok(pending) => {
                            let url = pending.url().to_owned();
                            let _ = sender.send(wrap(CloudSyncMessage::CloudSignInUrl(provider, seq, url))).await;
                            pending.finish(&page).await
                        }
                        Err(e) => Err(e),
                    }
                }
                cloud::SignInKind::DeviceCode => {
                    match oryxis_oauth::device::start(&app.endpoints.device, &app.client_id, None).await {
                        Ok(code) => {
                            let shown = CloudSyncMessage::CloudDeviceCode(provider, seq, code.user_code.clone(), code.verification_uri.clone());
                            let _ = sender.send(wrap(shown)).await;
                            code.poll(&app.endpoints.token, &app.client_id).await
                        }
                        Err(e) => Err(e),
                    }
                }
            };
            let result = match tokens {
                Err(e) => Err(describe_sign_in(provider, &e)),
                Ok(tokens) => {
                    let id_token = tokens.id_token.as_deref().map(String::as_str);
                    match cloud::account(&app, &tokens.access_token, id_token).await {
                        Ok(account) => {
                            // The grant goes where the app reads it; only
                            // who signed in rides the message.
                            if let Ok(mut slot) = grant.lock() {
                                *slot = Some(Grant::from_tokens(tokens));
                            }
                            Ok(account)
                        }
                        Err(e) => Err(describe_round(provider, e).text),
                    }
                }
            };
            let _ = sender.send(wrap(CloudSyncMessage::CloudSignedIn(provider, seq, result))).await;
        });
        let (task, handle) = Task::stream(stream).abortable();
        self.vaults.cur_mut().sync.cloud_mut(provider).sign_in_task = Some(handle.abort_on_drop());
        task
    }

    /// Keep what a finished sign-in left: the grant sealed in the vault,
    /// who it belongs to in plain beside it.
    fn finish_cloud_sign_in(&mut self, provider: Provider, result: Result<cloud::Account, String>) -> Task<Message> {
        let form = self.vaults.cur_mut().sync.cloud_mut(provider);
        form.end_sign_in();
        let account = match result {
            Ok(account) => account,
            Err(e) => {
                form.sign_in_error = Some(e);
                return Task::none();
            }
        };
        let stored = form.grant.lock().ok().and_then(|g| g.as_ref().map(Grant::stored));
        let mut saved = Ok(());
        if let Some(vault) = &self.vaults.cur().store {
            if let Some(stored) = &stored {
                saved = vault.set_sync_cloud_grant(provider.token(), stored).map_err(|e| e.to_string());
            }
            if let Ok(json) = serde_json::to_string(&account) {
                let _ = vault.set_setting(account_key(provider), &json);
            }
        }
        let form = self.vaults.cur_mut().sync.cloud_mut(provider);
        match saved {
            Ok(()) => {
                if let Ok(mut slot) = form.grant.lock()
                    && let Some(grant) = slot.as_mut()
                {
                    grant.mark_saved();
                }
                form.sign_in_error = None;
            }
            // Still usable this session; the next round saves it again.
            Err(e) => form.sign_in_error = Some(t("cloud_sync_save_failed").replace("{error}", &e)),
        }
        form.account = Some(account);
        form.status = None;
        form.folders = None;
        if provider == Provider::GitHub {
            return self.load_github_repos();
        }
        self.load_cloud_folders(provider)
    }

    /// Drop a dead grant: memory and vault. The account stays named so
    /// the card says who to sign in as again.
    fn drop_cloud_grant(&mut self, provider: Provider) {
        if let Ok(mut slot) = self.vaults.cur().sync.cloud(provider).grant.lock() {
            *slot = None;
        }
        if let Some(vault) = &self.vaults.cur().store {
            let _ = vault.set_sync_cloud_grant(provider.token(), "");
        }
    }

    /// "Disconnect": end a sign-in, give the grant back where the
    /// provider offers a way (Dropbox), and forget it and the account on
    /// this device.
    fn forget_cloud_account(&mut self, provider: Provider) -> Task<Message> {
        let form = self.vaults.cur_mut().sync.cloud_mut(provider);
        form.end_sign_in();
        form.sign_in_error = None;
        form.status = None;
        form.account = None;
        form.folders = None;
        form.round_after_listing = false;
        if provider == Provider::GitHub {
            form.repos = None;
            form.repos_on_return = false;
        }
        let taken = form.grant.lock().ok().and_then(|mut g| g.take());
        if let Some(vault) = &self.vaults.cur().store {
            let _ = vault.set_sync_cloud_grant(provider.token(), "");
            let _ = vault.set_setting(account_key(provider), "");
        }
        match (taken, App::oryxis(provider)) {
            (Some(grant), Some(app)) => {
                let grant = Arc::new(Mutex::new(Some(grant)));
                Task::perform(async move { cloud::revoke(&app, &grant).await }, |()| Message::NoOp)
            }
            _ => Task::none(),
        }
    }

    /// The window came back: a GitHub page opened from the card (a new
    /// repository, the app's installation) may have changed what the app
    /// reaches, so list the repositories again.
    pub(crate) fn github_repos_on_return(&mut self) -> Task<Message> {
        if !self.vaults.cur().sync.github.repos_on_return {
            return Task::none();
        }
        self.load_github_repos()
    }

    /// List the repositories the GitHub app is installed on.
    fn load_github_repos(&mut self) -> Task<Message> {
        let Some(app) = App::oryxis(Provider::GitHub) else {
            return Task::none();
        };
        if !self.vaults.cur().sync.github.connected() || self.vaults.cur().sync.github.repos_loading {
            return Task::none();
        }
        let Some(vault) = &self.vaults.cur().store else {
            return Task::none();
        };
        let db_path = vault.db_path().to_path_buf();
        let master_password = self.vaults.cur().master_password.clone();
        let grant = Arc::clone(&self.vaults.cur().sync.github.grant);
        self.vaults.cur_mut().sync.github.repos_loading = true;
        Task::perform(
            async move {
                let vault = own_vault(db_path, master_password).await?;
                let save = saver(vault, Provider::GitHub);
                let auth = Auth { app: &app, grant: &grant, save: &save };
                cloud::repositories(&auth).await.map_err(|e| describe_round(Provider::GitHub, e).text)
            },
            |result| Message::CloudSync(CloudSyncMessage::GithubReposLoaded(result)),
        )
    }

    /// One round with `provider`. Checks everything while holding
    /// `&self`, then does the network and vault work off-thread.
    pub(crate) fn run_cloud_sync_round(&mut self, provider: Provider, trigger: SyncRoundTrigger) -> Task<Message> {
        if self.vaults.cur().sync.cloud(provider).in_progress || !self.sync_round_allowed() {
            return Task::none();
        }
        let fail = |this: &mut Self, text: String| {
            this.vaults.cur_mut().sync.cloud_mut(provider).status = Some(Err(text));
            Task::none()
        };
        let Some(app) = App::oryxis(provider) else {
            return fail(self, named("cloud_sync_unavailable", provider));
        };
        if !self.vaults.cur().sync.cloud(provider).connected() {
            return fail(self, named("cloud_sync_not_connected", provider));
        }
        let Some(place) = self.cloud_place(provider) else {
            return fail(self, t("github_sync_no_repo").to_string());
        };
        let folder = self.vaults.cur().sync.cloud_folder.clone();
        if cloud::check_folder(&folder).is_err() {
            return fail(self, t("cloud_sync_folder_invalid").to_string());
        }
        if !self.cloud_folder_settled(provider) {
            // Not chosen in this place: look at what it holds first. The
            // listing settles it (or asks), then this round runs.
            if trigger != SyncRoundTrigger::Manual {
                return Task::none();
            }
            let listed = self.vaults.cur().sync.cloud(provider).folders.clone();
            if let Some(Ok(found)) = listed
                && !found.is_empty()
                && !found.contains(&folder)
            {
                return fail(self, t("cloud_sync_folder_unsettled").to_string());
            }
            self.vaults.cur_mut().sync.cloud_mut(provider).round_after_listing = true;
            self.vaults.cur_mut().sync.cloud_mut(provider).folders = None;
            return self.load_cloud_folders(provider);
        }
        let target = Target { place, folder };
        // Another vault syncing with the same target would merge into
        // this one (`sync_targets`).
        if let Some(other) = self.sync_target_taken_by() {
            return fail(self, Self::sync_target_taken_text(&other));
        }
        let Some(vault) = &self.vaults.cur().store else {
            return Task::none();
        };
        let Some(key) = self.sync_round_passphrase(trigger) else {
            return fail(self, t("sftp_sync_no_passphrase").to_string());
        };
        let db_path = vault.db_path().to_path_buf();
        let master_password = self.vaults.cur().master_password.clone();
        // Same fallback as the Git transport: the commit names a device.
        let device = if self.device_prefs.sync_device_name.trim().is_empty() {
            "oryxis-device".to_string()
        } else {
            self.device_prefs.sync_device_name.clone()
        };
        let grant = Arc::clone(&self.vaults.cur().sync.cloud(provider).grant);
        let form = self.vaults.cur_mut().sync.cloud_mut(provider);
        form.in_progress = true;
        form.status = None;
        // Remember what seals this snapshot, so the commit at the end
        // writes that key and not whatever the field holds by then.
        let passphrase = self.arm_round_passphrase(key);
        Task::perform(
            async move {
                let secret = tokio::task::spawn_blocking(move || {
                    oryxis_vault::derive_sync_secret(&passphrase).map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|e| Err(format!("join: {e}")))
                .map_err(|text| CloudFailure { text, sign_in_again: false })?;
                let vault = own_vault(db_path, master_password)
                    .await
                    .map_err(|text| CloudFailure { text, sign_in_again: false })?;
                let save = saver(Arc::clone(&vault), provider);
                let auth = Auth { app: &app, grant: &grant, save: &save };
                cloud::sync_round(&target, &auth, vault, secret, &device)
                    .await
                    .map_err(|e| describe_round(provider, e))
            },
            move |result| Message::CloudSync(CloudSyncMessage::CloudRoundFinished(provider, result)),
        )
    }

    /// Lock: no sign-in survives it (its port, its poll, its code on
    /// screen). The grant stays, like the WebDAV password: a round that
    /// renewed it concurrently must still be able to save the rotated
    /// token (an emptied slot means Disconnect, and the renewal is
    /// dropped with it), and no round runs while the vault is locked.
    pub(crate) fn sweep_cloud_sync(&mut self) {
        for provider in Provider::ALL {
            let form = self.vaults.cur_mut().sync.cloud_mut(provider);
            form.end_sign_in();
            form.sign_in_error = None;
        }
    }

    /// Boot / unlock: read each provider's account, grant and (GitHub)
    /// repository. A grant already in memory that matches the vault's is
    /// KEPT: its access token is still good, and dropping it would renew
    /// on every round (a rotation each time on GitHub).
    pub(crate) fn load_cloud_sync(&mut self) {
        let Some(vault) = &self.vaults.cur().store else { return };
        let mut read = Vec::new();
        for provider in Provider::ALL {
            let account = vault
                .get_setting(account_key(provider))
                .ok()
                .flatten()
                .filter(|v| !v.is_empty())
                .and_then(|json| serde_json::from_str::<cloud::Account>(&json).ok());
            // A locked vault reads nothing (`None`): memory stays as it is.
            let grant = vault.get_sync_cloud_grant(provider.token()).ok();
            read.push((provider, account, grant));
        }
        let repo = vault.get_setting(GITHUB_REPO_KEY).ok().flatten().unwrap_or_default();
        let folder = vault
            .get_setting(CLOUD_FOLDER_KEY)
            .ok()
            .flatten()
            .filter(|f| cloud::check_folder(f).is_ok());
        let place = vault.get_setting(CLOUD_FOLDER_PLACE_KEY).ok().flatten().unwrap_or_default();
        for (provider, account, grant) in read {
            let form = self.vaults.cur_mut().sync.cloud_mut(provider);
            form.account = account;
            let Some(stored) = grant else { continue };
            if let Ok(mut slot) = form.grant.lock() {
                let same = match (&*slot, &stored) {
                    (Some(held), Some(stored)) => held.stored().as_str() == stored.as_str(),
                    _ => false,
                };
                if !same {
                    *slot = stored.as_deref().and_then(Grant::from_stored);
                }
            }
        }
        self.vaults.cur_mut().sync.github.repo = repo;
        // Not chosen yet: the vault's name suggests one.
        let suggested = cloud::folder_from_name(&self.vault_name(self.vaults.cur().id));
        let sync = &mut self.vaults.cur_mut().sync;
        sync.cloud_folder_saved = folder.is_some();
        sync.cloud_folder = folder.unwrap_or(suggested);
        sync.cloud_folder_place = place;
    }
}

#[cfg(test)]
mod tests {
    use super::listing_settles;

    #[test]
    fn only_an_empty_place_or_the_same_name_settles_a_suggestion() {
        let none: Result<Vec<String>, String> = Ok(Vec::new());
        let theirs: Result<Vec<String>, String> = Ok(vec!["pessoal".into(), "work".into()]);
        assert!(listing_settles(false, "personal", &none), "nothing there: the suggestion is the folder");
        assert!(listing_settles(false, "work", &theirs), "the same name: joined");
        assert!(!listing_settles(false, "personal", &theirs), "other folders: the person picks");
        assert!(!listing_settles(false, "personal", &Err("offline".into())), "no listing settles nothing");
        assert!(!listing_settles(false, ".bad", &none), "an invalid name is never stored");
        assert!(!listing_settles(true, "work", &theirs), "a folder chosen here is not settled again");
    }
}
