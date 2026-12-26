//! What the signature of a published binary says.
//!
//! A signature over a binary's bytes proves who built it and nothing else:
//! an old release, or another product of ours, carries one just as good.
//! Whoever serves the downloads could then hand out last year's build
//! under this year's number. So a release is signed as a claim, naming the
//! product, the version and the target next to the hash of the bytes, and
//! the app checks the claim against what it asked for.
//!
//! The signer writes these bytes and the app rebuilds them, so they are
//! defined once, here.

/// The app's own releases, as `ReleaseClaim::product`. A plugin's product
/// is its provider id.
pub const PRODUCT_APP: &str = "oryxis";
/// The app's nightly builds. Their version is
/// `<commit time, unix seconds>.<commit>`, so two of them have an order.
pub const PRODUCT_APP_NIGHTLY: &str = "oryxis-nightly";

/// One published binary, as its release signature describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseClaim<'a> {
    pub product: &'a str,
    pub version: &'a str,
    /// `<os>-<arch>` for a plugin, the asset's file name for the app,
    /// which ships several packages per platform.
    pub target: &'a str,
    /// Hex SHA-256 of the binary.
    pub sha256: &'a str,
}

impl ReleaseClaim<'_> {
    /// The bytes that are signed. `None` when a field could not be told
    /// apart from the text around it, or the hash is not one.
    pub fn signed_bytes(&self) -> Option<Vec<u8>> {
        let plain = |s: &str| {
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        };
        let hash = self.sha256.len() == 64 && self.sha256.bytes().all(|b| b.is_ascii_hexdigit());
        (plain(self.product) && plain(self.version) && plain(self.target) && hash).then(|| {
            format!(
                "oryxis release v1\nproduct {}\nversion {}\ntarget {}\nsha256 {}\n",
                self.product,
                self.version,
                self.target,
                self.sha256.to_ascii_lowercase()
            )
            .into_bytes()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_signed_bytes_are_fixed_and_unambiguous() {
        let sha256 = "AB".repeat(32);
        let claim = ReleaseClaim { product: "aws", version: "0.4.2", target: "linux-x86_64", sha256: &sha256 };
        assert_eq!(
            String::from_utf8(claim.signed_bytes().unwrap()).unwrap(),
            format!(
                "oryxis release v1\nproduct aws\nversion 0.4.2\ntarget linux-x86_64\nsha256 {}\n",
                "ab".repeat(32)
            )
        );
        for bad in ["", "0.4.2\ntarget x", "0 4", "é"] {
            assert!(ReleaseClaim { version: bad, ..claim }.signed_bytes().is_none(), "{bad:?}");
        }
        for bad in ["", "abcd", &"zz".repeat(32)] {
            assert!(ReleaseClaim { sha256: bad, ..claim }.signed_bytes().is_none(), "{bad:?}");
        }
    }
}
