//! Brand icon resolution: map OS distros and cloud providers to embedded
//! mono SVG glyphs.
//!
//! Each brand icon is a normalized mono SVG (currentColor fills) bundled
//! at compile time via `include_bytes!`. At render time the chip's
//! background takes the brand colour and the SVG path is painted on top
//! in white via `Svg::style()`. Unknown OS ids fall through to the
//! generic Tux glyph.
//!
//! The id taxonomy:
//!   - **Canonical**: matches the SVG filename (e.g. `ubuntu`, `archlinux`,
//!     `aws`, `kubernetes`). Stored in `BRAND_ICONS` and `brand_color`.
//!   - **Aliases**: every flavour we receive from the wild
//!     (`/etc/os-release`'s `ID=`, SSH usernames, custom-icon picker
//!     legacy ids with `si:` prefix). All routed through
//!     `canonical_brand_id`.

use iced::Widget as _;
use std::borrow::Cow;

use iced::widget::svg::Handle;
use iced::widget::Text;
use iced::Color;

// ---------------------------------------------------------------------------
// Brand icon registry
// ---------------------------------------------------------------------------

/// Embedded brand-icon SVG bytes. The id is the canonical brand slug,
/// matching the filename in `resources/icons/brand/`. Lookup is linear:
/// 43 entries, called only on render.
macro_rules! brand_svg {
    ($name:literal) => {
        (
            $name,
            include_bytes!(concat!(
                "../../../resources/icons/brand/",
                $name,
                ".svg"
            )) as &[u8],
        )
    };
}

const BRAND_ICONS: &[(&str, &[u8])] = &[
    brand_svg!("ubuntu"),
    brand_svg!("debian"),
    brand_svg!("archlinux"),
    brand_svg!("fedora"),
    brand_svg!("centos"),
    brand_svg!("redhat"),
    brand_svg!("alpinelinux"),
    brand_svg!("rockylinux"),
    brand_svg!("almalinux"),
    brand_svg!("opensuse"),
    brand_svg!("suse"),
    brand_svg!("freebsd"),
    brand_svg!("openbsd"),
    brand_svg!("netbsd"),
    brand_svg!("macos"),
    brand_svg!("gentoo"),
    brand_svg!("manjaro"),
    brand_svg!("kalilinux"),
    brand_svg!("raspberrypi"),
    brand_svg!("nixos"),
    brand_svg!("deepin"),
    brand_svg!("linuxmint"),
    brand_svg!("zorin"),
    brand_svg!("popos"),
    brand_svg!("elementary"),
    brand_svg!("linux"),
    brand_svg!("docker"),
    brand_svg!("openwrt"),
    brand_svg!("truenas"),
    brand_svg!("openmediavault"),
    brand_svg!("googlechrome"),
    brand_svg!("mxlinux"),
    brand_svg!("endeavouros"),
    brand_svg!("proxmox"),
    brand_svg!("vmware"),
    brand_svg!("unraid"),
    brand_svg!("pfsense"),
    brand_svg!("opnsense"),
    brand_svg!("talos"),
    brand_svg!("aws"),
    brand_svg!("amazonlinux"),
    brand_svg!("ecs"),
    brand_svg!("windows"),
    brand_svg!("oracle"),
    brand_svg!("kubernetes"),
    // Sync services (Settings > Sync's transport cards), never a host's
    // OS: kept out of `canonical_brand_id` on purpose.
    brand_svg!("dropbox"),
    brand_svg!("github"),
    brand_svg!("git"),
    // AI clients and providers (Settings > MCP's client list, Settings >
    // AI's provider picker), never a host's OS either. Simple Icons
    // (CC0) has no mark for OpenAI, Groq, Together, Fireworks or
    // Cerebras: those take a monogram (`ai_brand_icon` returns None).
    brand_svg!("claude"),
    brand_svg!("anthropic"),
    brand_svg!("cursor"),
    brand_svg!("googlegemini"),
    brand_svg!("githubcopilot"),
    brand_svg!("windsurf"),
    brand_svg!("mistralai"),
    brand_svg!("perplexity"),
    brand_svg!("openrouter"),
    brand_svg!("deepseek"),
    brand_svg!("x"),
];

fn brand_handle(id: &str) -> Option<Handle> {
    BRAND_ICONS
        .iter()
        .find(|(k, _)| *k == id)
        .map(|(_, bytes)| Handle::from_memory(Cow::Borrowed(*bytes)))
}

/// Brand colour for a canonical brand id. Used as the chip background.
/// Returns `None` for ids we know about but didn't pick a colour for
/// (caller should use the supplied fallback colour in that case).
fn brand_color(id: &str) -> Option<Color> {
    Some(match id {
        "ubuntu" => Color::from_rgb8(0xE9, 0x54, 0x20),
        "debian" => Color::from_rgb8(0xA8, 0x1D, 0x33),
        "archlinux" => Color::from_rgb8(0x17, 0x93, 0xD1),
        "fedora" => Color::from_rgb8(0x51, 0xA2, 0xDA),
        "centos" => Color::from_rgb8(0x26, 0x25, 0x77),
        "redhat" => Color::from_rgb8(0xEE, 0x00, 0x00),
        "alpinelinux" => Color::from_rgb8(0x0D, 0x59, 0x7F),
        "rockylinux" => Color::from_rgb8(0x10, 0xB9, 0x81),
        "almalinux" => Color::from_rgb8(0x00, 0x00, 0x00),
        "opensuse" | "suse" => Color::from_rgb8(0x73, 0xBA, 0x25),
        "freebsd" => Color::from_rgb8(0xAB, 0x2B, 0x28),
        "openbsd" | "netbsd" => Color::from_rgb8(0xFA, 0xDA, 0x64),
        "macos" => Color::from_rgb8(0x30, 0x30, 0x30),
        "gentoo" => Color::from_rgb8(0x54, 0x48, 0x7A),
        "manjaro" => Color::from_rgb8(0x35, 0xBF, 0xA4),
        // Kali's brand grey-blue (#557C94) blends into dark sidebars,
        // so we bump it to the documentation blue Termius uses.
        "kalilinux" => Color::from_rgb8(0x19, 0x76, 0xD2),
        "raspberrypi" => Color::from_rgb8(0xA2, 0x28, 0x46),
        "nixos" => Color::from_rgb8(0x52, 0x77, 0xC3),
        "deepin" => Color::from_rgb8(0x00, 0x7C, 0xFF),
        "linuxmint" => Color::from_rgb8(0x86, 0xBE, 0x43),
        "zorin" => Color::from_rgb8(0x15, 0xA6, 0xF0),
        "popos" => Color::from_rgb8(0x48, 0xB9, 0xC7),
        "elementary" => Color::from_rgb8(0x64, 0xBA, 0xFF),
        "linux" => Color::from_rgb8(0xFC, 0xC6, 0x24),
        "docker" => Color::from_rgb8(0x24, 0x96, 0xED),
        "openwrt" => Color::from_rgb8(0x00, 0xB5, 0xE2),
        "truenas" => Color::from_rgb8(0x0E, 0x4E, 0xA8),
        "openmediavault" => Color::from_rgb8(0x5A, 0xAF, 0xC6),
        "googlechrome" => Color::from_rgb8(0x44, 0x85, 0xF4),
        "mxlinux" => Color::from_rgb8(0x00, 0x69, 0x97),
        "endeavouros" => Color::from_rgb8(0x7F, 0x3F, 0xBF),
        "proxmox" => Color::from_rgb8(0xE5, 0x70, 0x00),
        "vmware" => Color::from_rgb8(0x60, 0x70, 0x78),
        "unraid" => Color::from_rgb8(0xF1, 0x52, 0x2D),
        "pfsense" => Color::from_rgb8(0x21, 0x2C, 0x53),
        "opnsense" => Color::from_rgb8(0xD9, 0x42, 0x22),
        "talos" => Color::from_rgb8(0x36, 0x46, 0x6A),
        // Cloud / corporate
        "aws" => Color::from_rgb8(0xFF, 0x99, 0x00),
        // Amazon Linux mascot bird, same orange family as AWS but kept
        // separate so the brand reads as the OS, not the cloud provider.
        "amazonlinux" => Color::from_rgb8(0xF3, 0x99, 0x1D),
        // ECS shares AWS orange so the chip reads "AWS family" but
        // the glyph (the hexagonal-box logo) tells you which service.
        "ecs" => Color::from_rgb8(0xFF, 0x99, 0x00),
        "windows" => Color::from_rgb8(0x00, 0x78, 0xD4),
        "oracle" => Color::from_rgb8(0xC7, 0x4A, 0x3D),
        "kubernetes" => Color::from_rgb8(0x32, 0x6C, 0xE5),
        // Sync services: the colour their mark is drawn in (Dropbox asks
        // that its glyph is never recoloured).
        "dropbox" => Color::from_rgb8(0x00, 0x61, 0xFE),
        "git" => Color::from_rgb8(0xF0, 0x50, 0x32),
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Alias resolution
// ---------------------------------------------------------------------------

/// Map any raw OS / brand id to a canonical brand slug present in
/// `BRAND_ICONS`. Strips the legacy `si:` prefix that early storage
/// formats carried over from the Simple-Icons era. Returns `None` when
/// no brand entry matches; callers should fall back to the Tux glyph.
/// Brand key for a cloud provider id ("aws" / "k8s" / "kubernetes"),
/// falling back to the generic "cloud" glyph. The one mapping behind
/// every provider badge (cards, both trees, the filter chip), so a new
/// provider lands its glyph in one place.
pub(crate) fn provider_brand_key(provider: &str) -> &'static str {
    match provider {
        "aws" => "aws",
        "k8s" | "kubernetes" => "kubernetes",
        _ => "cloud",
    }
}

pub(crate) fn canonical_brand_id(id: &str) -> Option<&'static str> {
    let id = id.strip_prefix("si:").unwrap_or(id);
    Some(match id {
        // OS distros (canonical = filename)
        "ubuntu" => "ubuntu",
        "debian" => "debian",
        "archlinux" | "arch" => "archlinux",
        "fedora" => "fedora",
        "centos" => "centos",
        "redhat" | "rhel" => "redhat",
        "alpinelinux" | "alpine" => "alpinelinux",
        "rockylinux" | "rocky" => "rockylinux",
        "almalinux" | "alma" => "almalinux",
        "opensuse" | "opensuse-leap" | "opensuse-tumbleweed" => "opensuse",
        "suse" | "sles" | "suselinuxenterprise" => "suse",
        "freebsd" => "freebsd",
        "openbsd" => "openbsd",
        "netbsd" => "netbsd",
        "macos" | "darwin" => "macos",
        "gentoo" => "gentoo",
        "manjaro" => "manjaro",
        "kalilinux" | "kali" => "kalilinux",
        "raspberrypi" | "raspbian" | "raspberry_pi_os" => "raspberrypi",
        "nixos" => "nixos",
        "deepin" => "deepin",
        "linuxmint" | "mint" => "linuxmint",
        "zorin" | "zorinos" => "zorin",
        "popos" | "pop" | "pop_os" => "popos",
        "elementary" | "elementaryos" => "elementary",
        "linux" => "linux",
        "docker" | "docker-desktop" => "docker",
        "openwrt" => "openwrt",
        "truenas" | "freenas" => "truenas",
        "openmediavault" | "omv" => "openmediavault",
        "googlechrome" | "chrome" | "chromeos" | "chromeosflex" => "googlechrome",
        "mxlinux" => "mxlinux",
        "endeavouros" => "endeavouros",
        "proxmox" | "proxmoxve" | "pve" => "proxmox",
        "vmware" | "esxi" | "vmwareesxi" | "vsphere" => "vmware",
        "unraid" => "unraid",
        "pfsense" => "pfsense",
        "opnsense" => "opnsense",
        "talos" | "talosos" => "talos",
        // Amazon Linux distros land on the dedicated bird mascot. The
        // generic `aws` smile-arrow is reserved for cases where the
        // host is just *hosted on* AWS (EC2-bootstrapped images
        // without a detected OS, or username-only hints like
        // `ec2-user` before the silent OS probe runs).
        "amzn" | "amazonlinux" | "amazonlinux2" | "amazonlinux2023" => "amazonlinux",
        "aws" | "amazon" | "amazonec2" | "amazonwebservices"
        | "ec2-user" | "ssm-user" => "aws",
        "ecs" | "amazonecs" | "ecstask" | "ecstasks"
        | "elasticcontainerservice" => "ecs",
        "windows" | "windows10" | "windows11" | "powershell" | "pwsh"
        | "cmd" | "command_prompt" | "microsoftwindows" => "windows",
        "oracle" | "oraclelinux" | "ol" => "oracle",
        "kubernetes" | "k8s" => "kubernetes",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Username inference (Termius-style: ec2-user → AWS chip even before the
// silent OS probe runs).
// ---------------------------------------------------------------------------

pub(crate) fn infer_from_username(username: &str) -> Option<&'static str> {
    let u = username.trim().to_ascii_lowercase();
    Some(match u.as_str() {
        "ec2-user" | "ssm-user" => "aws",
        "ubuntu" => "ubuntu",
        "debian" => "debian",
        "fedora" => "fedora",
        "centos" => "centos",
        "rocky" => "rockylinux",
        "almalinux" | "alma" => "almalinux",
        "alpine" => "alpinelinux",
        "arch" => "archlinux",
        "opensuse" | "suse" => "opensuse",
        "freebsd" => "freebsd",
        "openbsd" => "openbsd",
        "netbsd" => "netbsd",
        "kali" => "kalilinux",
        "manjaro" => "manjaro",
        "pi" => "raspberrypi",
        "core" => "alpinelinux",
        "bitnami" => "debian",
        _ => return None,
    })
}

/// Derive an OS hint from a Local Shell tab label so the tab chip can
/// pick a brand-correct icon. Handles `"<distro> (WSL)"` (the shape
/// `wsl --list --quiet` produces) plus the PowerShell / cmd label we
/// surface for native Windows shells. Returns `None` for labels that
/// don't look like local-shell entries.
pub(crate) fn local_shell_os_hint(label: &str) -> Option<String> {
    if let Some(distro) = label.strip_suffix(" (WSL)") {
        return Some(distro.to_ascii_lowercase());
    }
    let lower = label.to_ascii_lowercase();
    if lower.contains("powershell") || lower == "command prompt" || lower == "cmd" {
        return Some("windows".into());
    }
    None
}

/// Resolve the icon glyph and accent color for a curated local terminal.
/// Precedence: the user's explicit override (icon picker), then the OS
/// hint derived from the label (brand icon + brand color), then a generic
/// terminal glyph on the global `accent`. Shared by the Settings card and
/// the local-shell picker so both render a terminal the same way.
pub(crate) fn local_terminal_icon(
    icon: Option<&str>,
    label: &str,
    color: Option<&str>,
    accent: Color,
) -> (BrandIcon, Color) {
    let os = local_shell_os_hint(label);
    let icon_id = icon
        .map(|s| s.to_string())
        .or_else(|| os.clone())
        .unwrap_or_else(|| "terminal".to_string());
    let col = color
        .and_then(crate::widgets::parse_hex_color)
        .or_else(|| os.as_deref().map(|o| resolve_icon(Some(o), accent).1))
        .unwrap_or(accent);
    (custom_icon_glyph(&icon_id), col)
}

/// Cloud-transport tabs carry a prefix in their label so the user
/// can tell SSM-into-EC2 from ECS-Exec-into-container apart
/// (`SSM · ...`, `ECS · ...`, `K8s · ...`). Map that prefix back to
/// a brand id so the tab badge shows the same brand glyph the
/// dynamic-group card showed before the user clicked. Returns
/// `None` for labels without a known cloud prefix; the caller falls
/// through to the generic Tux badge.
pub(crate) fn tab_label_cloud_brand(label: &str) -> Option<&'static str> {
    if label.starts_with("ECS \u{B7} ") {
        Some("ecs")
    } else if label.starts_with("SSM \u{B7} ") {
        Some("aws")
    } else if label.starts_with("K8s \u{B7} ") || label.starts_with("Pod \u{B7} ") {
        Some("kubernetes")
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Color helpers
// ---------------------------------------------------------------------------

pub(crate) fn parse_hex_color(s: &str) -> Option<Color> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some(Color::from_rgb8(r, g, b))
}

// ---------------------------------------------------------------------------
// Custom icon picker, library of user-selectable icons.
// ---------------------------------------------------------------------------

/// Entries shown in the icon picker grid. `id` is persisted in
/// `Connection.custom_icon`. Brand ids resolve via `canonical_brand_id`
/// to a real SVG; bare ids fall through to a Lucide UI glyph.
pub(crate) const CUSTOM_ICONS: &[(&str, &str)] = &[
    // Distros
    ("ubuntu", "Ubuntu"),
    ("debian", "Debian"),
    ("archlinux", "Arch"),
    ("fedora", "Fedora"),
    ("centos", "CentOS"),
    ("redhat", "Red Hat"),
    ("alpinelinux", "Alpine"),
    ("rockylinux", "Rocky"),
    ("almalinux", "Alma"),
    ("opensuse", "openSUSE"),
    ("linux", "Linux"),
    ("aws", "Amazon"),
    ("amazonlinux", "Amazon Linux"),
    ("freebsd", "FreeBSD"),
    ("macos", "macOS"),
    ("gentoo", "Gentoo"),
    ("manjaro", "Manjaro"),
    ("kalilinux", "Kali"),
    ("raspberrypi", "Raspberry Pi"),
    ("nixos", "NixOS"),
    ("linuxmint", "Mint"),
    // Cloud + corporate
    ("aws", "AWS"),
    ("windows", "Windows"),
    ("oracle", "Oracle"),
    ("kubernetes", "Kubernetes"),
    ("docker", "Docker"),
    ("googlechrome", "Chrome"),
    ("vmware", "VMware"),
    ("proxmox", "Proxmox"),
    // Infra generic (Lucide UI fallback)
    ("server", "Server"),
    ("terminal", "Terminal"),
    ("database", "Database"),
    ("cloud", "Cloud"),
    ("container", "Container"),
    ("cpu", "CPU"),
    ("hard_drive", "Disk"),
    ("network", "Network"),
    ("globe", "Globe"),
    ("wifi", "Wi-Fi"),
    ("monitor", "Monitor"),
    ("router", "Router"),
    // Security
    ("key_round", "Key"),
    ("lock", "Lock"),
    ("shield", "Shield"),
    ("fingerprint", "Fingerprint"),
    ("user_cog", "Admin"),
    ("eye", "Watch"),
    // Utility
    ("zap", "Bolt"),
    ("rocket", "Rocket"),
    ("package", "Package"),
    ("boxes", "Boxes"),
    ("archive", "Archive"),
    ("wrench", "Wrench"),
    ("cog", "Cog"),
    ("flame", "Flame"),
    ("bot", "Bot"),
    // Data / Dev
    ("code", "Code"),
    ("file_code", "Code File"),
    ("git_branch", "Branch"),
    ("bug", "Bug"),
    ("activity", "Activity"),
    ("brain", "AI"),
    // Work / Org
    ("briefcase", "Business"),
    ("building", "Building"),
    ("factory", "Factory"),
    ("store", "Store"),
    ("warehouse", "Warehouse"),
    ("home", "Home"),
    // Fun
    ("star", "Star"),
    ("heart", "Heart"),
    ("tag", "Tag"),
    ("flag", "Flag"),
    ("bookmark", "Bookmark"),
    ("folder", "Folder"),
];

/// Preset color palette shown in the picker.
pub(crate) const PRESET_COLORS: &[&str] = &[
    "#E95420", "#A81D33", "#1793D1", "#51A2DA", "#262577",
    "#EE0000", "#0D597F", "#10B981", "#73BA25", "#FCC624",
    "#FF9900", "#AB2B28", "#35BFA4", "#5277C3", "#86BE43",
    "#00B4D8", "#F472B6", "#BD93F9", "#F5A623", "#5FD365",
    "#E86262", "#888888", "#202020", "#FFFFFF",
];

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Resolved brand icon. Brand ids return `Svg(handle)`; non-brand custom
/// picker ids (server, lock, rocket, ...) return `Glyph(text)` from the
/// Lucide UI font.
pub(crate) enum BrandIcon {
    Glyph(Text<'static>),
    Svg(Handle),
}

impl From<Text<'static>> for BrandIcon {
    /// Lucide UI glyphs (`iced_fonts::lucide::*()`) coerce into the
    /// `Glyph` variant automatically, so call sites that historically
    /// passed a `Text` can keep passing one without manual wrapping.
    fn from(text: Text<'static>) -> Self {
        BrandIcon::Glyph(text)
    }
}

impl BrandIcon {
    /// Render the icon at `size` px painted in `color`. For SVG the
    /// `color` is applied via `Svg::style()` (the SVG's `currentColor`
    /// fills resolve to this colour at raster time). For the Lucide
    /// glyph it's plain `Text::color()`.
    pub(crate) fn view<'a, Message>(
        self,
        size: f32,
        color: Color,
    ) -> iced::Element<'a, Message>
    where
        Message: 'a,
    {
        match self {
            BrandIcon::Glyph(t) => t.size(size).color(color).boxed(),
            BrandIcon::Svg(handle) => iced::widget::svg(handle)
                .width(iced::Length::Fixed(size))
                .height(iced::Length::Fixed(size))
                .style(move |_theme: &iced::Theme, _| {
                    iced::widget::svg::Style { color: Some(color) }
                })
                .boxed(),
        }
    }
}

/// Map a custom-icon picker id to a `BrandIcon`. Brand entries return
/// the embedded SVG; everything else falls through to the Lucide UI
/// glyph table.
pub(crate) fn custom_icon_glyph(id: &str) -> BrandIcon {
    if let Some(canonical) = canonical_brand_id(id)
        && let Some(handle) = brand_handle(canonical)
    {
        return BrandIcon::Svg(handle);
    }
    BrandIcon::Glyph(match id {
        "terminal" => iced_fonts::lucide::terminal(),
        "database" => iced_fonts::lucide::database(),
        "cloud" => iced_fonts::lucide::cloud(),
        "container" => iced_fonts::lucide::container(),
        "cpu" => iced_fonts::lucide::cpu(),
        "hard_drive" => iced_fonts::lucide::hard_drive(),
        "network" => iced_fonts::lucide::network(),
        "globe" => iced_fonts::lucide::globe(),
        "wifi" => iced_fonts::lucide::wifi(),
        "monitor" => iced_fonts::lucide::monitor(),
        "router" => iced_fonts::lucide::router(),
        "key_round" => iced_fonts::lucide::key_round(),
        "lock" => iced_fonts::lucide::lock(),
        "shield" => iced_fonts::lucide::shield(),
        "fingerprint" => iced_fonts::lucide::fingerprint(),
        "user_cog" => iced_fonts::lucide::user_cog(),
        "eye" => iced_fonts::lucide::eye(),
        "zap" => iced_fonts::lucide::zap(),
        "rocket" => iced_fonts::lucide::rocket(),
        "package" => iced_fonts::lucide::package(),
        "boxes" => iced_fonts::lucide::boxes(),
        "archive" => iced_fonts::lucide::archive(),
        "wrench" => iced_fonts::lucide::wrench(),
        "cog" => iced_fonts::lucide::cog(),
        "flame" => iced_fonts::lucide::flame(),
        "bot" => iced_fonts::lucide::bot(),
        "code" => iced_fonts::lucide::code(),
        "file_code" => iced_fonts::lucide::file_code(),
        "git_branch" => iced_fonts::lucide::git_branch(),
        "bug" => iced_fonts::lucide::bug(),
        "activity" => iced_fonts::lucide::activity(),
        "brain" => iced_fonts::lucide::brain(),
        "briefcase" => iced_fonts::lucide::briefcase(),
        "building" => iced_fonts::lucide::building(),
        "factory" => iced_fonts::lucide::factory(),
        "store" => iced_fonts::lucide::store(),
        "warehouse" => iced_fonts::lucide::warehouse(),
        "home" => iced_fonts::lucide::house(),
        "star" => iced_fonts::lucide::star(),
        "heart" => iced_fonts::lucide::heart(),
        "tag" => iced_fonts::lucide::tag(),
        "flag" => iced_fonts::lucide::flag(),
        "bookmark" => iced_fonts::lucide::bookmark(),
        "folder" => iced_fonts::lucide::folder(),
        // Anything else: resolve against the full Lucide library parsed
        // from the font (ids picked via the icon-picker search). The
        // whole font is bundled, so this reaches every Lucide glyph
        // without an extra hand-written arm. Unknown ids fall to server.
        other => match lucide_char(other) {
            Some(ch) => iced::widget::text(ch.to_string()).font(iced_fonts::LUCIDE_FONT),
            None => iced_fonts::lucide::server(),
        },
    })
}

// ---------------------------------------------------------------------------
// Full Lucide library (parsed from the embedded font for the picker search)
// ---------------------------------------------------------------------------

/// Every `(glyph-name, char)` pair in the bundled Lucide font, parsed once
/// from `LUCIDE_FONT_BYTES`. The font ships whole in the binary already, so
/// exposing the full set in the picker costs no extra weight; we only walk
/// the cmap + glyph-name table on first use. Names keep their canonical
/// hyphenated Lucide spelling (e.g. `key-round`).
fn lucide_table() -> &'static [(String, char)] {
    use std::sync::OnceLock;
    static TABLE: OnceLock<Vec<(String, char)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut out: Vec<(String, char)> = Vec::new();
        let Ok(face) = ttf_parser::Face::parse(iced_fonts::LUCIDE_FONT_BYTES, 0) else {
            return out;
        };
        if let Some(sub) = face
            .tables()
            .cmap
            .and_then(|c| c.subtables.into_iter().find(|s| s.is_unicode()))
        {
            sub.codepoints(|cp| {
                if let Ok(ch) = char::try_from(cp)
                    && let Some(gid) = face.glyph_index(ch)
                    && let Some(name) = face.glyph_name(gid)
                {
                    out.push((name.to_string(), ch));
                }
            });
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out.dedup_by(|a, b| a.0 == b.0);
        out
    })
}

/// Look up a Lucide glyph char by id. Tries the raw hyphenated name first,
/// then the underscore spelling some legacy picker ids use (`key_round`).
fn lucide_char(id: &str) -> Option<char> {
    let table = lucide_table();
    let find = |name: &str| table.iter().find(|(n, _)| n == name).map(|(_, c)| *c);
    find(id).or_else(|| find(&id.replace('_', "-")))
}

/// Filter the full Lucide library by a search query, returning up to `limit`
/// `(name, char)` matches. An empty query yields nothing (the picker shows
/// the curated preset grid instead). Matches are substring, case-insensitive.
pub(crate) fn lucide_search(query: &str, limit: usize) -> Vec<(&'static str, char)> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    lucide_table()
        .iter()
        .filter(|(name, _)| name.contains(&q))
        .take(limit)
        .map(|(name, ch)| (name.as_str(), *ch))
        .collect()
}

/// (BrandIcon, brand colour) for a cloud provider id. Used on cloud
/// account cards. AWS and Kubernetes hit the SVG registry; unknown
/// providers get the Lucide cloud glyph at the caller's fallback colour.
pub(crate) fn provider_icon(provider: &str, fallback_color: Color) -> (BrandIcon, Color) {
    match provider {
        "aws" => (
            BrandIcon::Svg(brand_handle("aws").expect("aws SVG bundled")),
            brand_color("aws").expect("aws color set"),
        ),
        "ecs" => (
            BrandIcon::Svg(brand_handle("ecs").expect("ecs SVG bundled")),
            brand_color("ecs").expect("ecs color set"),
        ),
        "k8s" | "kubernetes" => (
            BrandIcon::Svg(brand_handle("kubernetes").expect("kubernetes SVG bundled")),
            brand_color("kubernetes").expect("kubernetes color set"),
        ),
        _ => (
            BrandIcon::Glyph(iced_fonts::lucide::cloud()),
            fallback_color,
        ),
    }
}

/// (BrandIcon, the colour to draw it in) of a sync service that has a
/// mark of its own (`dropbox`, `github`, `git`); `None` for the rest,
/// which take a plain glyph. Drawn in the brand's own colour on a
/// neutral chip, never recoloured: GitHub's mark may only be black or
/// white, so it takes `monochrome` (the theme's text colour).
pub(crate) fn service_icon(id: &str, monochrome: Color) -> Option<(BrandIcon, Color)> {
    let handle = brand_handle(id)?;
    let color = if id == "github" { monochrome } else { brand_color(id)? };
    Some((BrandIcon::Svg(handle), color))
}

/// (BrandIcon, the colour to draw it in) of an AI client or provider:
/// an MCP client key (`claude_code`, `cursor`, ...) or an AI provider id
/// (`anthropic`, `gemini`, ...). Marks whose brand colour is black (or
/// near it) take `monochrome`, the theme's text colour, so they stay
/// visible on a dark surface; the rest keep their brand colour. `None`
/// for the ones with no bundled mark, which the caller draws as a
/// monogram.
pub(crate) fn ai_brand_icon(id: &str, monochrome: Color) -> Option<(BrandIcon, Color)> {
    let (mark, color) = match id {
        "claude_code" | "claude_desktop" => ("claude", Some(Color::from_rgb8(0xD9, 0x77, 0x57))),
        "anthropic" => ("anthropic", None),
        "cursor" => ("cursor", None),
        "gemini_cli" | "gemini" => ("googlegemini", Some(Color::from_rgb8(0x8E, 0x75, 0xB2))),
        "copilot" => ("githubcopilot", None),
        "windsurf" => ("windsurf", None),
        "mistral" => ("mistralai", Some(Color::from_rgb8(0xFA, 0x52, 0x0F))),
        "perplexity" => ("perplexity", Some(Color::from_rgb8(0x1F, 0xB8, 0xCD))),
        "openrouter" => ("openrouter", None),
        "deepseek" => ("deepseek", Some(Color::from_rgb8(0x57, 0x86, 0xFE))),
        "xai" => ("x", None),
        _ => return None,
    };
    Some((BrandIcon::Svg(brand_handle(mark)?), color.unwrap_or(monochrome)))
}

/// Resolve an OS id to (BrandIcon, bg_color). Falls back to the bundled
/// Tux SVG painted at `fallback_color` when the id matches no known
/// alias.
pub(crate) fn resolve_icon(os: Option<&str>, fallback_color: Color) -> (BrandIcon, Color) {
    if let Some(id) = os
        && let Some(canonical) = canonical_brand_id(id)
        && let Some(handle) = brand_handle(canonical)
    {
        return (
            BrandIcon::Svg(handle),
            brand_color(canonical).unwrap_or(fallback_color),
        );
    }
    // Tux fallback, painted at the caller's fallback colour so
    // disconnected hosts read in accent-colour and connected ones in
    // the success-green chip.
    (
        BrandIcon::Svg(brand_handle("linux").expect("linux Tux SVG bundled")),
        fallback_color,
    )
}

/// The brand colour of a picked icon that is a brand mark (`ubuntu`,
/// `aws`, ...); `None` for a plain glyph.
pub(crate) fn custom_icon_brand_color(id: &str) -> Option<Color> {
    canonical_brand_id(id).and_then(brand_color)
}

/// Resolves (BrandIcon, brand colour) for a connection. Precedence:
///   1. `custom_color` / `custom_icon` overrides.
///   2. `detected_os` → brand SVG + brand colour.
///   3. Username hint (`ec2-user` → aws, `ubuntu` → ubuntu, ...).
///   4. Tux SVG painted at `fallback_color`.
pub(crate) fn resolve_for(
    detected_os: Option<&str>,
    custom_icon: Option<&str>,
    custom_color: Option<&str>,
    username: Option<&str>,
    fallback_color: Color,
) -> (BrandIcon, Color) {
    // Custom overrides take priority.
    if custom_icon.is_some() || custom_color.is_some() {
        let (icon, brand_col) = match custom_icon {
            Some(id) => (custom_icon_glyph(id), custom_icon_brand_color(id)),
            None => {
                let (icon, col) = resolve_icon(detected_os, fallback_color);
                (icon, Some(col))
            }
        };
        let color = custom_color
            .and_then(parse_hex_color)
            .or(brand_col)
            .unwrap_or(fallback_color);
        return (icon, color);
    }

    // Auto path: detected_os wins, username is a fallback hint.
    let inferred = match detected_os {
        Some(os) => Some(os.to_string()),
        None => username.and_then(infer_from_username).map(String::from),
    };
    resolve_icon(inferred.as_deref(), fallback_color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sync_service_mark_is_bundled_with_its_colour() {
        for id in ["dropbox", "github", "git"] {
            assert!(service_icon(id, Color::WHITE).is_some(), "{id}");
            assert!(canonical_brand_id(id).is_none(), "{id} is not a host OS");
        }
        let (_, github) = service_icon("github", Color::BLACK).unwrap();
        assert_eq!(github, Color::BLACK, "GitHub's mark is black or white, never a brand colour");
        assert!(service_icon("onedrive", Color::WHITE).is_none(), "OneDrive takes the plain cloud glyph");
    }

    #[test]
    fn every_ai_mark_is_bundled() {
        for id in [
            "claude_code", "claude_desktop", "anthropic", "cursor", "gemini_cli", "gemini",
            "copilot", "windsurf", "mistral", "perplexity", "openrouter", "deepseek", "xai",
        ] {
            assert!(ai_brand_icon(id, Color::WHITE).is_some(), "{id}");
        }
        for id in ["openai", "codex", "groq", "custom"] {
            assert!(ai_brand_icon(id, Color::WHITE).is_none(), "{id} has no bundled mark");
        }
        for mark in ["claude", "cursor", "googlegemini", "githubcopilot", "x"] {
            assert!(canonical_brand_id(mark).is_none(), "{mark} is not a host OS");
        }
    }

    #[test]
    fn lucide_font_exposes_named_glyphs() {
        // The embedded font must carry human-readable glyph names for the
        // picker search to work. A few hundred is the floor for Lucide.
        let table = lucide_table();
        assert!(
            table.len() > 200,
            "expected a populated Lucide table, got {}",
            table.len()
        );
    }

    #[test]
    fn lucide_search_finds_common_icons() {
        // "server" is a canonical Lucide glyph and a search anchor.
        let hits = lucide_search("server", 50);
        assert!(hits.iter().any(|(name, _)| *name == "server"));
        // Empty query yields nothing (picker shows the preset grid).
        assert!(lucide_search("", 50).is_empty());
    }

    #[test]
    fn lucide_char_resolves_underscore_aliases() {
        // Legacy picker ids use underscores; the font names use hyphens.
        assert!(lucide_char("key_round").is_some());
        assert!(lucide_char("key-round").is_some());
    }
}
