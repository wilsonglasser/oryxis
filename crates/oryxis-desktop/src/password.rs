//! A login password that never prints and is wiped when dropped.

/// A login password. Never printed: `Debug` says only whether one is
/// set, so a config logged by accident (or a `Debug` derive on a type
/// holding it) cannot carry it. Wiped when dropped: a session keeps its
/// config (the password a reconnect logs in with again) for as long as it
/// runs, and the memory goes back cleared when it ends.
#[derive(Clone, Default)]
pub struct Password(String);

impl Drop for Password {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

impl Password {
    pub fn new(password: impl Into<String>) -> Self {
        Self(password.into())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The secret, for the one place in a session crate that has to send
    /// it. Named so every reader stands out in a review.
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_empty() { "Password(empty)" } else { "Password(<redacted>)" })
    }
}

