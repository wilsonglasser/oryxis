//! OAuth for a desktop app that has no server of its own.
//!
//! Two ways a person signs in, both answered on THIS machine:
//!
//! - the authorization code with PKCE, its answer delivered to a port
//!   this process listens on at the loopback address only while the
//!   sign-in runs (OAuth for native apps, RFC 8252): [`loopback`],
//!   [`pkce`] and [`AuthorizationRequest`];
//! - the device authorization grant (RFC 8628): the app shows a short
//!   code, the person types it on the provider's page, the app polls the
//!   token endpoint until the grant arrives: [`device`].
//!
//! The token requests around them (the code exchange and the refresh)
//! are [`token`]. Nothing here knows a provider: the callers bring the
//! endpoints, the app id and the scopes, and keep what comes back.
//!
//! Every answer from a provider is read capped, every token is
//! zeroized on drop and printed as `<redacted>`, and an HTTP endpoint is
//! refused unless it is on the loopback address (the played servers of
//! the tests).

mod authorize;
pub mod device;
mod error;
mod http;
pub mod loopback;
pub mod pkce;
pub mod token;

pub use authorize::{AuthorizationRequest, PendingSignIn};
pub use error::Error;
pub use http::post_form;
pub use loopback::{Loopback, Page, Ports};
pub use token::Tokens;

/// How long a person has to finish signing in in the browser before the
/// port closes. CHOSEN: long enough for a password, a second factor and
/// a consent page.
pub const SIGN_IN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10 * 60);
