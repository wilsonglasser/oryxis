//! Where a snapshot transport syncs, as one comparable key, and whether
//! another vault already syncs there (`MULTI_VAULT_SPEC.md` § 8).
//!
//! Two vaults pointed at the same folder, Git remote, WebDAV URL, SFTP
//! file, or the same vault folder of a cloud account's app folder or a
//! GitHub repository would merge into each other: each round reads the other vault's
//! records out of the shared snapshot and writes them into its own. So
//! a round (and turning sync on) is refused while another registered
//! vault with sync ON uses the same target, read from that vault's file
//! when it is not open (the settings are plaintext, readable locked).

use uuid::Uuid;

/// The setting rows a vault's target is read from.
const TARGET_KEYS: &[&str] = &[
    "sync_enabled",
    "sync_transport",
    "sync_folder_path",
    "sync_git_remote",
    "sync_webdav_url",
    "sync_onedrive_account",
    "sync_dropbox_account",
    "sync_github_repo",
    "sync_cloud_folder",
    "sync_cloud_folder_place",
    "sync_sftp_host_id",
    "sync_sftp_remote_path",
];

/// What decides a snapshot transport's target, as configured.
#[derive(Debug, Default, Clone)]
pub(crate) struct TargetConfig {
    pub transport: String,
    pub folder_path: String,
    pub git_remote: String,
    pub webdav_url: String,
    /// The account id of a OneDrive / Dropbox grant (the target is a
    /// folder of its app folder).
    pub onedrive_account: String,
    pub dropbox_account: String,
    /// GitHub's repository, `owner/name`.
    pub github_repo: String,
    /// The vault's CHOSEN folder in the app folder or the repository;
    /// empty while only suggested (no round runs then).
    pub cloud_folder: String,
    /// Where it was chosen ([`cloud_place_key`]); a folder chosen in
    /// another account or repository is not this one's.
    pub cloud_folder_place: String,
    /// The SFTP host's address (hostname, port), resolved from the host
    /// the vault names (host ids are per vault, addresses are not).
    pub sftp_host: Option<(String, u16)>,
    pub sftp_remote_path: String,
}

/// The place a cloud transport keeps vault folders in, as one key:
/// `<provider>:<account id>` for an app folder, `github:<owner/name>`
/// (lower case) for a repository. `None` until there is an account or a
/// repository.
pub(crate) fn cloud_place_key(transport: &str, account_id: &str, repo: &str) -> Option<String> {
    match transport {
        "onedrive" | "dropbox" => {
            let id = account_id.trim();
            (!id.is_empty()).then(|| format!("{transport}:{id}"))
        }
        "github" => {
            let repo = repo.trim().trim_end_matches('/').to_lowercase();
            (!repo.is_empty()).then(|| format!("github:{repo}"))
        }
        _ => None,
    }
}

impl TargetConfig {
    /// The chosen folder when it was chosen in the place configured now.
    fn settled_cloud_folder(&self, place: &str) -> Option<&str> {
        let folder = self.cloud_folder.trim();
        (!folder.is_empty() && self.cloud_folder_place == place).then_some(folder)
    }

    /// The comparable key of where this configuration syncs; `None` for
    /// P2P (no shared file) or an incomplete configuration.
    pub(crate) fn key(&self) -> Option<String> {
        let trimmed = |s: &str| s.trim().trim_end_matches(['/', '\\']).to_string();
        let key = match self.transport.as_str() {
            "folder" => {
                let raw = self.folder_path.trim();
                if raw.is_empty() {
                    return None;
                }
                // The snapshot FILE the round would write, `~` expanded
                // and the folder canonical when it exists.
                let file = crate::dispatch_folder_sync::snapshot_path(raw);
                let path = match (file.parent().and_then(|p| std::fs::canonicalize(p).ok()), file.file_name()) {
                    (Some(dir), Some(name)) => dir.join(name),
                    _ => file,
                }
                .display()
                .to_string();
                // Case folds where the file system does.
                let path = if cfg!(any(windows, target_os = "macos")) { path.to_lowercase() } else { path };
                format!("folder:{path}")
            }
            "git" => {
                let remote = trimmed(&self.git_remote);
                let remote = remote.strip_suffix(".git").unwrap_or(&remote).to_string();
                if remote.is_empty() {
                    return None;
                }
                // A GitHub remote keys by its repository whatever its
                // spelling. The Git transport writes at the repository's
                // root, the GitHub transport into a vault folder of it,
                // so the two never share a file (`"github"` below).
                match github_repo_of(&remote) {
                    Some(repo) => format!("github:{repo}"),
                    None => format!("git:{remote}"),
                }
            }
            "onedrive" | "dropbox" | "github" => {
                let account = match self.transport.as_str() {
                    "onedrive" => &self.onedrive_account,
                    "dropbox" => &self.dropbox_account,
                    _ => "",
                };
                // The Git transport's key for the same repository is the
                // repository alone: it writes at the root, beside every
                // vault folder and never into one.
                let place = cloud_place_key(&self.transport, account, &self.github_repo)?;
                let folder = self.settled_cloud_folder(&place)?;
                format!("{place}/{folder}")
            }
            "webdav" => {
                let url = trimmed(&self.webdav_url);
                if url.is_empty() {
                    return None;
                }
                format!("webdav:{url}")
            }
            "sftp" => {
                let (host, port) = self.sftp_host.as_ref()?;
                let path = trimmed(&self.sftp_remote_path);
                if path.is_empty() {
                    return None;
                }
                format!("sftp:{}:{port}:{path}", host.trim().to_lowercase())
            }
            _ => return None,
        };
        Some(key)
    }

    /// The configuration a vault FILE holds, and whether its sync is on.
    fn of_file(path: &std::path::Path) -> (bool, Self) {
        let rows = oryxis_vault::device::read_plain_settings(path, TARGET_KEYS);
        let get = |k: &str| rows.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap_or_default();
        let sftp_host = Uuid::parse_str(&get("sync_sftp_host_id"))
            .ok()
            .and_then(|id| oryxis_vault::device::read_host_address(path, id));
        let account_id = |key: &str| {
            serde_json::from_str::<oryxis_sync::cloud::Account>(&get(key)).map(|a| a.id).unwrap_or_default()
        };
        let config = Self {
            transport: get("sync_transport"),
            folder_path: get("sync_folder_path"),
            git_remote: get("sync_git_remote"),
            webdav_url: get("sync_webdav_url"),
            onedrive_account: account_id("sync_onedrive_account"),
            dropbox_account: account_id("sync_dropbox_account"),
            github_repo: get("sync_github_repo"),
            cloud_folder: get("sync_cloud_folder"),
            cloud_folder_place: get("sync_cloud_folder_place"),
            sftp_host,
            sftp_remote_path: get("sync_sftp_remote_path"),
        };
        (get("sync_enabled") == "true", config)
    }
}

/// `owner/name` (lower case) of a remote on github.com, in any of the
/// spellings `git` takes: `git@github.com:o/r`, `ssh://git@github.com/o/r`,
/// `https://github.com/o/r` (with or without credentials). `remote` has
/// its `.git` and trailing slashes already cut.
fn github_repo_of(remote: &str) -> Option<String> {
    let lower = remote.to_lowercase();
    let path = if let Some(rest) = lower.strip_prefix("git@github.com:") {
        rest.to_string()
    } else {
        let after_scheme = lower.split_once("://")?.1;
        let host_and_path = after_scheme.rsplit_once('@').map_or(after_scheme, |(_, h)| h);
        let (host, path) = host_and_path.split_once('/')?;
        let host = host.split(':').next().unwrap_or(host);
        if host != "github.com" {
            return None;
        }
        path.to_string()
    };
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let (owner, name) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

impl crate::app::Oryxis {
    /// The acting vault's snapshot target, as configured now.
    fn sync_target_here(&self) -> TargetConfig {
        let sync = &self.vaults.cur().sync;
        TargetConfig {
            transport: sync.transport.clone(),
            folder_path: sync.folder.path.clone(),
            git_remote: sync.git.remote.clone(),
            webdav_url: sync.webdav.url.clone(),
            onedrive_account: sync.onedrive.account.as_ref().map(|a| a.id.clone()).unwrap_or_default(),
            dropbox_account: sync.dropbox.account.as_ref().map(|a| a.id.clone()).unwrap_or_default(),
            github_repo: sync.github.repo.clone(),
            cloud_folder: if sync.cloud_folder_saved { sync.cloud_folder.clone() } else { String::new() },
            cloud_folder_place: sync.cloud_folder_place.clone(),
            sftp_host: sync.sftp.host_id.and_then(|id| {
                self.vaults.cur().connections.iter().find(|c| c.id == id).map(|c| (c.hostname.clone(), c.port))
            }),
            sftp_remote_path: sync.sftp.remote_path.clone(),
        }
    }

    /// The name of another registered vault whose sync is on and uses the
    /// acting vault's target, if any.
    pub(crate) fn sync_target_taken_by(&self) -> Option<String> {
        let here = self.sync_target_here().key()?;
        let device = oryxis_vault::device::installed()?;
        let me = self.vaults.current_id();
        self.registered_vaults().into_iter().filter(|v| v.id != me).find_map(|v| {
            let (enabled, config) = TargetConfig::of_file(&device.resolve(&v));
            (enabled && config.key().as_deref() == Some(here.as_str())).then(|| self.vault_name(v.id))
        })
    }

    /// The refusal text for a target another vault syncs with.
    pub(crate) fn sync_target_taken_text(vault: &str) -> String {
        crate::i18n::t("sync_target_taken").replacen("{vault}", vault, 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(transport: &str) -> TargetConfig {
        TargetConfig { transport: transport.into(), ..Default::default() }
    }

    #[test]
    fn the_same_target_spelled_two_ways_is_one_key() {
        let mut a = config("git");
        a.git_remote = "git@github.com:me/vault.git".into();
        let mut b = config("git");
        b.git_remote = " git@github.com:me/vault/ ".into();
        assert_eq!(a.key(), b.key());

        let mut a = config("webdav");
        a.webdav_url = "https://dav.example.com/oryxis/".into();
        let mut b = config("webdav");
        b.webdav_url = "https://dav.example.com/oryxis".into();
        assert_eq!(a.key(), b.key());

        let mut a = config("sftp");
        a.sftp_host = Some(("NAS.lan".into(), 22));
        a.sftp_remote_path = "/backup/oryxis/".into();
        let mut b = config("sftp");
        b.sftp_host = Some(("nas.lan".into(), 22));
        b.sftp_remote_path = "/backup/oryxis".into();
        assert_eq!(a.key(), b.key());
        b.sftp_host = Some(("nas.lan".into(), 2222));
        assert_ne!(a.key(), b.key(), "another port is another server");
    }

    #[test]
    fn a_cloud_account_and_a_repository_are_targets() {
        let mut a = config("onedrive");
        a.onedrive_account = "drive-1".into();
        a.cloud_folder = "work".into();
        a.cloud_folder_place = "onedrive:drive-1".into();
        let mut b = config("dropbox");
        b.dropbox_account = "drive-1".into();
        b.cloud_folder = "work".into();
        b.cloud_folder_place = "dropbox:drive-1".into();
        assert_ne!(a.key(), b.key(), "the same id at two providers is two targets");
        assert_eq!(a.key().as_deref(), Some("onedrive:drive-1/work"));
        let mut home = a.clone();
        home.cloud_folder = "home".into();
        assert_ne!(a.key(), home.key(), "two folders of one account are two targets");
        assert_eq!(config("onedrive").key(), None, "no account is no target");
        let mut unsettled = a.clone();
        unsettled.cloud_folder.clear();
        assert_eq!(unsettled.key(), None, "a folder not chosen yet is no target");
        let mut moved = a.clone();
        moved.onedrive_account = "drive-2".into();
        assert_eq!(moved.key(), None, "a folder chosen in another account is not chosen in this one");

        let mut github = config("github");
        github.github_repo = "Me/Vault".into();
        github.cloud_folder = "work".into();
        github.cloud_folder_place = "github:me/vault".into();
        assert_eq!(github.key().as_deref(), Some("github:me/vault/work"));
        // The Git transport at the same repository writes at its root,
        // whichever way the remote is spelled: one key for all of them,
        // another than any vault folder's.
        for remote in [
            "git@github.com:me/vault.git",
            "https://github.com/me/vault",
            "https://user:token@github.com/Me/vault.git/",
            "ssh://git@github.com/me/vault",
        ] {
            let mut git = config("git");
            git.git_remote = remote.into();
            assert_eq!(git.key().as_deref(), Some("github:me/vault"), "{remote}");
            assert_ne!(git.key(), github.key());
        }
        let mut elsewhere = config("git");
        elsewhere.git_remote = "https://gitlab.com/me/vault.git".into();
        assert_eq!(elsewhere.key().as_deref(), Some("git:https://gitlab.com/me/vault"));
    }

    #[test]
    fn different_transports_and_p2p_never_clash() {
        let mut folder = config("folder");
        folder.folder_path = "/data/x".into();
        let mut webdav = config("webdav");
        webdav.webdav_url = "/data/x".into();
        assert_ne!(folder.key(), webdav.key());
        assert_eq!(config("p2p").key(), None);
        assert_eq!(config("folder").key(), None, "an empty path is no target");
    }
}
