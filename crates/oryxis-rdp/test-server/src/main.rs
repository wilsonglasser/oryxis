//! A known RDP desktop for the embedded client's tests.
//!
//!   oryxis-rdp-test-server [--security tls|nla] [--user NAME] [--password PASS]
//!
//! Listens on 127.0.0.1 on a port the OS picks and prints ONE line,
//! `listening <port> <certificate sha256>`, before accepting anything.
//! Each connection is served the same 640x480 picture, four solid
//! quadrants (red top-left, green top-right, blue bottom-left, white
//! bottom-right), then a 32x32 square at the centre alternating yellow
//! and magenta every 250 ms. `nla` checks the login through CredSSP;
//! `tls` checks it from the client info after the TLS handshake.

use std::num::{NonZeroU16, NonZeroUsize};
use std::time::Duration;

use anyhow::{Context as _, bail};
use ironrdp_server::tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use ironrdp_server::{
    BitmapUpdate, Credentials, DesktopSize, DisplayUpdate, PixelFormat, RdpServer, RdpServerDisplay,
    RdpServerDisplayUpdates, TlsIdentityCtx,
};

pub const WIDTH: u16 = 640;
pub const HEIGHT: u16 = 480;
const SQUARE: u16 = 32;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Security {
    Tls,
    Nla,
}

struct Args {
    security: Security,
    user: String,
    password: String,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut args = Args { security: Security::Nla, user: "oryxis".into(), password: "oryxis".into() };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let value = it.next().with_context(|| format!("{flag} wants a value"))?;
        match flag.as_str() {
            "--security" => {
                args.security = match value.as_str() {
                    "tls" => Security::Tls,
                    "nla" => Security::Nla,
                    other => bail!("--security is tls or nla, not {other}"),
                }
            }
            "--user" => args.user = value,
            "--password" => args.password = value,
            other => bail!("unknown argument {other}"),
        }
    }
    Ok(args)
}

/// A self-signed certificate for `localhost`, made at every start.
fn identity() -> anyhow::Result<(TlsIdentityCtx, String)> {
    let key = rcgen::KeyPair::generate().context("generating the key")?;
    let params = rcgen::CertificateParams::new(vec!["localhost".to_owned()]).context("certificate parameters")?;
    let cert = params.self_signed(&key).context("self-signing")?;
    let der = cert.der().to_vec();
    let pub_key = {
        use x509_cert::der::Decode as _;
        let parsed = x509_cert::Certificate::from_der(&der).context("reading the certificate back")?;
        parsed
            .tbs_certificate
            .subject_public_key_info
            .subject_public_key
            .as_bytes()
            .context("subject public key is not byte-aligned")?
            .to_owned()
    };
    let fingerprint = sha256_hex(&der);
    let ctx = TlsIdentityCtx {
        certs: vec![CertificateDer::from(der)],
        priv_key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        pub_key,
    };
    Ok((ctx, fingerprint))
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Clone)]
struct Picture;

struct Updates {
    sent_frame: bool,
    tick: u64,
}

/// `(b, g, r, a)` for the pixel at `(x, y)` of the base picture.
fn base_pixel(x: u16, y: u16) -> [u8; 4] {
    match (x < WIDTH / 2, y < HEIGHT / 2) {
        (true, true) => [0, 0, 255, 255],
        (false, true) => [0, 255, 0, 255],
        (true, false) => [255, 0, 0, 255],
        (false, false) => [255, 255, 255, 255],
    }
}

fn bitmap(x: u16, y: u16, width: u16, height: u16, pixel: impl Fn(u16, u16) -> [u8; 4]) -> BitmapUpdate {
    let mut data = Vec::with_capacity(usize::from(width) * usize::from(height) * 4);
    for row in y..y + height {
        for col in x..x + width {
            data.extend_from_slice(&pixel(col, row));
        }
    }
    BitmapUpdate {
        x,
        y,
        width: NonZeroU16::new(width).expect("non-zero width"),
        height: NonZeroU16::new(height).expect("non-zero height"),
        format: PixelFormat::BgrA32,
        data: data.into(),
        stride: NonZeroUsize::new(usize::from(width) * 4).expect("non-zero stride"),
    }
}

#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Updates {
    async fn next_update(&mut self) -> anyhow::Result<Option<DisplayUpdate>> {
        if !self.sent_frame {
            self.sent_frame = true;
            return Ok(Some(DisplayUpdate::Bitmap(bitmap(0, 0, WIDTH, HEIGHT, base_pixel))));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        self.tick += 1;
        // Yellow, then magenta (BGRA).
        let colour = if self.tick % 2 == 1 { [0, 255, 255, 255] } else { [255, 0, 255, 255] };
        let (x, y) = ((WIDTH - SQUARE) / 2, (HEIGHT - SQUARE) / 2);
        Ok(Some(DisplayUpdate::Bitmap(bitmap(x, y, SQUARE, SQUARE, |_, _| colour))))
    }
}

#[async_trait::async_trait]
impl RdpServerDisplay for Picture {
    async fn size(&mut self) -> DesktopSize {
        DesktopSize { width: WIDTH, height: HEIGHT }
    }

    async fn updates(&mut self) -> anyhow::Result<Box<dyn RdpServerDisplayUpdates>> {
        Ok(Box::new(Updates { sent_frame: false, tick: 0 }))
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let _ = ironrdp_server::tokio_rustls::rustls::crypto::aws_lc_rs::default_provider().install_default();
    let args = parse_args()?;
    let (identity, fingerprint) = identity()?;
    let acceptor = identity.make_acceptor()?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.context("binding")?;
    let port = listener.local_addr()?.port();

    let builder = RdpServer::builder().with_addr(([127, 0, 0, 1], port));
    let builder = match args.security {
        Security::Tls => builder.with_tls(acceptor),
        Security::Nla => builder.with_hybrid(acceptor, identity.pub_key.clone()),
    };
    let mut server = builder.with_no_input().with_display_handler(Picture).build();
    server.set_credentials(Some(Credentials { username: args.user, password: args.password, domain: None }));

    // The server lives as long as whoever started it: it ends when its
    // stdin closes (the parent exited or dropped the pipe), so a test that
    // dies, or an app that started it, never leaves it running.
    tokio::spawn(async {
        use tokio::io::AsyncReadExt as _;
        let mut stdin = tokio::io::stdin();
        let mut buf = [0u8; 64];
        while matches!(stdin.read(&mut buf).await, Ok(n) if n > 0) {}
        std::process::exit(0);
    });

    println!("listening {port} {fingerprint}");
    use std::io::Write as _;
    std::io::stdout().flush()?;

    loop {
        let (stream, _) = listener.accept().await.context("accepting")?;
        // One client at a time, like a desktop: a refused login ends that
        // connection and the next one is served.
        if let Err(error) = server.run_connection(stream).await {
            eprintln!("connection ended: {error:#}");
        }
    }
}
