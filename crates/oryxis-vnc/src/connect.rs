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

/// The security types this client implements, by their RFB number.
const SECURITY_NONE: u8 = 1;
const SECURITY_VNC_AUTH: u8 = 2;

/// Where the handshake stands, which is what decides whether a lost
/// connection may be dialled again: before the login left nothing the
/// server judges has been sent; after it, a retry could repeat a refused
/// password, and servers blacklist an address after a few.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    BeforeLogin,
    AfterLogin,
}

fn io_error(stage: Stage, error: std::io::Error) -> VncError {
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
    let _ = &check;
    let mut stream: Box<dyn VncStream> = Box::new(stream);
    let before = |e| io_error(Stage::BeforeLogin, e);
    let after = |e| io_error(Stage::AfterLogin, e);

    let mut banner = [0u8; 12];
    stream.read_exact(&mut banner).await.map_err(before)?;
    let version = Version::parse(&banner)?;
    stream.write_all(version.banner()).await.map_err(before)?;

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
    let chosen = choose_security(&offered, have_password)?;
    if version != Version::V3_3 {
        stream.write_u8(chosen).await.map_err(before)?;
    }

    match chosen {
        SECURITY_NONE => {
            // Only 3.8 answers a None with a result.
            if version == Version::V3_8 {
                security_result(&mut stream, version).await?;
            }
        }
        SECURITY_VNC_AUTH => {
            let mut challenge = [0u8; 16];
            stream.read_exact(&mut challenge).await.map_err(before)?;
            let response = vnc_auth_response(config.password.expose_secret(), &challenge);
            stream.write_all(&response).await.map_err(before)?;
            security_result(&mut stream, version).await?;
        }
        other => unreachable!("security type {other} was chosen but has no arm"),
    }

    // ClientInit, then the server's ServerInit (RFC 6143 7.3).
    stream.write_u8(u8::from(config.shared)).await.map_err(after)?;
    let width = stream.read_u16().await.map_err(after)?;
    let height = stream.read_u16().await.map_err(after)?;
    // The server's own pixel format: replaced by ours right after.
    wire::skip(&mut stream, 16).await.map_err(after)?;
    let name = wire::text(&mut stream).await.map_err(after)?;
    if !crate::decode::desktop_size_ok(width, height) {
        return Err(VncError::Protocol(format!("a {width}x{height} desktop")));
    }
    Ok(Connected { stream, width, height, name })
}

/// The security type to ask for among the server's: the ones this client
/// can do, the safest first (VNC Authentication over None when a password
/// is known; None first when it is not, so a server offering both does not
/// ask for one). Nothing usable is said by name; a password that would be
/// needed and is not known ends here, before anything is sent.
fn choose_security(offered: &[u8], have_password: bool) -> Result<u8, VncError> {
    let preference: &[u8] =
        if have_password { &[SECURITY_VNC_AUTH, SECURITY_NONE] } else { &[SECURITY_NONE, SECURITY_VNC_AUTH] };
    match preference.iter().copied().find(|t| offered.contains(t)) {
        Some(SECURITY_VNC_AUTH) if !have_password => Err(VncError::PasswordNeeded),
        Some(chosen) => Ok(chosen),
        None => Err(VncError::Unsupported(format!(
            "the server offers only security types this client does not support ({})",
            offered.iter().map(|t| security_name(*t)).collect::<Vec<_>>().join(", ")
        ))),
    }
}

/// A security type's name, for a message.
fn security_name(kind: u8) -> String {
    match kind {
        1 => "None".into(),
        2 => "VNC Authentication".into(),
        5 => "RA2".into(),
        6 => "RA2ne".into(),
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
        assert_eq!(choose_security(&[1, 2], true).unwrap(), SECURITY_VNC_AUTH);
        assert_eq!(choose_security(&[1, 2], false).unwrap(), SECURITY_NONE);
        assert!(matches!(choose_security(&[2], false), Err(VncError::PasswordNeeded)));
        match choose_security(&[19, 30], true) {
            Err(VncError::Unsupported(text)) => assert!(text.contains("VeNCrypt") && text.contains("Apple"), "{text}"),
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
}
