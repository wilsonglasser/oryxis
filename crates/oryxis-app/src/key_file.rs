//! Reading a key file from disk for the import form: what sits beside a
//! picked key, and what a file dropped from the OS turns out to be.

use std::path::Path;

/// No SSH key, public line or certificate comes near this. A dropped
/// video must not be read into memory to find out it is not a key.
const MAX_BYTES: u64 = 256 * 1024;

/// One dropped file, told apart by its content: a name proves nothing
/// (`id_ed25519` has no extension, a `.pem` may hold only a certificate).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dropped {
    Private { name: String, pem: String, public: Option<String>, cert: Option<String> },
    Public { name: String, line: String },
    Certificate { name: String, line: String },
    NotAKey { name: String },
    Unreadable { name: String, error: String },
}

/// OpenSSH's implicit lookup: the public line sits next to the key as
/// `<key>.pub` and a signed user certificate as `<key>-cert.pub`. Each
/// only when it parses: a stray same-named file must not poison the
/// form. The public line keeps the user's trailing comment, which
/// deriving it from the private key would lose.
pub(crate) fn beside(path: &Path) -> (Option<String>, Option<String>) {
    let read = |suffix: &str| std::fs::read_to_string(format!("{}{suffix}", path.display())).ok();
    (
        read(".pub").filter(|p| ssh_key::PublicKey::from_openssh(p.trim()).is_ok()),
        read("-cert.pub").filter(|c| ssh_key::Certificate::from_openssh(c.trim()).is_ok()),
    )
}

/// Read a dropped file and say what it is. Blocking.
pub(crate) fn read_dropped(path: &Path) -> Dropped {
    let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    match std::fs::metadata(path) {
        Ok(meta) if !meta.is_file() || meta.len() > MAX_BYTES => return Dropped::NotAKey { name },
        Ok(_) => {}
        Err(e) => return Dropped::Unreadable { name, error: e.to_string() },
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) => return Dropped::Unreadable { name, error: e.to_string() },
    };
    let Ok(content) = String::from_utf8(bytes) else {
        return Dropped::NotAKey { name };
    };
    let line = content.trim_start_matches('\u{FEFF}').trim();
    if line.contains("PRIVATE KEY-----") || line.starts_with("PuTTY-User-Key-File-") {
        let (public, cert) = beside(path);
        return Dropped::Private { name, pem: content, public, cert };
    }
    // The certificate first: its line reads as a public key as well.
    if ssh_key::Certificate::from_openssh(line).is_ok() {
        return Dropped::Certificate { name, line: line.to_owned() };
    }
    if ssh_key::PublicKey::from_openssh(line).is_ok() {
        return Dropped::Public { name, line: line.to_owned() };
    }
    Dropped::NotAKey { name }
}

#[cfg(test)]
mod tests {
    use super::{Dropped, read_dropped};

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_private_key_brings_the_public_line_beside_it() {
        let dir = dir();
        let key = oryxis_vault::generate_ed25519("k").unwrap();
        let path = dir.path().join("server.pem");
        std::fs::write(&path, &key.private_pem).unwrap();
        std::fs::write(dir.path().join("server.pem.pub"), &key.key.public_key).unwrap();
        std::fs::write(dir.path().join("server.pem-cert.pub"), "not a certificate").unwrap();
        assert_eq!(
            read_dropped(&path),
            Dropped::Private {
                name: "server.pem".into(),
                pem: key.private_pem,
                public: Some(key.key.public_key),
                cert: None,
            }
        );
    }

    #[test]
    fn a_public_line_is_not_taken_for_a_private_key() {
        let dir = dir();
        let key = oryxis_vault::generate_ed25519("k").unwrap();
        let path = dir.path().join("id_ed25519.pub");
        std::fs::write(&path, format!("{}\n", key.key.public_key)).unwrap();
        assert_eq!(
            read_dropped(&path),
            Dropped::Public { name: "id_ed25519.pub".into(), line: key.key.public_key }
        );
    }

    #[test]
    fn anything_else_is_refused_by_name() {
        let dir = dir();
        for (name, bytes) in [
            ("notes.txt", b"hello".to_vec()),
            ("photo.jpg", vec![0xFF, 0xD8, 0xFF, 0x00]),
            ("cert.pem", b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----".to_vec()),
            ("big.key", vec![b'a'; super::MAX_BYTES as usize + 1]),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(read_dropped(&path), Dropped::NotAKey { name: name.into() });
        }
        let folder = dir.path().join("keys");
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(read_dropped(&folder), Dropped::NotAKey { name: "keys".into() });
        assert!(matches!(read_dropped(&dir.path().join("gone")), Dropped::Unreadable { .. }));
    }
}
