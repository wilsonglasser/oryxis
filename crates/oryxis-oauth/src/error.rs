use std::fmt;

/// Why a sign-in or a token request did not give a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The provider could not be reached (no connection, a timeout):
    /// nothing was decided there, so trying again later is sound.
    Network(String),
    /// The provider answered with an OAuth error: its `error` code and,
    /// when it sent one, the first line of its description.
    Refused { code: String, description: Option<String> },
    /// The person did not finish in the browser (or on the device page)
    /// in time.
    TimedOut,
    /// Anything else: a local port that would not open, an answer that
    /// was not what the protocol says, an oversized answer.
    Other(String),
}

impl Error {
    pub(crate) fn other(text: impl Into<String>) -> Self {
        Self::Other(text.into())
    }

    /// Whether the grant itself is gone (revoked, expired, already used),
    /// so only a new sign-in gets a token again. `invalid_grant` is RFC
    /// 6749's; `bad_refresh_token` is GitHub's spelling of it.
    pub fn needs_sign_in(&self) -> bool {
        matches!(
            self,
            Self::Refused { code, .. }
                if code == "invalid_grant" || code == "bad_refresh_token" || code == "expired_token"
        )
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(text) | Self::Other(text) => f.write_str(text),
            Self::Refused { code, description: Some(description) } => write!(f, "{code}: {description}"),
            Self::Refused { code, description: None } => f.write_str(code),
            Self::TimedOut => f.write_str("the sign-in did not finish in time"),
        }
    }
}

impl std::error::Error for Error {}
