//! How a list of saved keys reads in a picker: the order, and the name
//! that tells two keys apart.

use oryxis_core::models::key::SshKey;

/// Characters of the fingerprint shown after a name two keys share.
const FINGERPRINT_CHARS: usize = 8;

/// Alphabetical, upper and lower case together, as the Keychain grid
/// sorts them. The vault answers in byte order, where every capital
/// comes before every small letter.
pub(crate) fn by_name<'a>(keys: impl Iterator<Item = &'a SshKey>) -> Vec<&'a SshKey> {
    let mut keys: Vec<&SshKey> = keys.collect();
    keys.sort_by_cached_key(|k| k.label.to_lowercase());
    keys
}

/// The key's name in the host editor. A name carried by two keys gets
/// the start of its fingerprint, or both rows would read the same and
/// picking the second one would give the host the first.
pub(crate) fn name(keys: &[SshKey], key: &SshKey) -> String {
    if keys.iter().any(|k| k.id != key.id && k.label == key.label) {
        let print = key.fingerprint.rsplit(':').next().unwrap_or_default();
        let print: String = print.chars().take(FINGERPRINT_CHARS).collect();
        if !print.is_empty() {
            return format!("{} ({print})", key.label);
        }
    }
    key.label.clone()
}

/// The key [`name`] stands for. A plain label still finds its key after
/// a second one with that label arrived (sync, another window).
pub(crate) fn find<'a>(keys: &'a [SshKey], picked: &str) -> Option<&'a SshKey> {
    keys.iter()
        .find(|k| name(keys, k) == picked)
        .or_else(|| keys.iter().find(|k| k.label == picked))
}

#[cfg(test)]
mod tests {
    use super::{by_name, find, name};
    use oryxis_core::models::key::{KeyAlgorithm, SshKey};

    fn key(label: &str, print: &str) -> SshKey {
        let mut k = SshKey::new(label, KeyAlgorithm::Ed25519);
        k.fingerprint = print.into();
        k
    }

    #[test]
    fn capitals_and_small_letters_sort_together() {
        let keys = ["Zeta", "alpha", "Beta", "gamma"].map(|l| key(l, ""));
        let order: Vec<_> = by_name(keys.iter()).into_iter().map(|k| k.label.as_str()).collect();
        assert_eq!(order, ["alpha", "Beta", "gamma", "Zeta"]);
    }

    #[test]
    fn two_keys_with_one_name_are_told_apart() {
        let keys = [
            key("site.pem", "SHA256:aaaaaaaaaaaa"),
            key("other", "SHA256:cccccccccccc"),
            key("site.pem", "SHA256:bbbbbbbbbbbb"),
        ];
        assert_eq!(name(&keys, &keys[0]), "site.pem (aaaaaaaa)");
        assert_eq!(name(&keys, &keys[1]), "other");
        for k in &keys {
            assert_eq!(find(&keys, &name(&keys, k)).unwrap().id, k.id);
        }
        // A pick made while the name was still unique.
        assert_eq!(find(&keys, "site.pem").unwrap().id, keys[0].id);
        assert!(find(&keys, "gone").is_none());
    }
}
