//! The handshake (RFC 6143 7.1 to 7.3): the protocol version, the security
//! type, the login, and the server's description of its desktop. After it
//! the stream carries the session.

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use crate::{CertificateCheck, VncConfig, VncError, wire};

/// A byte stream a session runs over.
pub trait VncStream: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static {}

impl<T> VncStream for T where T: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static {}

/// A session past its handshake, ready to run.
pub struct Connected {
    pub(crate) stream: Box<dyn VncStream>,
    pub(crate) width: u16,
    pub(crate) height: u16,
    /// The desktop's name, as the server gave it.
    pub(crate) name: String,
    /// The connection speaks macOS Screen Sharing's own profile (3.889,
    /// `apple`): its session is `apple::session`'s.
    pub(crate) apple: Option<crate::apple::Profile>,
    /// The server has UltraVNC's file transfer, and which server it is.
    pub(crate) ultra_files: Option<crate::files::ultra::Server>,
    /// The server announced TightVNC's file transfer, and which.
    pub(crate) tight_files: Option<TightFiles>,
}

/// Which of TightVNC's file transfers a server announced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TightFiles {
    V1,
    V2,
}

impl Connected {
    /// The framebuffer size the server announced.
    pub fn desktop_size(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

impl std::fmt::Debug for Connected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connected")
            .field("desktop_size", &self.desktop_size())
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// The protocol version both sides speak: 3.3, 3.7 or 3.8 (RFC 6143 7.1.1).
/// A server announcing another minor is spoken to as the nearest one below
/// it that RFB defines (Apple's 3.889 as 3.8, UltraVNC's 3.4 / 3.6 as 3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Version {
    V3_3,
    V3_7,
    V3_8,
}

impl Version {
    fn parse(banner: &[u8; 12]) -> Result<Self, VncError> {
        let shown = String::from_utf8_lossy(banner).trim_end().to_owned();
        let unsupported = || VncError::Unsupported(format!("not a VNC server (it said {shown:?})"));
        if &banner[..4] != b"RFB " || banner[7] != b'.' || banner[11] != b'\n' {
            return Err(unsupported());
        }
        let number = |digits: &[u8]| std::str::from_utf8(digits).ok().and_then(|d| d.parse::<u16>().ok());
        let (major, minor) = (number(&banner[4..7]).ok_or_else(unsupported)?, number(&banner[8..11]).ok_or_else(unsupported)?);
        if major != 3 {
            return Err(VncError::Unsupported(format!("RFB version {major}.{minor}, which this client does not speak")));
        }
        Ok(match minor {
            8.. => Self::V3_8,
            7 => Self::V3_7,
            _ => Self::V3_3,
        })
    }

    fn banner(self) -> &'static [u8; 12] {
        match self {
            Self::V3_3 => b"RFB 003.003\n",
            Self::V3_7 => b"RFB 003.007\n",
            Self::V3_8 => b"RFB 003.008\n",
        }
    }
}

/// The banner of macOS Screen Sharing's own profile, answered as it is
/// when the host can log in with Apple's SRP login (a user and a
/// password known).
const APPLE_889: &[u8; 12] = b"RFB 003.889\n";

/// What earlier tries of this session found a server cannot do, left out
/// of the next one's choices.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Avoid {
    /// VeNCrypt offered only TLS this client cannot do.
    pub vencrypt: bool,
    /// The Mac answered its own profile without the SRP login (type 36).
    pub apple: bool,
}

/// How long a Mac may take to start ServerInit after the ClientInit:
/// macOS 26.6.2 can lose the wake-up that serves it and wait for the next
/// client (Remora measured it; its read deadline, kept).
const SERVER_INIT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The security types this client implements, by their RFB number.
const SECURITY_NONE: u8 = 1;
const SECURITY_VNC_AUTH: u8 = 2;
const SECURITY_TIGHT: u8 = 16;
const SECURITY_VENCRYPT: u8 = 19;
const SECURITY_ARD: u8 = 30;
/// UltraVNC's own type: never chosen, it only says the server is UltraVNC.
const SECURITY_ULTRA: u8 = 17;
/// Apple's SRP login (macOS Screen Sharing's own profile only).
pub(crate) const SECURITY_APPLE_SRP: u8 = 36;
/// UltraVNC's Windows account login (MSLogon II): a 64-bit
/// Diffie-Hellman and DES. Weak; chosen only when the host names a user.
const SECURITY_MSLOGON2: u8 = 113;
/// SASL outside TLS (`sasl.rs`).
const SECURITY_SASL: u8 = 20;
/// VNC Authentication behind an xvp proxy, with a login name and the
/// target machine said first (rfbproto 7.2.10).
const SECURITY_XVP: u8 = 22;
// RealVNC's RSA-AES: the session encrypted (RA2_256, RA2, and their
// two-step forms), or only the handshake (the "ne" ones).
const RA2_ENCRYPTED: [u8; 4] = [129, 5, 133, 13];
const RA2_HANDSHAKE_ONLY: [u8; 2] = [130, 6];

// VeNCrypt's subtypes (rfbproto 7.2.19) this client takes: the X509 ones
// (TLS with the server's certificate checked) and the anonymous ones.
// Plain (256) outside TLS is never chosen.
const X509_NONE: u32 = 260;
const X509_VNC: u32 = 261;
const X509_PLAIN: u32 = 262;
/// VeNCrypt subtypes with a SASL login inside TLS: X509 (the certificate
/// checked) and anonymous.
const X509_SASL: u32 = 263;
const TLS_SASL: u32 = 264;
/// VeNCrypt's Ident: only the login name (no authentication: the server
/// identifies the user, then usually redirects the session); without TLS,
/// anonymous TLS, X509.
const IDENT: u32 = 265;
const TLS_IDENT: u32 = 266;
const X509_IDENT: u32 = 267;
/// A subtype that does not exist in a family (no-TLS has only Ident).
const NO_SUBTYPE: u32 = 0;
// The anonymous-TLS subtypes (TigerVNC server's default), through our own
// TLS 1.2 client (`anon_tls`): no server authenticated, so after every
// X509 one and never for a pinned endpoint.
const TLS_NONE: u32 = 257;
const TLS_VNC: u32 = 258;
const TLS_PLAIN: u32 = 259;

/// Where the handshake stands, which is what decides whether a lost
/// connection may be dialled again: before the login left nothing the
/// server judges has been sent; after it, a retry could repeat a refused
/// password, and servers blacklist an address after a few.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    BeforeLogin,
    AfterLogin,
}

pub(crate) fn io_error(stage: Stage, error: std::io::Error) -> VncError {
    match stage {
        Stage::BeforeLogin if crate::is_network_error(&error) => VncError::Transport(error.to_string()),
        Stage::BeforeLogin => VncError::Protocol(error.to_string()),
        Stage::AfterLogin if crate::is_network_error(&error) => {
            VncError::Session(format!("the connection closed after the login was sent ({error})"))
        }
        Stage::AfterLogin => VncError::Protocol(error.to_string()),
    }
}

/// Run the handshake over `stream`. `check` decides on a TLS certificate
/// the platform roots do not vouch for, when the security type has TLS.
pub async fn connect<S>(stream: S, config: &VncConfig, check: CertificateCheck) -> Result<Connected, VncError>
where
    S: VncStream,
{
    connect_with(Box::new(stream), config, check, Avoid::default()).await
}

/// [`connect`], leaving out what earlier tries found the server cannot do.
pub(crate) async fn connect_with(
    mut stream: Box<dyn VncStream>,
    config: &VncConfig,
    check: CertificateCheck,
    avoid: Avoid,
) -> Result<Connected, VncError> {
    let before = |e| io_error(Stage::BeforeLogin, e);
    let after = |e| io_error(Stage::AfterLogin, e);

    let mut banner = [0u8; 12];
    stream.read_exact(&mut banner).await.map_err(before)?;
    let version = Version::parse(&banner)?;
    // A Mac speaking its own profile, and a host that logs in to it with
    // an account: answered in that profile, whose login is SRP. Not for a
    // pinned endpoint: SRP compares nothing against the pin, and the
    // account name would go before `TlsGone` could refuse.
    let apple = &banner == APPLE_889
        && config.apple_profile
        && !avoid.apple
        && !config.require_tls
        && !config.username.is_empty()
        && !config.password.is_empty()
        && config.security.as_ref().is_none_or(|only| only.contains(&SECURITY_APPLE_SRP));
    stream.write_all(if apple { APPLE_889 } else { version.banner() }).await.map_err(before)?;

    let offered: Vec<u8> = if version == Version::V3_3 {
        // 3.3: the server decides, and says so as a u32.
        match stream.read_u32().await.map_err(before)? {
            0 => return Err(VncError::Refused(wire::text(&mut stream).await.map_err(before)?)),
            chosen => vec![u8::try_from(chosen).unwrap_or(0)],
        }
    } else {
        let count = stream.read_u8().await.map_err(before)?;
        if count == 0 {
            return Err(VncError::Refused(wire::text(&mut stream).await.map_err(before)?));
        }
        wire::bytes(&mut stream, usize::from(count)).await.map_err(before)?
    };
    let have_password = !config.password.is_empty();
    let chosen = match &config.security {
        // The profile's login, and only it (nothing sent yet: the next try
        // answers as RFB 3.8).
        _ if apple => {
            if !offered.contains(&SECURITY_APPLE_SRP) {
                return Err(VncError::AppleProfileUnavailable(format!(
                    "no SRP login among {}",
                    offered.iter().map(|t| security_name(*t)).collect::<Vec<_>>().join(", ")
                )));
            }
            SECURITY_APPLE_SRP
        }
        Some(only) => match only.iter().copied().find(|t| offered.contains(t)) {
            Some(SECURITY_VNC_AUTH) if !have_password => return Err(VncError::PasswordNeeded),
            Some(chosen)
            if [SECURITY_NONE, SECURITY_VNC_AUTH, SECURITY_TIGHT, SECURITY_VENCRYPT, SECURITY_ARD, SECURITY_XVP, SECURITY_MSLOGON2, SECURITY_SASL]
                .contains(&chosen)
                || crate::ra2::Variant::ALL.contains(&chosen) =>
        {
            chosen
        }
            _ => return Err(VncError::Unsupported(format!("the server offers none of the security types {only:?}"))),
        },
        None => choose_security(
            &offered,
            Have { password: have_password, user: !config.username.is_empty(), target: !config.xvp_target.is_empty() },
            avoid.vencrypt,
        )?,
    };
    // A pinned server spoke an encrypted, authenticated type before.
    if config.require_tls && chosen != SECURITY_VENCRYPT && !RA2_ENCRYPTED.contains(&chosen) {
        return Err(VncError::TlsGone);
    }
    // The Tight security type adds the server's capability lists after
    // ServerInit.
    let mut tight_extensions = false;
    // A Mac reads type 36 and the first SRP message from one delivery:
    // the login writes both.
    if version != Version::V3_3 && chosen != SECURITY_APPLE_SRP {
        stream.write_u8(chosen).await.map_err(before)?;
    }
    let mut wrapping_key = None;

    match chosen {
        SECURITY_NONE => {
            // Only 3.8 answers a None with a result.
            if version == Version::V3_8 {
                security_result(&mut stream, version).await?;
            }
        }
        SECURITY_XVP => {
            // The login name and the machine wanted (rfbproto has the
            // server send them; every client and proxy has the CLIENT
            // send them, as noVNC does), then VNC Authentication.
            let (user, target) = (config.username.as_bytes(), config.xvp_target.as_bytes());
            let (Ok(user_len), Ok(target_len)) = (u8::try_from(user.len()), u8::try_from(target.len())) else {
                return Err(VncError::Unsupported("an xvp login name or target longer than 255 bytes".into()));
            };
            let mut said = vec![user_len, target_len];
            said.extend_from_slice(user);
            said.extend_from_slice(target);
            stream.write_all(&said).await.map_err(before)?;
            let mut challenge = [0u8; 16];
            stream.read_exact(&mut challenge).await.map_err(before)?;
            let response = vnc_auth_response(config.password.expose_secret(), &challenge);
            stream.write_all(&response).await.map_err(before)?;
            security_result(&mut stream, version).await?;
        }
        SECURITY_MSLOGON2 => ms_logon2(&mut stream, config).await.and(security_result(&mut stream, version).await)?,
        SECURITY_SASL => {
            crate::sasl::authenticate(&mut stream, config, false).await?;
            security_result(&mut stream, version).await?;
        }
        SECURITY_VNC_AUTH => {
            let mut challenge = [0u8; 16];
            stream.read_exact(&mut challenge).await.map_err(before)?;
            let response = vnc_auth_response(config.password.expose_secret(), &challenge);
            stream.write_all(&response).await.map_err(before)?;
            security_result(&mut stream, version).await?;
        }
        SECURITY_VENCRYPT => {
            stream = vencrypt(stream, config, check).await?;
        }
        SECURITY_TIGHT => {
            tight_security(&mut stream, config, version).await?;
            tight_extensions = true;
        }
        SECURITY_ARD => apple_remote_desktop(&mut stream, config, version).await?,
        SECURITY_APPLE_SRP => {
            wrapping_key = Some(crate::apple::srp::login(&mut stream, config).await?);
            security_result(&mut stream, Version::V3_8).await?;
        }
        ra2 if crate::ra2::Variant::ALL.contains(&ra2) => {
            stream = crate::ra2::handshake(stream, crate::ra2::Variant(ra2), config, check).await?;
            // The result comes through the layer (encrypted, or not for
            // the "ne" ones), with a reason as in 3.8.
            security_result(&mut stream, Version::V3_8).await?;
        }
        other => unreachable!("security type {other} was chosen but has no arm"),
    }

    // ClientInit, then the server's ServerInit (RFC 6143 7.3). The Apple
    // profile's is 0x81, shared with Apple's own flag, as Screen Sharing
    // and Remora send it.
    stream.write_u8(if apple { 0x81 } else { u8::from(config.shared) }).await.map_err(after)?;
    let width = if apple {
        // Nothing at all within the wait: the Mac's lost wake-up (a
        // partial ServerInit is not that, and is waited for).
        let first = match tokio::time::timeout(SERVER_INIT_WAIT, stream.read_u8()).await {
            Err(_) => return Err(VncError::ServerInitWithheld),
            Ok(first) => first.map_err(after)?,
        };
        u16::from_be_bytes([first, stream.read_u8().await.map_err(after)?])
    } else {
        stream.read_u16().await.map_err(after)?
    };
    let height = stream.read_u16().await.map_err(after)?;
    // The server's own pixel format: replaced by ours right after.
    wire::skip(&mut stream, 16).await.map_err(after)?;
    let raw_name = wire::sized(&mut stream, wire::MAX_TEXT).await.map_err(after)?;
    let mut name = wire::latin1_or_utf8(&raw_name);
    let mut profile = None;
    if let Some(key) = wrapping_key {
        // The profile's ServerInit extends the name: a zero byte, two
        // bytes, a 32-bit set of flags and 16 more before the name itself.
        // Flag 4 asks the viewer to choose a session (another user at the
        // Mac's screen), which this client does not do.
        // Either ends this connection after an accepted login: the next
        // dial speaks RFB 3.8 (no refused password goes again).
        if raw_name.len() < 22 || raw_name[0] != 0 {
            return Err(VncError::AppleProfileUnavailable("a ServerInit without the profile's extension".into()));
        }
        if u32::from_be_bytes(raw_name[2..6].try_into().expect("4 bytes")) & 4 != 0 {
            return Err(VncError::AppleProfileUnavailable("a choice of sessions, which this client does not make".into()));
        }
        name = wire::latin1_or_utf8(&raw_name[22..]);
        let (records, clipboard_changed) = crate::apple::start_records(stream, &key).await?;
        stream = records;
        profile = Some(crate::apple::Profile { clipboard_changed });
    }
    let mut tight_files = None;
    if tight_extensions {
        // The interaction capabilities (TightVNC's protocol): three counts
        // and padding, then 16 bytes per server message, client message
        // and encoding it knows. Read for the file transfer (every record
        // of it must be there: libvncserver sends these counts with the
        // records left unfilled when its file transfer is off).
        let server_messages = stream.read_u16().await.map_err(after)?;
        let client_messages = stream.read_u16().await.map_err(after)?;
        let encodings = stream.read_u16().await.map_err(after)?;
        wire::skip(&mut stream, 2).await.map_err(after)?;
        let mut server = Vec::with_capacity(usize::from(server_messages));
        for _ in 0..server_messages {
            server.push(capability(&mut stream).await.map_err(after)?);
        }
        let mut client = Vec::with_capacity(usize::from(client_messages));
        for _ in 0..client_messages {
            client.push(capability(&mut stream).await.map_err(after)?);
        }
        wire::skip(&mut stream, usize::from(encodings) * 16).await.map_err(after)?;
        let has = |list: &[[u8; 16]], (code, vendor, name): &(u32, &[u8; 4], &[u8; 8])| {
            list.iter().any(|c| c[..4] == code.to_be_bytes() && &c[4..8] == *vendor && &c[8..] == *name)
        };
        tight_files = if crate::files::tight2::SERVER_CAPS.iter().all(|cap| has(&server, cap))
            && crate::files::tight2::CLIENT_CAPS.iter().all(|cap| has(&client, cap))
        {
            Some(TightFiles::V2)
        } else if crate::files::tight1::SERVER_CAPS.iter().all(|cap| has(&server, cap))
            && crate::files::tight1::CLIENT_CAPS.iter().all(|cap| has(&client, cap))
        {
            Some(TightFiles::V1)
        } else {
            None
        };
    }
    if !crate::decode::desktop_size_ok(width, height) {
        return Err(VncError::Protocol(format!("a {width}x{height} desktop")));
    }
    // UltraVNC's file transfer has no capability: its servers say it with
    // RFB 3.4 / 3.6 (libvncserver's `-rfbversion 3.6`, old UltraVNC) or
    // by offering UltraVNC's own security type (17).
    let ultra_files = if profile.is_some() {
        None
    } else if matches!(&banner[8..11], b"004" | b"006") {
        Some(crate::files::ultra::Server::Other)
    } else if version != Version::V3_3 && offered.contains(&SECURITY_ULTRA) {
        Some(crate::files::ultra::Server::UltraVnc)
    } else {
        None
    };
    Ok(Connected { stream, width, height, name, apple: profile, ultra_files, tight_files })
}

/// The security type to ask for among the server's: the ones this client
/// can do, the safest first (VeNCrypt, unless the last try found only TLS
/// it cannot do; then VNC Authentication over None when a password is
/// known, None first when it is not, so a server offering both does not
/// ask for one). Nothing usable is said by name; a password that would be
/// needed and is not known ends here, before anything is sent.
/// What the host knows of its login.
#[derive(Debug, Clone, Copy)]
struct Have {
    password: bool,
    user: bool,
    /// An xvp target machine.
    target: bool,
}

fn choose_security(offered: &[u8], have: Have, avoid_vencrypt: bool) -> Result<u8, VncError> {
    let Have { password: have_password, user: have_user, target: have_target } = have;
    // Best first: the session encrypted with the server authenticated
    // (VeNCrypt's X509, RSA-AES), a Mac's account login when the host
    // names a user, the login encrypted (RSA-AES's handshake-only forms),
    // then TightVNC's own (it wraps the next two), VNC Authentication
    // and None.
    let mut preference: Vec<u8> = Vec::with_capacity(12);
    if !avoid_vencrypt {
        preference.push(SECURITY_VENCRYPT);
    }
    preference.extend(RA2_ENCRYPTED);
    if have_user {
        preference.push(SECURITY_ARD);
    }
    preference.extend(RA2_HANDSHAKE_ONLY);
    // The host names a machine behind an xvp proxy: that login.
    if have_target {
        preference.push(SECURITY_XVP);
    }
    // A login with a user: SASL (QEMU; SCRAM keeps the password here),
    // then UltraVNC's Windows account, before the server's own VNC
    // password.
    if have_user {
        preference.push(SECURITY_SASL);
        preference.push(SECURITY_MSLOGON2);
    }
    // TightVNC's own type wraps the same two logins (no tunnel taken) and
    // brings its capabilities (its file transfer): before them.
    preference.push(SECURITY_TIGHT);
    if have_password {
        preference.extend([SECURITY_VNC_AUTH, SECURITY_NONE]);
    } else {
        preference.extend([SECURITY_NONE, SECURITY_VNC_AUTH]);
    }
    // Without a password, a type that always asks for one comes after
    // every type that may not.
    let always_asks =
        |t: u8| {
            [SECURITY_VNC_AUTH, SECURITY_ARD, SECURITY_XVP, SECURITY_MSLOGON2, SECURITY_SASL].contains(&t)
                || crate::ra2::Variant::ALL.contains(&t)
        };
    let usable: Vec<u8> = preference.iter().copied().filter(|t| offered.contains(t)).collect();
    let chosen = if have_password { usable.first().copied() } else { usable.iter().copied().find(|t| !always_asks(*t)).or(usable.first().copied()) };
    match chosen {
        Some(t) if always_asks(t) && !have_password => Err(VncError::PasswordNeeded),
        Some(chosen) => Ok(chosen),
        // Apple's login is all a Mac offers, and the host names no user.
        // A Mac's or UltraVNC's account login is all the server offers,
        // and the host names no user.
        None if [SECURITY_ARD, SECURITY_MSLOGON2, SECURITY_SASL].iter().any(|t| offered.contains(t)) => {
            Err(VncError::UsernameNeeded)
        }
        // An xvp proxy, and the host names no machine behind it.
        None if offered.contains(&SECURITY_XVP) => Err(VncError::TargetNeeded),
        None => Err(VncError::Unsupported(format!(
            "the server offers only security types this client does not support ({})",
            offered.iter().map(|t| security_name(*t)).collect::<Vec<_>>().join(", ")
        ))),
    }
}

/// VeNCrypt (rfbproto 7.2.19): version 0.2, the subtype, then TLS with
/// the server's certificate checked, and the login inside it. The stream
/// after it is the TLS one.
async fn vencrypt(
    mut stream: Box<dyn VncStream>,
    config: &VncConfig,
    check: CertificateCheck,
) -> Result<Box<dyn VncStream>, VncError> {
    let before = |e| io_error(Stage::BeforeLogin, e);
    let major = stream.read_u8().await.map_err(before)?;
    let minor = stream.read_u8().await.map_err(before)?;
    if (major, minor) < (0, 2) {
        return Err(VncError::Unsupported(format!("VeNCrypt {major}.{minor}, which this client does not speak")));
    }
    stream.write_all(&[0, 2]).await.map_err(before)?;
    if stream.read_u8().await.map_err(before)? != 0 {
        return Err(VncError::Unsupported("the server refused VeNCrypt 0.2".into()));
    }
    let count = stream.read_u8().await.map_err(before)?;
    let mut subtypes = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        subtypes.push(stream.read_u32().await.map_err(before)?);
    }
    let subtype = match choose_subtype(&subtypes, !config.username.is_empty(), !config.password.is_empty(), config.require_tls) {
        // Pinned: nothing else is chosen instead (anonymous TLS included).
        Err(VncError::NoUsableTls(_)) if config.require_tls => return Err(VncError::TlsGone),
        other => other?,
    };
    stream.write_u32(subtype).await.map_err(before)?;
    if stream.read_u8().await.map_err(before)? != 1 {
        return Err(VncError::Refused("the server did not take the VeNCrypt subtype it offered".into()));
    }
    let mut stream = match subtype {
        TLS_NONE | TLS_VNC | TLS_PLAIN | TLS_SASL | TLS_IDENT => crate::anon_tls::upgrade(stream).await?,
        IDENT => stream,
        _ => crate::tls::upgrade(stream, &config.server_name, check).await?,
    };
    match subtype {
        X509_VNC | TLS_VNC => {
            let mut challenge = [0u8; 16];
            stream.read_exact(&mut challenge).await.map_err(before)?;
            let response = vnc_auth_response(config.password.expose_secret(), &challenge);
            stream.write_all(&response).await.map_err(before)?;
        }
        X509_SASL | TLS_SASL => crate::sasl::authenticate(&mut stream, config, true).await?,
        IDENT | TLS_IDENT | X509_IDENT => {
            let user = config.username.as_bytes();
            let mut said = (user.len() as u32).to_be_bytes().to_vec();
            said.extend_from_slice(user);
            stream.write_all(&said).await.map_err(before)?;
        }
        X509_PLAIN | TLS_PLAIN => {
            let user = config.username.as_bytes();
            let password = zeroize::Zeroizing::new(config.password.expose_secret().as_bytes().to_vec());
            let mut login = zeroize::Zeroizing::new(Vec::with_capacity(8 + user.len() + password.len()));
            login.extend_from_slice(&(user.len() as u32).to_be_bytes());
            login.extend_from_slice(&(password.len() as u32).to_be_bytes());
            login.extend_from_slice(user);
            login.extend_from_slice(&password);
            stream.write_all(&login).await.map_err(before)?;
        }
        _ => {}
    }
    // VeNCrypt answers every subtype with a result (it needs 3.7 or later,
    // where the reason follows only from 3.8; servers send one anyway).
    security_result(&mut stream, Version::V3_8).await?;
    Ok(stream)
}

/// Apple Remote Desktop (type 30, macOS Screen Sharing): Diffie-Hellman
/// over the server's generator and prime, the shared secret's MD5 as an
/// AES-128 key, and the login name and password (64 bytes each, NUL
/// ended, the rest random) encrypted with it, sent with this side's
/// public key.
async fn apple_remote_desktop(stream: &mut Box<dyn VncStream>, config: &VncConfig, version: Version) -> Result<(), VncError> {
    let before = |e| io_error(Stage::BeforeLogin, e);
    let generator = stream.read_u16().await.map_err(before)?;
    let key_len = usize::from(stream.read_u16().await.map_err(before)?);
    if !(16..=1024).contains(&key_len) {
        return Err(VncError::Protocol(format!("an Apple key of {key_len} bytes")));
    }
    let prime = wire::bytes(stream, key_len).await.map_err(before)?;
    let server_public = wire::bytes(stream, key_len).await.map_err(before)?;
    let (ciphertext, public) = ard_login(generator, &prime, &server_public, &config.username, config.password.expose_secret())?;
    let mut message = ciphertext.to_vec();
    message.extend_from_slice(&public);
    stream.write_all(&message).await.map_err(before)?;
    security_result(stream, version).await
}

/// The login message of Apple Remote Desktop: the encrypted 128 bytes and
/// this side's public key, `prime.len()` bytes.
fn ard_login(
    generator: u16,
    prime: &[u8],
    server_public: &[u8],
    username: &str,
    password: &str,
) -> Result<([u8; 128], Vec<u8>), VncError> {
    use aes::cipher::{BlockCipherEncrypt as _, KeyInit as _};
    use md5::Digest as _;
    use num_bigint::BigUint;
    if username.len() > 63 || password.len() > 63 {
        return Err(VncError::Unsupported("Apple Remote Desktop takes a login name and password of at most 63 bytes".into()));
    }
    let random = |len: usize| -> Result<Vec<u8>, VncError> {
        let mut bytes = vec![0u8; len];
        getrandom::fill(&mut bytes).map_err(|e| VncError::Session(format!("the random source: {e}")))?;
        Ok(bytes)
    };
    let p = BigUint::from_bytes_be(prime);
    let one = BigUint::from(1u8);
    if p <= one {
        return Err(VncError::Protocol("an Apple prime that is not one".into()));
    }
    // A private exponent in [1, p - 1).
    let private = BigUint::from_bytes_be(&random(prime.len())?) % (&p - &one);
    let private = if private == BigUint::default() { one.clone() } else { private };
    let public = BigUint::from(generator).modpow(&private, &p);
    let secret = BigUint::from_bytes_be(server_public).modpow(&private, &p);
    let pad = |n: &BigUint| {
        let bytes = n.to_bytes_be();
        let mut padded = vec![0u8; prime.len().saturating_sub(bytes.len())];
        padded.extend_from_slice(&bytes);
        padded
    };
    let secret = zeroize::Zeroizing::new(pad(&secret));
    let key: [u8; 16] = md5::Md5::digest(&*secret).into();
    let mut login = [0u8; 128];
    login.copy_from_slice(&random(128)?);
    login[..username.len()].copy_from_slice(username.as_bytes());
    login[username.len()] = 0;
    login[64..64 + password.len()].copy_from_slice(password.as_bytes());
    login[64 + password.len()] = 0;
    let cipher = aes::Aes128::new(&key.into());
    for block in login.as_chunks_mut::<16>().0 {
        let mut array = (*block).into();
        cipher.encrypt_block(&mut array);
        *block = array.into();
    }
    Ok((login, pad(&public)))
}

/// The Tight security type (TightVNC's, number 16): a tunnel (only "no
/// tunnel" is taken) and an authentication among the server's
/// capabilities (VNC Authentication with a password, else none), then the
/// result. ServerInit then carries the server's capability lists.
async fn tight_security(stream: &mut Box<dyn VncStream>, config: &VncConfig, version: Version) -> Result<(), VncError> {
    const NO_TUNNEL: u32 = 0;
    const AUTH_NONE: u32 = 1;
    const AUTH_VNC: u32 = 2;
    let before = |e| io_error(Stage::BeforeLogin, e);
    let tunnels = read_capabilities(stream).await.map_err(before)?;
    if !tunnels.is_empty() {
        if !tunnels.contains(&NO_TUNNEL) {
            return Err(VncError::Unsupported("the server's Tight security asks for a tunnel this client does not have".into()));
        }
        stream.write_u32(NO_TUNNEL).await.map_err(before)?;
    }
    let auths = read_capabilities(stream).await.map_err(before)?;
    let have_password = !config.password.is_empty();
    let chosen = if auths.is_empty() {
        None
    } else if have_password && auths.contains(&AUTH_VNC) {
        Some(AUTH_VNC)
    } else if auths.contains(&AUTH_NONE) {
        Some(AUTH_NONE)
    } else if auths.contains(&AUTH_VNC) {
        return Err(VncError::PasswordNeeded);
    } else {
        return Err(VncError::Unsupported(format!("the server's Tight security offers only authentication {auths:?}")));
    };
    if let Some(code) = chosen {
        stream.write_u32(code).await.map_err(before)?;
    }
    if chosen == Some(AUTH_VNC) {
        let mut challenge = [0u8; 16];
        stream.read_exact(&mut challenge).await.map_err(before)?;
        let response = vnc_auth_response(config.password.expose_secret(), &challenge);
        stream.write_all(&response).await.map_err(before)?;
        return security_result(stream, version).await;
    }
    // No authentication: 3.8 still answers with a result.
    if version == Version::V3_8 {
        security_result(stream, version).await?;
    }
    Ok(())
}

/// One 16-byte Tight capability record (code, vendor, name).
async fn capability(stream: &mut Box<dyn VncStream>) -> std::io::Result<[u8; 16]> {
    let mut record = [0u8; 16];
    stream.read_exact(&mut record).await?;
    Ok(record)
}

/// A Tight capability list: a `u32` count, then 16 bytes each (code,
/// vendor, name); the codes.
async fn read_capabilities(stream: &mut Box<dyn VncStream>) -> std::io::Result<Vec<u32>> {
    let count = stream.read_u32().await?;
    if count > 64 {
        return Err(wire::invalid(format!("{count} Tight capabilities")));
    }
    let mut codes = Vec::with_capacity(count as usize);
    for _ in 0..count {
        codes.push(stream.read_u32().await?);
        wire::skip(stream, 12).await?;
    }
    Ok(codes)
}

/// The subtype to ask for: X509 before anonymous TLS (which authenticates
/// no server, and is never chosen for a pinned endpoint), and within each
/// Plain when a login name and password are known, VNC Authentication
/// with a password, none otherwise; a password needed and not known, or
/// nothing usable, said.
fn choose_subtype(offered: &[u32], have_user: bool, have_password: bool, pinned: bool) -> Result<u32, VncError> {
    let mut families = vec![[X509_SASL, X509_PLAIN, X509_IDENT, X509_VNC, X509_NONE]];
    if !pinned {
        families.push([TLS_SASL, TLS_PLAIN, TLS_IDENT, TLS_VNC, TLS_NONE]);
        // Ident sends no secret: it may go without TLS.
        families.push([NO_SUBTYPE, NO_SUBTYPE, IDENT, NO_SUBTYPE, NO_SUBTYPE]);
    }
    let mut needs_password = false;
    for [sasl, plain, ident, vnc, none] in families {
        // A login with a user: SASL (SCRAM keeps the password here) before
        // Plain (the password itself, inside TLS).
        if have_user && have_password && offered.contains(&sasl) {
            return Ok(sasl);
        }
        if have_user && have_password && offered.contains(&plain) {
            return Ok(plain);
        }
        // The login name alone, when that is what the host knows (or what
        // the server takes besides a password it is not given).
        if have_user && !have_password && offered.contains(&ident) {
            return Ok(ident);
        }
        if have_password && offered.contains(&vnc) {
            return Ok(vnc);
        }
        if have_user && offered.contains(&ident) {
            return Ok(ident);
        }
        if none != NO_SUBTYPE && offered.contains(&none) {
            return Ok(none);
        }
        needs_password |= [sasl, plain, vnc].iter().any(|t| *t != NO_SUBTYPE && offered.contains(t));
    }
    if needs_password {
        return Err(VncError::PasswordNeeded);
    }
    Err(VncError::NoUsableTls(offered.iter().map(|t| subtype_name(*t)).collect::<Vec<_>>().join(", ")))
}

fn subtype_name(subtype: u32) -> String {
    match subtype {
        256 => "Plain without TLS".into(),
        257 => "TLSNone".into(),
        258 => "TLSVnc".into(),
        259 => "TLSPlain".into(),
        260 => "X509None".into(),
        261 => "X509Vnc".into(),
        262 => "X509Plain".into(),
        263 => "X509SASL".into(),
        264 => "TLSSASL".into(),
        265 => "Ident".into(),
        266 => "TLSIdent".into(),
        267 => "X509Ident".into(),
        other => format!("subtype {other}"),
    }
}

/// A security type's name, for a message.
fn security_name(kind: u8) -> String {
    match kind {
        1 => "None".into(),
        2 => "VNC Authentication".into(),
        5 => "RA2".into(),
        6 => "RA2ne".into(),
        13 => "RA2r".into(),
        129 => "RA2_256".into(),
        130 => "RA2ne_256".into(),
        133 => "RA2r_256".into(),
        16 => "Tight".into(),
        18 => "TLS".into(),
        19 => "VeNCrypt".into(),
        22 => "XVP".into(),
        30 => "Apple Remote Desktop".into(),
        33 | 35 | 36 => "Apple SRP".into(),
        113 | 114 => "MSLogon II".into(),
        other => format!("type {other}"),
    }
}

/// The SecurityResult (RFC 6143 7.1.3): 0 is OK; a failure carries a
/// reason from 3.8 on.
async fn security_result(stream: &mut Box<dyn VncStream>, version: Version) -> Result<(), VncError> {
    let after = |e| io_error(Stage::AfterLogin, e);
    match stream.read_u32().await.map_err(after)? {
        0 => Ok(()),
        _ if version == Version::V3_8 => Err(VncError::AuthFailed(wire::text(stream).await.map_err(after)?)),
        _ => Err(VncError::AuthFailed(String::new())),
    }
}

/// VNC Authentication (RFC 6143 7.2.2): the challenge encrypted with DES,
/// the key the password's first eight bytes with each byte's bits in
/// reverse order (the quirk every server shares).
/// MSLogon II (UltraVNC): the server's generator, modulus and public value
/// (8 bytes each, big-endian), this side's public value back, then the
/// login name (256 bytes) and password (64), NUL padded, each DES-CBC
/// encrypted under the shared secret (its bits reversed as VNC
/// Authentication takes a key, the secret itself as the IV), as UltraVNC
/// and libvncclient do. The SecurityResult follows.
async fn ms_logon2(stream: &mut Box<dyn VncStream>, config: &VncConfig) -> Result<(), VncError> {
    let before = |e| io_error(Stage::BeforeLogin, e);
    let generator = stream.read_u64().await.map_err(before)?;
    let modulus = stream.read_u64().await.map_err(before)?;
    let theirs = stream.read_u64().await.map_err(before)?;
    if modulus < 3 || generator < 2 || generator >= modulus || theirs == 0 || theirs >= modulus {
        return Err(VncError::Protocol("MSLogon II: parameters out of range".into()));
    }
    let (user, password) = (config.username.as_bytes(), config.password.expose_secret().as_bytes());
    if user.len() > 255 || password.len() > 63 {
        return Err(VncError::Unsupported("MSLogon II takes a login name of at most 255 bytes and a password of at most 63".into()));
    }
    let mut private = [0u8; 8];
    getrandom::fill(&mut private).map_err(|e| VncError::Session(format!("random bytes: {e}")))?;
    let private = u64::from_be_bytes(private) % (modulus - 2) + 1;
    let ours = mod_pow(generator, private, modulus);
    let key = mod_pow(theirs, private, modulus).to_be_bytes();
    let mut fields = zeroize::Zeroizing::new(vec![0u8; 256 + 64]);
    fields[..user.len()].copy_from_slice(user);
    fields[256..256 + password.len()].copy_from_slice(password);
    des_cbc_with_key_iv(&mut fields[..256], &key);
    des_cbc_with_key_iv(&mut fields[256..], &key);
    let mut out = ours.to_be_bytes().to_vec();
    out.extend_from_slice(&fields);
    stream.write_all(&out).await.map_err(before)?;
    Ok(())
}

/// `base ^ exponent mod modulus` over 64-bit numbers.
fn mod_pow(base: u64, mut exponent: u64, modulus: u64) -> u64 {
    let m = u128::from(modulus);
    let (mut result, mut base) = (1u128, u128::from(base) % m);
    while exponent > 0 {
        if exponent & 1 == 1 {
            result = result * base % m;
        }
        base = base * base % m;
        exponent >>= 1;
    }
    result as u64
}

/// UltraVNC's `EncryptBytes2`: DES-CBC over `data` (whole blocks), the
/// key's bits reversed for DES, the key itself as the IV.
fn des_cbc_with_key_iv(data: &mut [u8], key: &[u8; 8]) {
    use des::cipher::{BlockCipherEncrypt as _, KeyInit as _};
    let reversed = key.map(u8::reverse_bits);
    let cipher = des::Des::new(&reversed.into());
    let mut previous = *key;
    for block in data.as_chunks_mut::<8>().0 {
        for (b, p) in block.iter_mut().zip(previous) {
            *b ^= p;
        }
        let mut array = (*block).into();
        cipher.encrypt_block(&mut array);
        *block = array.into();
        previous = *block;
    }
}

fn vnc_auth_response(password: &str, challenge: &[u8; 16]) -> [u8; 16] {
    use des::cipher::{BlockCipherEncrypt as _, KeyInit as _};
    let mut key = zeroize::Zeroizing::new([0u8; 8]);
    for (k, b) in key.iter_mut().zip(password.bytes()) {
        *k = b.reverse_bits();
    }
    let cipher = des::Des::new(&(*key).into());
    let mut response = [0u8; 16];
    for (out, chunk) in response.as_chunks_mut::<8>().0.iter_mut().zip(challenge.as_chunks::<8>().0) {
        let mut array = (*chunk).into();
        cipher.encrypt_block(&mut array);
        *out = array.into();
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn have(password: bool, user: bool) -> Have {
        Have { password, user, target: false }
    }

    #[test]
    fn ultravncs_des_cbc_matches_openssls() {
        // Made with `openssl enc -des-cbc -K <key, bits reversed> -iv <key>
        // -nopad` over "ana" and "s3cret", NUL padded to 256 and 64 bytes.
        let key = [0x13, 0x37, 0xc0, 0xff, 0xee, 0x42, 0x09, 0x81];
        let mut user = [0u8; 256];
        user[..3].copy_from_slice(b"ana");
        des_cbc_with_key_iv(&mut user, &key);
        assert_eq!(&user[..16], &[0x9f, 0x3b, 0xd7, 0xa0, 0x45, 0x8b, 0x17, 0xac, 0x96, 0x06, 0x3d, 0xca, 0xc0, 0x9d, 0xfb, 0x1d]);
        assert_eq!(&user[248..], &[0x13, 0xc2, 0xb5, 0xd9, 0xfe, 0x89, 0xd9, 0xfe]);
        let mut password = [0u8; 64];
        password[..6].copy_from_slice(b"s3cret");
        des_cbc_with_key_iv(&mut password, &key);
        assert_eq!(&password[..8], &[0xc2, 0x8f, 0x56, 0x55, 0xb4, 0x51, 0x58, 0xd7]);
        assert_eq!(&password[56..], &[0xca, 0xdd, 0xa0, 0x22, 0x10, 0x54, 0xeb, 0x7f]);
    }

    #[test]
    fn mslogon2_is_chosen_with_a_user_and_its_dh_agrees() {
        assert_eq!(choose_security(&[2, 113], have(true, true), false).unwrap(), SECURITY_MSLOGON2);
        assert_eq!(choose_security(&[2, 113], have(true, false), false).unwrap(), SECURITY_VNC_AUTH);
        assert!(matches!(choose_security(&[113], have(true, false), false), Err(VncError::UsernameNeeded)));
        // Both sides of a 64-bit exchange reach the same secret.
        let (p, g) = (0xffff_ffff_ffff_ffc5u64, 5u64);
        let (a, b) = (0x1234_5678_9abc_def0u64 % p, 0x0fed_cba9_8765_4321u64 % p);
        assert_eq!(mod_pow(mod_pow(g, a, p), b, p), mod_pow(mod_pow(g, b, p), a, p));
        assert_eq!(mod_pow(3, 4, 7), 4);
    }

    #[test]
    fn ident_goes_with_a_name_and_no_password_never_before_a_password_login() {
        // A name, no password: Ident, TLS first.
        assert_eq!(choose_subtype(&[265, 266, 261], true, false, false).unwrap(), TLS_IDENT);
        assert_eq!(choose_subtype(&[265], true, false, false).unwrap(), IDENT);
        // With a password, VNC Authentication over Ident.
        assert_eq!(choose_subtype(&[266, 258], true, true, false).unwrap(), TLS_VNC);
        // A pinned endpoint: X509 only.
        assert!(choose_subtype(&[265, 266], true, false, true).is_err());
        assert_eq!(choose_subtype(&[267], true, false, true).unwrap(), X509_IDENT);
        // No name: never Ident.
        assert!(choose_subtype(&[265], false, false, false).is_err());
    }

    #[test]
    fn an_xvp_proxy_is_logged_into_only_with_a_target() {
        let with_target = Have { password: true, user: true, target: true };
        assert_eq!(choose_security(&[2, 22], with_target, false).unwrap(), SECURITY_XVP);
        assert_eq!(choose_security(&[2, 22], have(true, true), false).unwrap(), SECURITY_VNC_AUTH);
        assert!(matches!(choose_security(&[22], have(true, true), false), Err(VncError::TargetNeeded)));
        assert!(matches!(
            choose_security(&[22], Have { password: false, user: true, target: true }, false),
            Err(VncError::PasswordNeeded)
        ));
    }

    #[test]
    fn the_version_spoken_is_the_nearest_rfb_defines() {
        assert_eq!(Version::parse(b"RFB 003.008\n").unwrap(), Version::V3_8);
        assert_eq!(Version::parse(b"RFB 003.889\n").unwrap(), Version::V3_8);
        assert_eq!(Version::parse(b"RFB 003.007\n").unwrap(), Version::V3_7);
        assert_eq!(Version::parse(b"RFB 003.006\n").unwrap(), Version::V3_3);
        assert!(matches!(Version::parse(b"RFB 004.000\n"), Err(VncError::Unsupported(_))));
        assert!(matches!(Version::parse(b"SSH-2.0-x\r\n\0"), Err(VncError::Unsupported(_))));
    }

    #[test]
    fn the_security_type_is_this_clients_choice() {
        assert_eq!(choose_security(&[1, 2], have(true, false), false).unwrap(), SECURITY_VNC_AUTH);
        assert_eq!(choose_security(&[1, 2], have(false, false), false).unwrap(), SECURITY_NONE);
        assert!(matches!(choose_security(&[2], have(false, false), false), Err(VncError::PasswordNeeded)));
        // VeNCrypt first, unless the last try found nothing usable in it.
        assert_eq!(choose_security(&[2, 19], have(true, false), false).unwrap(), SECURITY_VENCRYPT);
        assert_eq!(choose_security(&[2, 19], have(true, false), true).unwrap(), SECURITY_VNC_AUTH);
        assert_eq!(choose_security(&[16], have(true, false), false).unwrap(), SECURITY_TIGHT);
        assert_eq!(choose_security(&[2, 16], have(true, false), false).unwrap(), SECURITY_TIGHT);
        assert_eq!(choose_security(&[1, 16], have(false, false), false).unwrap(), SECURITY_TIGHT);
        // A Mac: its account login when the host names a user, its VNC
        // password otherwise, and a login name asked for when it offers
        // nothing else.
        assert_eq!(choose_security(&[30, 2], have(true, true), false).unwrap(), SECURITY_ARD);
        assert_eq!(choose_security(&[30, 2], have(true, false), false).unwrap(), SECURITY_VNC_AUTH);
        assert!(matches!(choose_security(&[30], have(true, false), false), Err(VncError::UsernameNeeded)));
        assert!(matches!(choose_security(&[30], have(false, true), false), Err(VncError::PasswordNeeded)));
        // RealVNC's RSA-AES: the session-encrypting form over the rest;
        // without a password, None where the server also offers it.
        assert_eq!(choose_security(&[2, 6, 5], have(true, false), false).unwrap(), 5);
        assert_eq!(choose_security(&[5, 129], have(true, false), false).unwrap(), 129);
        assert_eq!(choose_security(&[1, 5], have(false, false), false).unwrap(), SECURITY_NONE);
        assert!(matches!(choose_security(&[5], have(false, false), false), Err(VncError::PasswordNeeded)));
        match choose_security(&[19, 35], have(true, false), true) {
            Err(VncError::Unsupported(text)) => assert!(text.contains("VeNCrypt") && text.contains("Apple SRP"), "{text}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_apple_login_is_what_a_server_holding_its_side_of_the_secret_reads() {
        use aes::cipher::{BlockCipherDecrypt as _, KeyInit as _};
        use md5::Digest as _;
        use num_bigint::BigUint;
        // The server's half: a prime (2^127 - 1), generator 2, its private
        // exponent and public key.
        let p: BigUint = (BigUint::from(1u8) << 127usize) - BigUint::from(1u8);
        let prime = p.to_bytes_be();
        let server_private = BigUint::from(0x1234_5678_9abc_def0_u64);
        let server_public = BigUint::from(2u8).modpow(&server_private, &p).to_bytes_be();
        let mut padded_public = vec![0u8; prime.len() - server_public.len()];
        padded_public.extend_from_slice(&server_public);
        let (ciphertext, client_public) = ard_login(2, &prime, &padded_public, "alice", "s3cret").unwrap();
        assert_eq!(client_public.len(), prime.len());
        // The server derives the same secret from the client's public key.
        let secret = BigUint::from_bytes_be(&client_public).modpow(&server_private, &p).to_bytes_be();
        let mut padded_secret = vec![0u8; prime.len() - secret.len()];
        padded_secret.extend_from_slice(&secret);
        let key: [u8; 16] = md5::Md5::digest(&padded_secret).into();
        let cipher = aes::Aes128::new(&key.into());
        let mut plain = ciphertext;
        for block in plain.as_chunks_mut::<16>().0 {
            let mut array = (*block).into();
            cipher.decrypt_block(&mut array);
            *block = array.into();
        }
        assert_eq!(&plain[..6], b"alice\0");
        assert_eq!(&plain[64..71], b"s3cret\0");
        // Past 63 bytes the field cannot hold it.
        assert!(ard_login(2, &prime, &padded_public, &"a".repeat(64), "x").is_err());
    }

    #[test]
    fn the_vencrypt_subtype_is_an_x509_one_and_never_plain_in_the_clear() {
        assert_eq!(choose_subtype(&[256, 260, 261, 262], true, true, false).unwrap(), X509_PLAIN);
        assert_eq!(choose_subtype(&[256, 260, 261, 262], false, true, false).unwrap(), X509_VNC);
        assert_eq!(choose_subtype(&[260, 261], false, false, false).unwrap(), X509_NONE);
        assert!(matches!(choose_subtype(&[261], false, false, false), Err(VncError::PasswordNeeded)));
        // Anonymous TLS after X509, and never for a pinned endpoint.
        assert_eq!(choose_subtype(&[258, 260], false, true, false).unwrap(), X509_NONE);
        assert_eq!(choose_subtype(&[256, 258], true, true, false).unwrap(), TLS_VNC);
        match choose_subtype(&[256, 258], true, true, true) {
            Err(VncError::NoUsableTls(text)) => assert!(text.contains("TLSVnc") && text.contains("Plain"), "{text}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn vnc_authentication_matches_the_reference() {
        // The key is "password" with each byte's bits reversed
        // (0e86ceceeef64e26); the vector is OpenSSL's DES-ECB of this
        // challenge under that key.
        let challenge: [u8; 16] = *b"0123456789abcdef";
        let response = vnc_auth_response("password", &challenge);
        assert_eq!(
            response,
            [0x56, 0x45, 0xab, 0xeb, 0x5f, 0x1e, 0x64, 0x75, 0xe8, 0xfe, 0xb1, 0x1b, 0xeb, 0x66, 0xea, 0x19]
        );
        let again = vnc_auth_response("password\u{0}ignored-past-eight", &challenge);
        assert_eq!(response, again, "only the first eight bytes count");
        assert_ne!(response, vnc_auth_response("passwore", &challenge));
    }

    #[tokio::test]
    async fn the_xvp_login_says_the_user_and_the_target_then_answers_the_challenge() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let (client, mut server) = tokio::io::duplex(1 << 16);
        let config = VncConfig {
            server_name: "proxy".into(),
            username: "ana".into(),
            xvp_target: "vm-7".into(),
            password: oryxis_desktop::Password::new("s3cret"),
            shared: true,
            apple_profile: true,
            clipboard: true,
            reconnect: Default::default(),
            encodings: None,
            security: None,
            require_tls: false,
            openh264_library: None,
            quality: Default::default(),
            view_only: false,
            audio: false,
            audio_tap: None,
            tally: None,
        };
        let proxy = tokio::spawn(async move {
            server.write_all(b"RFB 003.008\n").await.unwrap();
            let mut banner = [0u8; 12];
            server.read_exact(&mut banner).await.unwrap();
            server.write_all(&[2, 2, 22]).await.unwrap();
            assert_eq!(server.read_u8().await.unwrap(), 22);
            let mut lengths = [0u8; 2];
            server.read_exact(&mut lengths).await.unwrap();
            let mut said = vec![0u8; usize::from(lengths[0]) + usize::from(lengths[1])];
            server.read_exact(&mut said).await.unwrap();
            let challenge = [7u8; 16];
            server.write_all(&challenge).await.unwrap();
            let mut response = [0u8; 16];
            server.read_exact(&mut response).await.unwrap();
            assert_eq!(response, vnc_auth_response("s3cret", &challenge));
            server.write_all(&0u32.to_be_bytes()).await.unwrap();
            // ClientInit, then a 4x2 ServerInit with no name.
            server.read_u8().await.unwrap();
            let mut init = vec![0, 4, 0, 2];
            init.extend_from_slice(&[0; 16]);
            init.extend_from_slice(&0u32.to_be_bytes());
            server.write_all(&init).await.unwrap();
            (lengths, said)
        });
        let connected = connect(client, &config, std::sync::Arc::new(|_| false)).await.unwrap();
        assert_eq!(connected.desktop_size(), (4, 2));
        let (lengths, said) = proxy.await.unwrap();
        assert_eq!(lengths, [3, 4]);
        assert_eq!(said, b"anavm-7");
    }

    #[tokio::test]
    async fn the_mslogon2_login_carries_the_account_under_the_shared_secret() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let (client, mut server) = tokio::io::duplex(1 << 16);
        let config = VncConfig {
            server_name: "ultravnc".into(),
            username: "ana".into(),
            xvp_target: String::new(),
            password: oryxis_desktop::Password::new("s3cret"),
            shared: true,
            apple_profile: true,
            clipboard: true,
            reconnect: Default::default(),
            encodings: None,
            security: None,
            require_tls: false,
            openh264_library: None,
            quality: Default::default(),
            view_only: false,
            audio: false,
            audio_tap: None,
            tally: None,
        };
        let ultravnc = tokio::spawn(async move {
            let (p, g, secret) = (0xffff_ffff_ffff_ffc5u64, 5u64, 0x1357_9bdf_2468_ace0u64);
            server.write_all(b"RFB 003.008\n").await.unwrap();
            let mut banner = [0u8; 12];
            server.read_exact(&mut banner).await.unwrap();
            server.write_all(&[2, 2, 113]).await.unwrap();
            assert_eq!(server.read_u8().await.unwrap(), 113);
            for value in [g, p, mod_pow(g, secret, p)] {
                server.write_all(&value.to_be_bytes()).await.unwrap();
            }
            let theirs = server.read_u64().await.unwrap();
            let key = mod_pow(theirs, secret, p).to_be_bytes();
            let mut fields = vec![0u8; 320];
            server.read_exact(&mut fields).await.unwrap();
            let mut expected = vec![0u8; 320];
            expected[..3].copy_from_slice(b"ana");
            expected[256..262].copy_from_slice(b"s3cret");
            des_cbc_with_key_iv(&mut expected[..256], &key);
            des_cbc_with_key_iv(&mut expected[256..], &key);
            assert_eq!(fields, expected);
            server.write_all(&0u32.to_be_bytes()).await.unwrap();
            server.read_u8().await.unwrap();
            let mut init = vec![0, 4, 0, 2];
            init.extend_from_slice(&[0; 16]);
            init.extend_from_slice(&0u32.to_be_bytes());
            server.write_all(&init).await.unwrap();
        });
        let connected = connect(client, &config, std::sync::Arc::new(|_| false)).await.unwrap();
        assert_eq!(connected.desktop_size(), (4, 2));
        ultravnc.await.unwrap();
    }

    /// A stream that keeps each write it is given, as it was given.
    struct Writes {
        inner: tokio::io::DuplexStream,
        seen: std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    }

    impl tokio::io::AsyncRead for Writes {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }

    impl tokio::io::AsyncWrite for Writes {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            let written = std::pin::Pin::new(&mut self.inner).poll_write(cx, buf);
            if let std::task::Poll::Ready(Ok(n)) = written {
                self.seen.lock().unwrap().push(buf[..n].to_vec());
            }
            written
        }

        fn poll_flush(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_flush(cx)
        }

        fn poll_shutdown(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
        }
    }

    fn mac_config(user: &str) -> VncConfig {
        VncConfig {
            server_name: "mac".into(),
            username: user.into(),
            xvp_target: String::new(),
            password: oryxis_desktop::Password::new("s3cret"),
            shared: true,
            apple_profile: true,
            clipboard: true,
            reconnect: Default::default(),
            encodings: None,
            security: None,
            require_tls: false,
            openh264_library: None,
            quality: Default::default(),
            view_only: false,
            audio: false,
            audio_tap: None,
            tally: None,
        }
    }

    #[tokio::test]
    async fn a_mac_in_its_own_profile_gets_type_36_and_the_first_srp_message_in_one_write() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let (client, mut server) = tokio::io::duplex(1 << 16);
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let client = Writes { inner: client, seen: std::sync::Arc::clone(&seen) };
        let mac = tokio::spawn(async move {
            server.write_all(APPLE_889).await.unwrap();
            let mut banner = [0u8; 12];
            server.read_exact(&mut banner).await.unwrap();
            assert_eq!(&banner, APPLE_889);
            server.write_all(&[5, 30, 33, 36, 2, 35]).await.unwrap();
            let mut delivery = [0u8; 1 + 8 + 2 + 2 + 3 + 2 + 1];
            server.read_exact(&mut delivery).await.unwrap();
            delivery
        });
        // The Mac goes away after the first message: the login fails.
        assert!(connect(client, &mac_config("ana"), std::sync::Arc::new(|_| false)).await.is_err());
        let delivery = mac.await.unwrap();
        // The type, then the frame: its two lengths, an empty text, the
        // account, an empty text, an empty octet string.
        assert_eq!(delivery, [36, 0, 0, 0, 14, 0, 0, 0, 10, 0, 0, 0, 3, b'a', b'n', b'a', 0, 0, 0]);
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0], APPLE_889);
        assert_eq!(seen[1], delivery, "the type went alone: {seen:?}");
    }

    #[tokio::test]
    async fn a_mac_offering_no_srp_login_in_its_profile_gets_nothing_past_the_version() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let (client, mut server) = tokio::io::duplex(1 << 16);
        let mac = tokio::spawn(async move {
            server.write_all(APPLE_889).await.unwrap();
            let mut banner = [0u8; 12];
            server.read_exact(&mut banner).await.unwrap();
            server.write_all(&[2, 30, 2]).await.unwrap();
            let mut rest = Vec::new();
            server.read_to_end(&mut rest).await.unwrap();
            (banner, rest)
        });
        match connect(client, &mac_config("ana"), std::sync::Arc::new(|_| false)).await {
            Err(VncError::AppleProfileUnavailable(why)) => {
                assert_eq!(why, "no SRP login among Apple Remote Desktop, VNC Authentication")
            }
            other => panic!("{other:?}"),
        }
        let (banner, rest) = mac.await.unwrap();
        assert_eq!(&banner, APPLE_889);
        assert!(rest.is_empty(), "sent after the offer: {rest:?}");
    }

    #[tokio::test]
    async fn a_host_without_an_account_avoiding_the_profile_or_turning_it_off_answers_a_mac_as_rfb_38() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        for (user, avoid, on) in [
            ("", Avoid::default(), true),
            ("ana", Avoid { apple: true, ..Avoid::default() }, true),
            ("ana", Avoid::default(), false),
        ] {
            let (client, mut server) = tokio::io::duplex(1 << 16);
            let mac = tokio::spawn(async move {
                server.write_all(APPLE_889).await.unwrap();
                let mut banner = [0u8; 12];
                server.read_exact(&mut banner).await.unwrap();
                banner
            });
            let config = VncConfig { apple_profile: on, ..mac_config(user) };
            let _ = connect_with(Box::new(client), &config, std::sync::Arc::new(|_| false), avoid).await;
            assert_eq!(&mac.await.unwrap(), b"RFB 003.008\n", "user {user:?}, the profile {on}");
        }
    }
}
