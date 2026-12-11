//! The SASL security type (rfbproto 7.2.20, RFC 4422 mapped onto RFB) and
//! VeNCrypt's X509SASL / TLSSASL subtypes, what QEMU uses for a login with
//! a user. The server lists its mechanisms; this client takes the
//! strongest it can do with what it knows:
//!
//! - SCRAM-SHA-256, then SCRAM-SHA-1 (RFC 5802 / 7677): the password never
//!   leaves this machine, and the server's own signature is checked at the
//!   end (a server that does not prove it holds the account fails here).
//! - PLAIN (RFC 4616), and only inside TLS: the password itself goes.
//!
//! None of these adds a SASL security layer, so a server that asks for one
//! outside TLS (QEMU does: a strength factor of 56 without TLS) offers no
//! mechanism here and the login ends saying so. Every length the server
//! sends is capped; strings carry RFB's extra NUL (stripped here, added on
//! what is sent).

use base64::Engine as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::connect::{Stage, io_error};
use crate::{VncConfig, VncError, VncStream};

/// The client's proof and the server signature to expect (RFC 5802 3),
/// over hash `$hash`.
macro_rules! proofs {
    ($hash:ty, $password:expr, $salt:expr, $iterations:expr, $auth_message:expr) => {{
        use hmac::{KeyInit as _, Mac as _};
        use sha2::Digest as _;
        let mut salted = zeroize::Zeroizing::new(vec![0u8; <$hash>::output_size()]);
        pbkdf2::pbkdf2_hmac::<$hash>($password, $salt, $iterations, &mut salted);
        let mac = |key: &[u8], data: &[u8]| {
            let mut m = hmac::Hmac::<$hash>::new_from_slice(key).expect("HMAC takes a key of any length");
            m.update(data);
            m.finalize().into_bytes().to_vec()
        };
        let client_key = mac(&salted, b"Client Key");
        let stored_key = <$hash>::digest(&client_key).to_vec();
        let client_signature = mac(&stored_key, $auth_message);
        let proof: Vec<u8> = client_key.iter().zip(&client_signature).map(|(k, s)| k ^ s).collect();
        let server_key = mac(&salted, b"Server Key");
        (proof, mac(&server_key, $auth_message))
    }};
}

/// The longest message taken from the server (CHOSEN: SCRAM's are short;
/// a mechanism list or a challenge never comes near).
const MAX_MESSAGE: u32 = 64 * 1024;

/// The most PBKDF2 rounds a server may ask (CHOSEN: Cyrus asks 10 000 by
/// default; the bound keeps a server from stalling the client).
const MAX_ITERATIONS: u32 = 2_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mechanism {
    ScramSha256,
    ScramSha1,
    Plain,
}

impl Mechanism {
    fn name(self) -> &'static str {
        match self {
            Mechanism::ScramSha256 => "SCRAM-SHA-256",
            Mechanism::ScramSha1 => "SCRAM-SHA-1",
            Mechanism::Plain => "PLAIN",
        }
    }
}

/// The mechanism to use among the server's list, the strongest first;
/// PLAIN only when the stream is already TLS.
fn choose(list: &str, inside_tls: bool) -> Option<Mechanism> {
    let offered: Vec<&str> = list.split(',').map(str::trim).collect();
    [Mechanism::ScramSha256, Mechanism::ScramSha1, Mechanism::Plain]
        .into_iter()
        .filter(|m| *m != Mechanism::Plain || inside_tls)
        .find(|m| offered.iter().any(|o| o.eq_ignore_ascii_case(m.name())))
}

/// Run the SASL exchange on `stream`; the SecurityResult is the caller's.
pub(crate) async fn authenticate(stream: &mut Box<dyn VncStream>, config: &VncConfig, inside_tls: bool) -> Result<(), VncError> {
    let before = |e| io_error(Stage::BeforeLogin, e);
    let list = match read_counted(stream).await {
        Ok(list) => list,
        Err(Read::Io(e)) => return Err(io_error(Stage::BeforeLogin, e)),
        Err(Read::TooLong(length)) => return Err(VncError::Protocol(format!("a SASL message of {length} bytes"))),
    };
    let list = String::from_utf8_lossy(&list).trim_end_matches('\0').to_owned();
    let Some(mechanism) = choose(&list, inside_tls) else {
        return Err(VncError::Unsupported(format!("SASL with only {list} offered")));
    };
    if config.username.is_empty() {
        return Err(VncError::UsernameNeeded);
    }
    if config.password.is_empty() {
        return Err(VncError::PasswordNeeded);
    }
    let user = stringprep::saslprep(&config.username).map_err(|e| VncError::Unsupported(format!("the login name: {e}")))?;
    let password = zeroize::Zeroizing::new(
        stringprep::saslprep(config.password.expose_secret())
            .map_err(|e| VncError::Unsupported(format!("the password: {e}")))?
            .into_owned(),
    );
    let mut exchange = match mechanism {
        Mechanism::Plain => Exchange::Plain,
        Mechanism::ScramSha256 | Mechanism::ScramSha1 => Exchange::Scram(Scram::new(mechanism, &user)?),
    };
    // Start: the mechanism's name and its first message (PLAIN's carries
    // the password: from there on a drop is after the login).
    let first = exchange.first(&user, &password);
    let mut start = Vec::new();
    start.extend_from_slice(&(mechanism.name().len() as u32).to_be_bytes());
    start.extend_from_slice(mechanism.name().as_bytes());
    put_counted(&mut start, &first);
    stream.write_all(&start).await.map_err(before)?;
    let mut stage = if mechanism == Mechanism::Plain { Stage::AfterLogin } else { Stage::BeforeLogin };
    // Steps until the server says it is complete.
    loop {
        let challenge = match read_counted(stream).await {
            Ok(challenge) => challenge,
            // QEMU answers a wrong SCRAM proof by closing the connection,
            // with no SecurityResult (measured on QEMU 8.2): a close right
            // after the proof is the login refused.
            Err(Read::Io(e)) if stage == Stage::AfterLogin && e.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Err(VncError::AuthFailed("the server closed the connection after the proof".into()));
            }
            Err(Read::Io(e)) => return Err(io_error(stage, e)),
            Err(Read::TooLong(length)) => return Err(VncError::Protocol(format!("a SASL message of {length} bytes"))),
        };
        let challenge = challenge.strip_suffix(&[0]).unwrap_or(&challenge).to_vec();
        let complete = stream.read_u8().await.map_err(|e| io_error(stage, e))? != 0;
        let answer = exchange.step(&challenge, &password)?;
        if complete {
            break;
        }
        let mut step = Vec::new();
        put_counted(&mut step, &answer.unwrap_or_default());
        stream.write_all(&step).await.map_err(|e| io_error(stage, e))?;
        // SCRAM's proof went: the login left.
        stage = Stage::AfterLogin;
    }
    // A mechanism that authenticates the server must have done so.
    if !exchange.server_proved() {
        return Err(VncError::AuthFailed("the server did not prove it holds the account (SCRAM)".into()));
    }
    Ok(())
}

/// A message with RFB's SASL counting: the length, the bytes, an extra NUL
/// (counted).
fn put_counted(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32 + 1).to_be_bytes());
    out.extend_from_slice(data);
    out.push(0);
}

/// Why a counted message was not read.
enum Read {
    Io(std::io::Error),
    TooLong(u32),
}

async fn read_counted(stream: &mut Box<dyn VncStream>) -> Result<Vec<u8>, Read> {
    let length = stream.read_u32().await.map_err(Read::Io)?;
    if length > MAX_MESSAGE {
        return Err(Read::TooLong(length));
    }
    crate::wire::bytes(stream, length as usize).await.map_err(Read::Io)
}

enum Exchange {
    Plain,
    Scram(Scram),
}

impl Exchange {
    fn first(&self, user: &str, password: &str) -> Vec<u8> {
        match self {
            // No authorization identity: NUL, the user, NUL, the password.
            Exchange::Plain => [&[0u8][..], user.as_bytes(), &[0], password.as_bytes()].concat(),
            Exchange::Scram(scram) => scram.client_first().into_bytes(),
        }
    }

    /// The answer to a server message; `None` when there is nothing to
    /// say.
    fn step(&mut self, challenge: &[u8], password: &str) -> Result<Option<Vec<u8>>, VncError> {
        match self {
            Exchange::Plain => Ok(None),
            Exchange::Scram(scram) => scram.step(challenge, password),
        }
    }

    fn server_proved(&self) -> bool {
        match self {
            Exchange::Plain => true,
            Exchange::Scram(scram) => scram.verified,
        }
    }
}

/// SCRAM's client (RFC 5802), with no channel binding.
struct Scram {
    sha256: bool,
    /// `n=<user>,r=<nonce>`.
    first_bare: String,
    nonce: String,
    /// The server's signature to expect, once the proof went.
    expected: Option<Vec<u8>>,
    verified: bool,
}

impl Scram {
    fn new(mechanism: Mechanism, user: &str) -> Result<Self, VncError> {
        let mut random = [0u8; 24];
        getrandom::fill(&mut random).map_err(|e| VncError::Session(format!("random bytes: {e}")))?;
        let nonce = base64::engine::general_purpose::STANDARD_NO_PAD.encode(random);
        Ok(Self::with_nonce(mechanism, user, nonce))
    }

    fn with_nonce(mechanism: Mechanism, user: &str, nonce: String) -> Self {
        let user = user.replace('=', "=3D").replace(',', "=2C");
        Self {
            sha256: mechanism == Mechanism::ScramSha256,
            first_bare: format!("n={user},r={nonce}"),
            nonce,
            expected: None,
            verified: false,
        }
    }

    fn client_first(&self) -> String {
        format!("n,,{}", self.first_bare)
    }

    fn step(&mut self, challenge: &[u8], password: &str) -> Result<Option<Vec<u8>>, VncError> {
        let text = std::str::from_utf8(challenge).map_err(|_| VncError::Protocol("a SCRAM message that is not UTF-8".into()))?;
        let field = |name: char| {
            text.split(',').find_map(|part| part.strip_prefix(name).and_then(|rest| rest.strip_prefix('=')))
        };
        if let Some(expected) = &self.expected {
            // server-final: its signature, or its error.
            if let Some(error) = field('e') {
                return Err(VncError::AuthFailed(format!("SCRAM: {error}")));
            }
            let signature = field('v')
                .and_then(|v| base64::engine::general_purpose::STANDARD.decode(v).ok())
                .ok_or_else(|| VncError::Protocol("a SCRAM server-final without its signature".into()))?;
            if !same(&signature, expected) {
                return Err(VncError::AuthFailed("the server's SCRAM signature is wrong: it does not hold the account".into()));
            }
            self.verified = true;
            return Ok(None);
        }
        if text.is_empty() {
            return Ok(None);
        }
        // server-first: its nonce (ours extended), the salt, the rounds.
        let nonce = field('r').ok_or_else(|| VncError::Protocol("a SCRAM server-first without a nonce".into()))?;
        if !nonce.starts_with(&self.nonce) || nonce.len() == self.nonce.len() {
            return Err(VncError::Protocol("a SCRAM nonce that does not extend this client's".into()));
        }
        let salt = field('s')
            .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
            .ok_or_else(|| VncError::Protocol("a SCRAM server-first without a salt".into()))?;
        let iterations: u32 = field('i').and_then(|i| i.parse().ok()).filter(|i| *i > 0).ok_or_else(|| {
            VncError::Protocol("a SCRAM server-first without its iteration count".into())
        })?;
        if iterations > MAX_ITERATIONS {
            return Err(VncError::Protocol(format!("SCRAM asks {iterations} iterations")));
        }
        let without_proof = format!("c=biws,r={nonce}");
        let auth_message = format!("{},{text},{without_proof}", self.first_bare);
        let (proof, server_signature) = if self.sha256 {
            proofs!(sha2::Sha256, password.as_bytes(), &salt, iterations, auth_message.as_bytes())
        } else {
            proofs!(sha1::Sha1, password.as_bytes(), &salt, iterations, auth_message.as_bytes())
        };
        self.expected = Some(server_signature);
        let proof = base64::engine::general_purpose::STANDARD.encode(proof);
        Ok(Some(format!("{without_proof},p={proof}").into_bytes()))
    }
}


/// Whether two byte strings are equal, without stopping at the first
/// difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strongest_mechanism_is_taken_and_plain_only_inside_tls() {
        assert_eq!(choose("DIGEST-MD5,SCRAM-SHA-1,SCRAM-SHA-256", false), Some(Mechanism::ScramSha256));
        assert_eq!(choose("PLAIN,SCRAM-SHA-1", false), Some(Mechanism::ScramSha1));
        assert_eq!(choose("PLAIN,GSSAPI", false), None);
        assert_eq!(choose("PLAIN,GSSAPI", true), Some(Mechanism::Plain));
    }

    /// RFC 7677 3's example: user "user", password "pencil".
    #[test]
    fn scram_sha256_follows_rfc_7677s_example() {
        let mut scram = Scram::with_nonce(Mechanism::ScramSha256, "user", "rOprNGfwEbeRWgbNEkqO".into());
        assert_eq!(scram.client_first(), "n,,n=user,r=rOprNGfwEbeRWgbNEkqO");
        let server_first = b"r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096";
        let client_final = scram.step(server_first, "pencil").unwrap().unwrap();
        assert_eq!(
            String::from_utf8(client_final).unwrap(),
            "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="
        );
        assert_eq!(scram.step(b"v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=", "pencil").unwrap(), None);
        assert!(scram.verified);
    }

    /// RFC 5802 5's example: user "user", password "pencil".
    #[test]
    fn scram_sha1_follows_rfc_5802s_example_and_a_wrong_server_fails() {
        let mut scram = Scram::with_nonce(Mechanism::ScramSha1, "user", "fyko+d2lbbFgONRv9qkxdawL".into());
        let server_first = b"r=fyko+d2lbbFgONRv9qkxdawL3rfcNHYJY1ZVvWVs7j,s=QSXCR+Q6sek8bf92,i=4096";
        let client_final = scram.step(server_first, "pencil").unwrap().unwrap();
        assert_eq!(
            String::from_utf8(client_final).unwrap(),
            "c=biws,r=fyko+d2lbbFgONRv9qkxdawL3rfcNHYJY1ZVvWVs7j,p=v0X8v3Bz2T0CJGbJQyF0X+HI4Ts="
        );
        assert!(matches!(scram.step(b"v=AAAAAAAAAAAAAAAAAAAAAAAAAAA=", "pencil"), Err(VncError::AuthFailed(_))));
        assert!(!scram.verified);
    }

    #[test]
    fn a_nonce_the_server_did_not_extend_is_refused() {
        let mut scram = Scram::with_nonce(Mechanism::ScramSha256, "user", "abc".into());
        assert!(scram.step(b"r=xyz123,s=QSXCR+Q6sek8bf92,i=4096", "pencil").is_err());
    }
}
