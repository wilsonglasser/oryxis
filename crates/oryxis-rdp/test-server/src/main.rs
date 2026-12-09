//! A known RDP desktop for the embedded client's tests.
//!
//!   oryxis-rdp-test-server [--security tls|nla] [--user NAME] [--password PASS]
//!
//! Listens on 127.0.0.1 on a port the OS picks and prints ONE line,
//! `listening <port> <certificate sha256>`, before accepting anything.
//! Each connection is served the same picture, 640x480 at first, four
//! solid quadrants (red top-left, green top-right, blue bottom-left,
//! white bottom-right), then a 32x32 square at the centre alternating
//! yellow and magenta every 250 ms. A Display Control layout from the
//! client resizes the desktop to its primary monitor (deactivation and
//! reactivation, then the picture again at the new size). A new connection
//! is served at the size its client asks for. `nla` checks the login through CredSSP;
//! `tls` checks it from the client info after the TLS handshake.
//!
//! Sound: the server offers 16-bit stereo PCM at 44.1 kHz; once a client
//! accepts a format, the 40x40 square at (120, 0) turns teal. No wave is
//! sent (a test machine has no output device to play it on).
//!
//! The graphics pipeline: once a client opens it, the picture comes again
//! as a surface as large as the desktop (and again after every resize,
//! which resets the pipeline), a 64x64 surface at (200, 0) shows sky blue
//! (both sent uncompressed) and, when the client offers
//! H.264, a 64x64 surface at (300, 0) shows mid grey (`assets/gray64.h264`,
//! one IDR frame from x264, baseline; grey because every YUV matrix and
//! range decodes it to R = G = B, so the check does not hang on which
//! convention the encoder and the client use).
//!
//! The clipboard echoes: text the client puts on it comes back on the
//! server's clipboard as `echo:<text>`, which the client is then offered.
//!
//! It runs while its stdin is open; a `drop` line on it closes the
//! connection being served with no word to the client (a network gone
//! away), and the next one is served as usual; `drop <ms>` also waits
//! that long before serving it (a network that takes a while to come
//! back, so a client's reconnecting state can be seen).
//!
//! Input is answered on screen, so a client test can see it arrived:
//! - a key press paints the 40x40 square at (0, 0): cyan for the A key
//!   (scan code 0x1E), else grey `(code, code, code)`;
//! - a Unicode key press paints the 40x40 square at (40, 0) orange;
//! - a left / right button press paints a 16x16 square 20 px right and
//!   below the last pointer position, orange / purple;
//! - a vertical wheel turn paints the 40x40 square at (80, 0), dark green
//!   for up (positive), dark red for down;
//! - the P key (scan code 0x19) also sends a pointer, `pointer_rgba`: 16x16,
//!   hot spot (2, 3), its top rows unlike its bottom ones and a corner
//!   translucent, so a client's channel order, row order and alpha show.

use std::num::{NonZeroU16, NonZeroUsize};
use std::time::Duration;

use anyhow::{Context as _, bail};
use ironrdp_server::tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use ironrdp_server::{
    BitmapUpdate, Credentials, DesktopSize, DisplayUpdate, PixelFormat, RdpServer, RdpServerDisplay,
    RdpServerDisplayUpdates, TlsIdentityCtx,
};

/// The size every connection starts at.
pub const WIDTH: u16 = 640;
pub const HEIGHT: u16 = 480;
/// What a resize may ask for (MS-RDPEDISP's monitor bounds).
const MIN_SIDE: u32 = 200;
const MAX_SIDE: u32 = 8192;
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

/// Updates the input handler asks for, drained by the display, and the
/// desktop's current size.
#[derive(Clone)]
struct Pending {
    queue: std::sync::Arc<std::sync::Mutex<Vec<DisplayUpdate>>>,
    wake: std::sync::Arc<tokio::sync::Notify>,
    size: std::sync::Arc<std::sync::Mutex<(u16, u16)>>,
    /// Set for each new connection, taken by the first size request of
    /// it: a new connection gets the size its client asked for, the
    /// reactivations after it keep what Display Control set.
    fresh: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The connection's graphics pipeline, told every size the desktop
    /// takes (its reset carries the output size).
    gfx: std::sync::Arc<std::sync::Mutex<Option<ironrdp_server::GfxServerHandle>>>,
    /// Wakes the pipeline's painter after a resize.
    repaint: std::sync::Arc<tokio::sync::Notify>,
    /// The current activation's first bitmap update (the whole picture)
    /// has been handed out: the pipeline paints only after it, or that
    /// big, slow-to-encode bitmap could land on top of the pipeline's
    /// paint (a Windows server sends no bitmaps once the pipeline is up).
    first_frame_out: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The solid squares painted since the connection began (input
    /// answers, the sound check), x, y, width, height, BGRA: the
    /// pipeline's full-desktop paint draws them again, so a repaint never
    /// takes back what the server already said on screen.
    marks: std::sync::Arc<std::sync::Mutex<Vec<(u16, u16, u16, u16, [u8; 4])>>>,
}

impl Default for Pending {
    fn default() -> Self {
        Self {
            queue: Default::default(),
            wake: Default::default(),
            size: std::sync::Arc::new(std::sync::Mutex::new((WIDTH, HEIGHT))),
            fresh: Default::default(),
            gfx: Default::default(),
            repaint: Default::default(),
            first_frame_out: Default::default(),
            marks: Default::default(),
        }
    }
}

impl Pending {
    /// Paint a solid square (clipped to the desktop) and remember it.
    fn mark(&self, x: u16, y: u16, size: u16, bgra: [u8; 4]) {
        let (width, height) = self.size();
        let (x, y) = (x.min(width - 1), y.min(height - 1));
        let size_x = size.min(width - x).max(1);
        let size_y = size.min(height - y).max(1);
        if let Ok(mut marks) = self.marks.lock() {
            if marks.len() >= 256 {
                marks.remove(0);
            }
            marks.push((x, y, size_x, size_y, bgra));
        }
        self.push(DisplayUpdate::Bitmap(bitmap(x, y, size_x, size_y, |_, _| bgra)));
    }

    fn push(&self, update: DisplayUpdate) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.push(update);
        }
        self.wake.notify_one();
    }

    /// Tell the graphics pipeline the desktop's size: before it is up, as
    /// the size its first reset carries; once up, as a resize.
    fn tell_graphics_pipeline(&self, (width, height): (u16, u16)) {
        let Some(handle) = self.gfx.lock().ok().and_then(|h| h.clone()) else {
            return;
        };
        let resized = match handle.lock() {
            Ok(mut gfx) if gfx.is_ready() => {
                gfx.resize(width, height);
                true
            }
            Ok(mut gfx) => {
                gfx.set_output_dimensions(width, height);
                false
            }
            Err(_) => false,
        };
        if resized {
            self.repaint.notify_one();
        }
    }

    fn size(&self) -> (u16, u16) {
        self.size.lock().map(|s| *s).unwrap_or((WIDTH, HEIGHT))
    }

    fn pop(&self) -> Option<DisplayUpdate> {
        self.queue.lock().ok().and_then(|mut queue| (!queue.is_empty()).then(|| queue.remove(0)))
    }
}

#[derive(Clone)]
struct Picture {
    pending: Pending,
}

struct Updates {
    sent_frame: bool,
    tick: u64,
    pending: Pending,
}

/// Answers input on screen (see the module docs).
struct Input {
    pending: Pending,
    pointer: (u16, u16),
}

const POINTER_SIZE: u16 = 16;

/// The pointer the P key sends, top-down straight-alpha RGBA. The client
/// test (tests/against_server.rs) expects exactly this picture.
fn pointer_rgba(x: u16, y: u16) -> [u8; 4] {
    if y < 4 {
        [200, 30, 10, 255]
    } else if x >= 8 && y >= 8 {
        [100, 100, 100, 128]
    } else {
        [10, 120, 220, 255]
    }
}

fn pointer() -> DisplayUpdate {
    // `RGBAPointer.data` goes on the wire as written: a 32 bpp XOR mask,
    // which is BGRA and bottom-up.
    let mut data = Vec::with_capacity(usize::from(POINTER_SIZE) * usize::from(POINTER_SIZE) * 4);
    for y in (0..POINTER_SIZE).rev() {
        for x in 0..POINTER_SIZE {
            let [r, g, b, a] = pointer_rgba(x, y);
            data.extend_from_slice(&[b, g, r, a]);
        }
    }
    DisplayUpdate::RGBAPointer(ironrdp_server::RGBAPointer {
        cache_index: 0,
        width: POINTER_SIZE,
        height: POINTER_SIZE,
        hot_x: 2,
        hot_y: 3,
        data,
    })
}

impl ironrdp_server::RdpServerInputHandler for Input {
    fn keyboard(&mut self, event: ironrdp_server::KeyboardEvent) {
        match event {
            ironrdp_server::KeyboardEvent::Pressed { code, extended: _ } => {
                let bgra = if code == 0x1E { [255, 255, 0, 255] } else { [code, code, code, 255] };
                self.pending.mark(0, 0, 40, bgra);
                if code == 0x19 {
                    self.pending.push(pointer());
                }
            }
            ironrdp_server::KeyboardEvent::UnicodePressed(_) => self.pending.mark(40, 0, 40, [0, 128, 255, 255]),
            ironrdp_server::KeyboardEvent::Released { .. }
            | ironrdp_server::KeyboardEvent::UnicodeReleased(_)
            | ironrdp_server::KeyboardEvent::Synchronize(_) => {}
        }
    }

    fn mouse(&mut self, event: ironrdp_server::MouseEvent) {
        let (x, y) = self.pointer;
        match event {
            ironrdp_server::MouseEvent::Move { x, y } => self.pointer = (x, y),
            ironrdp_server::MouseEvent::LeftPressed => self.pending.mark(x + 20, y + 20, 16, [0, 128, 255, 255]),
            ironrdp_server::MouseEvent::RightPressed => self.pending.mark(x + 20, y + 20, 16, [255, 0, 128, 255]),
            ironrdp_server::MouseEvent::VerticalScroll { value } => {
                let bgra = if value > 0 { [0, 128, 0, 255] } else { [0, 0, 128, 255] };
                self.pending.mark(80, 0, 40, bgra);
            }
            _ => {}
        }
    }
}

/// `(b, g, r, a)` for the pixel at `(x, y)` of the base picture of a
/// `width` x `height` desktop.
fn base_pixel(width: u16, height: u16, x: u16, y: u16) -> [u8; 4] {
    match (x < width / 2, y < height / 2) {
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
        let (width, height) = self.pending.size();
        if !self.sent_frame {
            self.sent_frame = true;
            let frame = DisplayUpdate::Bitmap(bitmap(0, 0, width, height, |x, y| base_pixel(width, height, x, y)));
            self.pending.first_frame_out.store(true, std::sync::atomic::Ordering::Release);
            return Ok(Some(frame));
        }
        if let Some(update) = self.pending.pop() {
            return Ok(Some(update));
        }
        tokio::select! {
            _ = self.pending.wake.notified() => {
                if let Some(update) = self.pending.pop() {
                    return Ok(Some(update));
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
        }
        self.tick += 1;
        // Yellow, then magenta (BGRA).
        let colour = if self.tick % 2 == 1 { [0, 255, 255, 255] } else { [255, 0, 255, 255] };
        let (width, height) = self.pending.size();
        let (x, y) = ((width - SQUARE) / 2, (height - SQUARE) / 2);
        Ok(Some(DisplayUpdate::Bitmap(bitmap(x, y, SQUARE, SQUARE, |_, _| colour))))
    }
}

#[async_trait::async_trait]
impl RdpServerDisplay for Picture {
    async fn size(&mut self) -> DesktopSize {
        let (width, height) = self.pending.size();
        DesktopSize { width, height }
    }

    /// A new connection is served at the size its client asked for (a
    /// client reconnecting at a new size gets it, as from Windows); every
    /// later call keeps the current one.
    async fn request_initial_size(&mut self, client_size: DesktopSize) -> DesktopSize {
        if self.pending.fresh.swap(false, std::sync::atomic::Ordering::AcqRel) {
            let clamp = |v: u16| u32::from(v).clamp(MIN_SIDE, MAX_SIDE) as u16;
            let size = (clamp(client_size.width) & !3, clamp(client_size.height));
            if let Ok(mut current) = self.pending.size.lock() {
                *current = size;
            }
            self.pending.tell_graphics_pipeline(size);
        }
        self.size().await
    }

    /// Asked again after every reactivation (as is `size`, and the
    /// initial size): the picture at the current size comes first.
    async fn updates(&mut self) -> anyhow::Result<Box<dyn RdpServerDisplayUpdates>> {
        self.pending.first_frame_out.store(false, std::sync::atomic::Ordering::Release);
        Ok(Box::new(Updates { sent_frame: false, tick: 0, pending: self.pending.clone() }))
    }

    fn request_layout(&mut self, layout: ironrdp_displaycontrol::pdu::DisplayControlMonitorLayout) {
        let Some(primary) = layout.monitors().iter().find(|m| m.is_primary()).or_else(|| layout.monitors().first())
        else {
            return;
        };
        let (w, h) = primary.dimensions();
        let clamp = |v: u32| v.clamp(MIN_SIDE, MAX_SIDE) as u16;
        // Its bitmap encoder takes widths in 4-pixel steps; a client asking
        // for an even width that is not one gets the step below.
        let size = (clamp(w) & !3, clamp(h));
        if let Ok(mut current) = self.pending.size.lock() {
            if *current == size {
                return;
            }
            *current = size;
        }
        self.pending.tell_graphics_pipeline(size);
        let (width, height) = size;
        self.pending.push(DisplayUpdate::Resize(DesktopSize { width, height }));
        self.pending.push(DisplayUpdate::Bitmap(bitmap(0, 0, width, height, |x, y| base_pixel(width, height, x, y))));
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
    let pending = Pending::default();
    let gfx = GfxShared {
        handle: pending.gfx.clone(),
        size: pending.size.clone(),
        pending: pending.clone(),
        sender: Default::default(),
        ready: Default::default(),
        repaint: pending.repaint.clone(),
    };
    tokio::spawn(paint_graphics_pipeline(gfx.clone()));
    let mut server = builder
        .with_input_handler(Input { pending: pending.clone(), pointer: (0, 0) })
        .with_display_handler(Picture { pending: pending.clone() })
        .with_cliprdr_factory(Some(Box::new(EchoClipboardFactory::default())))
        .with_sound_factory(Some(Box::new(SoundCheckFactory { pending: pending.clone() })))
        .with_gfx_factory(Some(Box::new(GfxCheckFactory { shared: gfx.clone() })))
        .with_honor_client_desktop_size(true)
        .build();
    server.set_credentials(Some(Credentials { username: args.user, password: args.password, domain: None }));

    // The server lives as long as whoever started it: it ends when its
    // stdin closes (the parent exited or dropped the pipe), so a test that
    // dies, or an app that started it, never leaves it running.
    let dropped = std::sync::Arc::new(tokio::sync::Notify::new());
    let pause_ms = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    tokio::spawn({
        let dropped = std::sync::Arc::clone(&dropped);
        let pause_ms = std::sync::Arc::clone(&pause_ms);
        async move {
            use tokio::io::AsyncBufReadExt as _;
            let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut words = line.split_whitespace();
                if words.next() == Some("drop") {
                    let ms = words.next().and_then(|ms| ms.parse().ok()).unwrap_or(0);
                    pause_ms.store(ms, std::sync::atomic::Ordering::Release);
                    // Only the connection served now: none waits = none dropped.
                    dropped.notify_waiters();
                }
            }
            std::process::exit(0);
        }
    });

    println!("listening {port} {fingerprint}");
    use std::io::Write as _;
    std::io::stdout().flush()?;

    loop {
        let (stream, _) = listener.accept().await.context("accepting")?;
        // The server asks the display for its size again on each
        // reactivation, so this is the one place that knows a connection is
        // new: it starts at the first size until its client says otherwise,
        // with nothing left over from the one before.
        if let Ok(mut size) = pending.size.lock() {
            *size = (WIDTH, HEIGHT);
        }
        if let Ok(mut queue) = pending.queue.lock() {
            queue.clear();
        }
        if let Ok(mut marks) = pending.marks.lock() {
            marks.clear();
        }
        pending.fresh.store(true, std::sync::atomic::Ordering::Release);
        // One client at a time, like a desktop: a refused login ends that
        // connection and the next one is served.
        tokio::select! {
            ended = server.run_connection(stream) => {
                if let Err(error) = ended {
                    eprintln!("connection ended: {error:#}");
                }
            }
            _ = dropped.notified() => {
                eprintln!("connection dropped");
                let ms = pause_ms.swap(0, std::sync::atomic::Ordering::AcqRel);
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
        }
    }
}

/// The clipboard that echoes (see the module docs): a client's text is
/// fetched as soon as it is offered, and offered back prefixed.
#[derive(Debug)]
struct EchoClipboard {
    sender: Option<tokio::sync::mpsc::UnboundedSender<ironrdp_server::ServerEvent>>,
    echo: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

ironrdp_core::impl_as_any!(EchoClipboard);

impl EchoClipboard {
    fn send(&self, message: ironrdp_cliprdr::backend::ClipboardMessage) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(ironrdp_server::ServerEvent::Clipboard(message));
        }
    }
}

impl ironrdp_cliprdr::backend::CliprdrBackend for EchoClipboard {
    fn temporary_directory(&self) -> &str {
        ""
    }

    fn client_capabilities(&self) -> ironrdp_cliprdr::pdu::ClipboardGeneralCapabilityFlags {
        ironrdp_cliprdr::pdu::ClipboardGeneralCapabilityFlags::empty()
    }

    fn on_ready(&mut self) {}

    fn on_request_format_list(&mut self) {}

    fn on_process_negotiated_capabilities(&mut self, _: ironrdp_cliprdr::pdu::ClipboardGeneralCapabilityFlags) {}

    fn on_remote_copy(&mut self, formats: &[ironrdp_cliprdr::pdu::ClipboardFormat]) {
        use ironrdp_cliprdr::pdu::ClipboardFormatId;
        if formats.iter().any(|f| f.id == ClipboardFormatId::CF_UNICODETEXT) {
            self.send(ironrdp_cliprdr::backend::ClipboardMessage::SendInitiatePaste(ClipboardFormatId::CF_UNICODETEXT));
        }
    }

    fn on_format_data_request(&mut self, _: ironrdp_cliprdr::pdu::FormatDataRequest) {
        use ironrdp_cliprdr::pdu::FormatDataResponse;
        let echo = self.echo.lock().ok().and_then(|e| e.clone());
        let response = match echo {
            Some(text) => FormatDataResponse::new_unicode_string(&text),
            None => FormatDataResponse::new_error(),
        };
        self.send(ironrdp_cliprdr::backend::ClipboardMessage::SendFormatData(response));
    }

    fn on_format_data_response(&mut self, response: ironrdp_cliprdr::pdu::FormatDataResponse<'_>) {
        use ironrdp_cliprdr::pdu::{ClipboardFormat, ClipboardFormatId};
        let Ok(text) = response.to_unicode_string() else {
            return;
        };
        if let Ok(mut echo) = self.echo.lock() {
            *echo = Some(format!("echo:{text}"));
        }
        self.send(ironrdp_cliprdr::backend::ClipboardMessage::SendInitiateCopy(vec![ClipboardFormat::new(
            ClipboardFormatId::CF_UNICODETEXT,
        )]));
    }

    fn on_file_contents_request(&mut self, _: ironrdp_cliprdr::pdu::FileContentsRequest) {}

    fn on_file_contents_response(&mut self, _: ironrdp_cliprdr::pdu::FileContentsResponse<'_>) {}

    fn on_lock(&mut self, _: ironrdp_cliprdr::pdu::LockDataId) {}

    fn on_unlock(&mut self, _: ironrdp_cliprdr::pdu::LockDataId) {}
}

/// Builds the echoing clipboard for each connection.
#[derive(Default)]
struct EchoClipboardFactory {
    sender: Option<tokio::sync::mpsc::UnboundedSender<ironrdp_server::ServerEvent>>,
}

impl ironrdp_cliprdr::backend::CliprdrBackendFactory for EchoClipboardFactory {
    fn build_cliprdr_backend(&self) -> Box<dyn ironrdp_cliprdr::backend::CliprdrBackend> {
        Box::new(EchoClipboard { sender: self.sender.clone(), echo: Default::default() })
    }
}

impl ironrdp_server::ServerEventSender for EchoClipboardFactory {
    fn set_sender(&mut self, sender: tokio::sync::mpsc::UnboundedSender<ironrdp_server::ServerEvent>) {
        self.sender = Some(sender);
    }
}

impl ironrdp_server::CliprdrServerFactory for EchoClipboardFactory {}

/// The sound channel's server side: offers PCM and says on screen that a
/// client took a format (see the module docs).
struct SoundCheck {
    pending: Pending,
    formats: Vec<ironrdp_rdpsnd::pdu::AudioFormat>,
}

impl std::fmt::Debug for SoundCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SoundCheck").finish_non_exhaustive()
    }
}

impl ironrdp_rdpsnd::server::RdpsndServerHandler for SoundCheck {
    fn get_formats(&self) -> &[ironrdp_rdpsnd::pdu::AudioFormat] {
        &self.formats
    }

    fn choose_format<'a>(
        &mut self,
        common: &'a [ironrdp_rdpsnd::server::NegotiatedFormat],
    ) -> Option<&'a ironrdp_rdpsnd::server::NegotiatedFormat> {
        // Teal (BGRA).
        self.pending.mark(120, 0, 40, [128, 128, 0, 255]);
        common.first()
    }

    fn start(
        &mut self,
        _format: &ironrdp_rdpsnd::server::NegotiatedFormat,
    ) -> Result<(), Box<dyn ironrdp_rdpsnd::server::RdpsndError>> {
        Ok(())
    }

    fn stop(&mut self) {}
}

struct SoundCheckFactory {
    pending: Pending,
}

impl ironrdp_server::ServerEventSender for SoundCheckFactory {
    fn set_sender(&mut self, _sender: tokio::sync::mpsc::UnboundedSender<ironrdp_server::ServerEvent>) {}
}

impl ironrdp_server::SoundServerFactory for SoundCheckFactory {
    fn build_backend(&self) -> Box<dyn ironrdp_rdpsnd::server::RdpsndServerHandler> {
        use ironrdp_rdpsnd::pdu::{AudioFormat, WaveFormat};
        Box::new(SoundCheck {
            pending: self.pending.clone(),
            formats: vec![AudioFormat {
                format: WaveFormat::PCM,
                n_channels: 2,
                n_samples_per_sec: 44_100,
                n_avg_bytes_per_sec: 176_400,
                n_block_align: 4,
                bits_per_sample: 16,
                data: None,
            }],
        })
    }
}

/// One H.264 IDR frame, 64x64, mid grey (see the module docs).
const GRAY_H264: &[u8] = include_bytes!("../assets/gray64.h264");

/// What the graphics pipeline check shares between the server's handler
/// and the task that paints once the channel is up.
#[derive(Clone)]
struct GfxShared {
    /// The same slot as `Pending::gfx`.
    handle: std::sync::Arc<std::sync::Mutex<Option<ironrdp_server::GfxServerHandle>>>,
    size: std::sync::Arc<std::sync::Mutex<(u16, u16)>>,
    /// The desktop's size (the full surface is that large).
    pending: Pending,
    /// The desktop changed size: the pipeline was reset, paint it again.
    repaint: std::sync::Arc<tokio::sync::Notify>,
    sender: std::sync::Arc<std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedSender<ironrdp_server::ServerEvent>>>>,
    ready: std::sync::Arc<tokio::sync::Notify>,
}

/// Says when the channel is up; painting happens on the task (this runs
/// under the pipeline's own lock).
struct GfxReady {
    ready: std::sync::Arc<tokio::sync::Notify>,
}

impl ironrdp_egfx::server::GraphicsPipelineHandler for GfxReady {
    fn capabilities_advertise(&mut self, _pdu: &ironrdp_egfx::pdu::CapabilitiesAdvertisePdu) {}

    fn on_ready(&mut self, _negotiated: &ironrdp_egfx::pdu::CapabilitySet) {
        self.ready.notify_one();
    }
}

struct GfxCheckFactory {
    shared: GfxShared,
}

impl ironrdp_server::ServerEventSender for GfxCheckFactory {
    fn set_sender(&mut self, sender: tokio::sync::mpsc::UnboundedSender<ironrdp_server::ServerEvent>) {
        if let Ok(mut slot) = self.shared.sender.lock() {
            *slot = Some(sender);
        }
    }
}

impl ironrdp_server::GfxServerFactory for GfxCheckFactory {
    fn build_gfx_handler(&self) -> Box<dyn ironrdp_egfx::server::GraphicsPipelineHandler> {
        Box::new(GfxReady { ready: self.shared.ready.clone() })
    }

    fn build_server_with_handle(&self) -> Option<(ironrdp_server::GfxDvcBridge, ironrdp_server::GfxServerHandle)> {
        let mut server = ironrdp_egfx::server::GraphicsPipelineServer::new(self.build_gfx_handler());
        // Three frames a paint (the desktop, two test surfaces), before the
        // client's acknowledgements come back.
        server.set_max_frames_in_flight(16);
        if let Ok(size) = self.shared.size.lock() {
            server.set_output_dimensions(size.0, size.1);
        }
        let handle: ironrdp_server::GfxServerHandle = std::sync::Arc::new(std::sync::Mutex::new(server));
        if let Ok(mut slot) = self.shared.handle.lock() {
            *slot = Some(handle.clone());
        }
        Some((ironrdp_server::GfxDvcBridge::new(handle.clone()), handle))
    }
}

/// Paint the pipeline each time a client opens it and each time the
/// desktop changes size. The paint reaches the wire as a server event, and
/// `ironrdp-server` 0.13 keeps ONE event queue for the server, not one per
/// connection: a paint a connection has not sent yet when its client drops
/// it is sent on the NEXT connection, with the old connection's channel
/// ids, and garbles that one's pipeline. A test that drops a connection
/// waits for the paint first (`until_up` in the crate's tests).
///
/// desktop changes size (a resize resets it, its surfaces with it): a
/// surface as large as the desktop carries the picture, as a Windows
/// server sends its desktop once the pipeline is up, and the two test
/// surfaces go on top. The small squares the server answers input with
/// stay bitmap updates; they land on the same output.
async fn paint_graphics_pipeline(shared: GfxShared) {
    loop {
        tokio::select! {
            _ = shared.ready.notified() => {}
            _ = shared.repaint.notified() => {}
        }
        // After the activation's whole-picture bitmap, and the moment it
        // takes to be encoded and written (see `Pending::first_frame_out`).
        for _ in 0..500 {
            if shared.pending.first_frame_out.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        let Some(handle) = shared.handle.lock().ok().and_then(|h| h.clone()) else {
            continue;
        };
        let messages = {
            let Ok(mut gfx) = handle.lock() else {
                continue;
            };
            if !gfx.is_ready() {
                continue;
            }
            let previous: Vec<u16> = gfx.surface_ids().collect();
            for id in previous {
                gfx.delete_surface(id);
            }
            let (width, height) = shared.pending.size();
            if let Some(desktop) = gfx.create_surface(width, height) {
                gfx.map_surface_to_output(desktop, 0, 0);
                // XRGB, little-endian: B, G, R, X (the bitmap updates' order).
                let mut pixels: Vec<u8> = (0..height)
                    .flat_map(|y| (0..width).flat_map(move |x| base_pixel(width, height, x, y)))
                    .collect();
                // What the server already said on screen stays said.
                for (mx, my, mw, mh, bgra) in shared.pending.marks.lock().map(|m| m.clone()).unwrap_or_default() {
                    for row in my..(my + mh).min(height) {
                        for col in mx..(mx + mw).min(width) {
                            let at = (usize::from(row) * usize::from(width) + usize::from(col)) * 4;
                            pixels[at..at + 4].copy_from_slice(&bgra);
                        }
                    }
                }
                gfx.send_uncompressed_frame(desktop, &pixels, width, height, 0);
            }
            if let Some(sky) = gfx.create_surface(64, 64) {
                gfx.map_surface_to_output(sky, 200, 0);
                let pixels: Vec<u8> = std::iter::repeat_n([255u8, 160, 0, 255], 64 * 64).flatten().collect();
                gfx.send_uncompressed_frame(sky, &pixels, 64, 64, 0);
            }
            if gfx.supports_avc420()
                && let Some(gray) = gfx.create_surface(64, 64)
            {
                gfx.map_surface_to_output(gray, 300, 0);
                let region = ironrdp_egfx::pdu::Avc420Region {
                    left: 0,
                    top: 0,
                    right: 63,
                    bottom: 63,
                    quantization_parameter: 10,
                    quality: 100,
                };
                gfx.send_avc420_frame(gray, GRAY_H264, &[region], 0);
            }
            let Some(channel_id) = gfx.channel_id() else {
                continue;
            };
            let output = gfx.drain_output();
            match ironrdp_dvc::encode_dvc_messages(channel_id, output, ironrdp_svc::ChannelFlags::empty()) {
                Ok(messages) => messages,
                Err(error) => {
                    eprintln!("encoding the graphics pipeline's output: {error}");
                    continue;
                }
            }
        };
        if let Some(sender) = shared.sender.lock().ok().and_then(|s| s.clone()) {
            let _ = sender.send(ironrdp_server::ServerEvent::Egfx(ironrdp_server::EgfxServerMessage::SendMessages {
                messages,
            }));
            eprintln!("graphics pipeline painted at {:?}", shared.pending.size());
        }
    }
}
