use iced::font::{Family, Weight};
use iced::{Color, Font};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

// ---------------------------------------------------------------------------
// System UI font stack
// ---------------------------------------------------------------------------
//
// The UI uses one bundled font, Noto Sans, on every platform. A single
// standard means the UI looks identical regardless of OS and never depends
// on a system font being installed. Noto Sans covers Latin, Latin Extended,
// Cyrillic, Greek and Vietnamese in one family (so all of our Latin/Cyrillic
// languages render from the bundle); Arabic script comes from the bundled
// Noto Sans Arabic and CJK is downloaded on demand. cosmic-text resolves the
// family from the fonts we register in `main.rs` via fontdb, and falls back
// per-codepoint to the Arabic / CJK / Nerd faces as needed.
//
// The bundled files answer to "Oryxis Noto Sans", not "Noto Sans": their
// `name` table is rewritten (glyphs, metrics and hinting untouched). The
// font system loads the machine's fonts BEFORE ours and a family query
// keeps the first face that ties on weight, stretch and style, so under the
// plain name any Noto Sans the user has installed replaced ours across the
// whole UI, in whatever version it happened to be. A name only we ship
// cannot be shadowed.
//
// The user can set the UI in another installed family instead; the
// bundled one stays the default and what "default" goes back to.

/// The bundled UI family, and the UI family until the user picks another
/// one (Settings > Interface > Interface font).
pub const BUNDLED_UI_FAMILY: &str = "Oryxis Noto Sans";

/// The UI family in use. Process-wide like the language: every window
/// draws with it, and `iced::font::set_defaults` swaps the renderer's
/// default to match whenever it changes (see `set_ui_family`).
static UI_FAMILY: std::sync::RwLock<&'static str> = std::sync::RwLock::new(BUNDLED_UI_FAMILY);

/// The family every piece of UI text is set in.
pub fn ui_family() -> &'static str {
    *UI_FAMILY.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Switch the UI family: `None` (or an empty name) restores the bundled
/// one. Only this side changes here; the caller also hands
/// `system_ui()` to `iced::font::set_defaults` so text that names no
/// font follows, or to `iced::Settings::font` before the first window.
pub fn set_ui_family(name: Option<&str>) {
    let family = match name.map(str::trim) {
        Some(n) if !n.is_empty() => oryxis_terminal::widget::intern_font_name(n),
        _ => BUNDLED_UI_FAMILY,
    };
    *UI_FAMILY.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = family;
}

/// Switch the UI family and the renderer's default font together, live:
/// `iced::font::set_defaults` rebuilds every window's renderer and lays
/// the interface out again, so text that names no font follows too. The
/// text size stays the one the app starts with.
pub fn apply_ui_font<Message: Send + 'static>(name: Option<&str>) -> iced::Task<Message> {
    set_ui_family(name);
    iced::font::set_defaults(system_ui(), iced::Settings::default().text_size)
}

/// System UI font at Regular (400), the default for body text, labels,
/// inputs and sidebar items.
pub fn system_ui() -> Font {
    Font {
        family: Family::Name(ui_family()),
        weight: Weight::Normal,
        stretch: iced::font::Stretch::Normal,
        style: iced::font::Style::Normal,
    }
}

/// System UI font at SemiBold (600), for elements that need presence:
/// tabs, active chips, headings, important buttons.
pub fn system_ui_semibold() -> Font {
    Font { weight: Weight::Semibold, ..system_ui() }
}


/// Global app theme index.
static ACTIVE_THEME: AtomicUsize = AtomicUsize::new(0);

/// Whether the window was created with a transparent surface. Decided
/// once in `main`, before the runtime builds the window, from the stored
/// `terminal_opacity`: the flag is creation-time on every platform, so a
/// window born opaque can never show the desktop no matter what the
/// setting says later. Everything downstream gates on this rather than
/// on the opacity value, which is why lowering the slider on an opaque
/// window offers a restart instead of drawing a wrong frame.
static WINDOW_TRANSPARENT: AtomicBool = AtomicBool::new(false);

/// Terminal background opacity in percent (100 = opaque, the default).
/// Live: with a transparent window the user can drag this all the way to
/// 100 and back without a restart.
static TERMINAL_OPACITY: AtomicUsize = AtomicUsize::new(100);

/// Record how the window was actually created. Called once from `main`.
pub fn set_window_transparent(on: bool) {
    WINDOW_TRANSPARENT.store(on, Ordering::Relaxed);
}

/// True when the surface can show what is behind the window.
pub fn window_transparent() -> bool {
    WINDOW_TRANSPARENT.load(Ordering::Relaxed)
}

/// Store the user's opacity, clamped to the range the UI offers. Values
/// below `MIN_TERMINAL_OPACITY` are unreadable and the picker never
/// produces them; a hand-edited vault row is clamped rather than obeyed.
pub fn set_terminal_opacity(percent: u8) {
    TERMINAL_OPACITY.store(
        percent.clamp(MIN_TERMINAL_OPACITY, 100) as usize,
        Ordering::Relaxed,
    );
}

/// The stored opacity in percent, whether or not it can be applied.
pub fn terminal_opacity() -> u8 {
    TERMINAL_OPACITY.load(Ordering::Relaxed) as u8
}

/// Lowest opacity the picker offers. Below this the foreground text
/// stops being readable over an arbitrary desktop, so it is a floor,
/// not a preference.
pub const MIN_TERMINAL_OPACITY: u8 = 30;

/// The percentages the picker offers, densest where the difference is
/// actually visible. Descending so the list reads from opaque (the
/// default, and where the ring starts) downwards.
pub const OPACITY_STEPS: [u8; 11] = [100, 95, 90, 85, 80, 75, 70, 60, 50, 40, 30];

/// The alpha a given opacity resolves to, or `None` when the terminal
/// ends up opaque (the value is 100, or the window was born opaque and
/// cannot show anything behind it). The single authority for "is the
/// terminal translucent right now": callers branch on this, never on
/// the raw setting, and a per-host override goes through the same gate
/// as the global one, so a host asking for 70% on an opaque window
/// renders exactly like one asking for 100%, not like a hole.
pub fn alpha_for_opacity(percent: u8) -> Option<f32> {
    if !window_transparent() || percent >= 100 {
        return None;
    }
    Some(f32::from(percent.max(MIN_TERMINAL_OPACITY)) / 100.0)
}

/// Active *custom* UI theme colors, if any. A non-null pointer (to a
/// `Box::leak`'d `ThemeColors`) wins over the built-in `ACTIVE_THEME`. Set
/// only when the user selects a custom UI theme, so the bounded leak on
/// switch (a previous selection may still be borrowed by an in-flight
/// `t()` return, so it can't be freed) is negligible.
static ACTIVE_CUSTOM: std::sync::atomic::AtomicPtr<ThemeColors> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// Activate a custom UI theme (its resolved colors). Cleared by selecting a
/// built-in via `AppTheme::set_active`.
pub fn set_active_custom_ui(colors: ThemeColors) {
    let leaked = Box::into_raw(Box::new(colors));
    let _old = ACTIVE_CUSTOM.swap(leaked, Ordering::Relaxed);
    // `_old` intentionally leaked, see the field doc.
}

/// Drop back to the built-in `AppTheme` colors.
pub fn clear_active_custom_ui() {
    ACTIVE_CUSTOM.store(std::ptr::null_mut(), Ordering::Relaxed);
}

/// A vault's chrome theme: a built-in, or a custom UI theme's resolved
/// colors (which win). Copied around freely; the custom colors are a
/// `Box::leak`'d table (see `ACTIVE_CUSTOM`), so the reference is
/// `'static`.
#[derive(Debug, Clone, Copy)]
pub struct ThemeSelection {
    builtin: AppTheme,
    custom: Option<&'static ThemeColors>,
}

impl ThemeSelection {
    /// The built-in theme called `name` (the stored `app_theme` of a vault
    /// read before its unlock; a custom one resolves with the vault's
    /// themes once it is loaded). Unknown or absent: the default.
    pub fn named(name: Option<&str>) -> Self {
        Self { builtin: name.map_or(AppTheme::OryxisDark, AppTheme::from_name), custom: None }
    }

    /// What the process-wide theme is right now (the vault the code in
    /// `update` works on keeps it there).
    pub fn current() -> Self {
        let custom = ACTIVE_CUSTOM.load(Ordering::Relaxed);
        Self {
            builtin: AppTheme::global(),
            // SAFETY: see `OryxisColors::t`.
            custom: (!custom.is_null()).then(|| unsafe { &*custom }),
        }
    }

    /// Make this the process-wide theme (a window on this vault is the
    /// one `update` now works on).
    pub fn apply(self) {
        let idx = AppTheme::ALL.iter().position(|t| *t == self.builtin).unwrap_or(0);
        ACTIVE_THEME.store(idx, Ordering::Relaxed);
        let ptr = self.custom.map_or(std::ptr::null_mut(), |c| {
            c as *const ThemeColors as *mut ThemeColors
        });
        ACTIVE_CUSTOM.store(ptr, Ordering::Relaxed);
    }

    fn colors(self) -> &'static ThemeColors {
        self.custom.unwrap_or_else(|| self.builtin.colors_ref())
    }
}

#[cfg(test)]
impl ThemeSelection {
    pub fn builtin(theme: AppTheme) -> Self {
        Self { builtin: theme, custom: None }
    }

    pub fn custom(builtin: AppTheme, colors: &'static ThemeColors) -> Self {
        Self { builtin, custom: Some(colors) }
    }
}

thread_local! {
    /// The theme of the window being drawn, while a view is built or a
    /// window's widgets draw (`with_selection`). Several windows on
    /// several vaults share the process-wide theme; this is how each
    /// one draws in its own.
    static SCOPE: std::cell::Cell<Option<ThemeSelection>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with `selection` as the theme `OryxisColors::t()` and
/// `AppTheme::active()` answer, restoring whatever was in scope before.
pub fn with_selection<R>(selection: ThemeSelection, f: impl FnOnce() -> R) -> R {
    let previous = SCOPE.with(|s| s.replace(Some(selection)));
    struct Restore(Option<ThemeSelection>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SCOPE.with(|s| s.set(self.0));
        }
    }
    let _restore = Restore(previous);
    f()
}

/// [`with_selection`] for the length of a scope (a view pass).
pub struct SelectionScope(Option<ThemeSelection>);

impl SelectionScope {
    pub fn enter(selection: ThemeSelection) -> Self {
        Self(SCOPE.with(|s| s.replace(Some(selection))))
    }
}

impl Drop for SelectionScope {
    fn drop(&mut self) {
        SCOPE.with(|s| s.set(self.0));
    }
}

fn scoped() -> Option<ThemeSelection> {
    SCOPE.with(std::cell::Cell::get)
}

/// Available app themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppTheme {
    OryxisDark,
    OryxisLight,
    Termius,
    Darcula,
    IslandsDark,
    Dracula,
    Monokai,
    HackerGreen,
    OneDark,
    Nord,
    NordLight,
    SolarizedDark,
    SolarizedLight,
    PaperLight,
}

impl AppTheme {
    pub const ALL: &[AppTheme] = &[
        Self::OryxisDark,
        Self::OryxisLight,
        Self::Termius,
        Self::Darcula,
        Self::IslandsDark,
        Self::Dracula,
        Self::Monokai,
        Self::HackerGreen,
        Self::OneDark,
        Self::Nord,
        Self::NordLight,
        Self::SolarizedDark,
        Self::SolarizedLight,
        Self::PaperLight,
    ];

    pub fn name(&self) -> &'static str {
        match self {
            Self::OryxisDark => "Oryxis Dark",
            Self::OryxisLight => "Oryxis Light",
            Self::Termius => "Termius",
            Self::Darcula => "Darcula",
            Self::IslandsDark => "Islands Dark",
            Self::Dracula => "Dracula",
            Self::Monokai => "Monokai",
            Self::HackerGreen => "Hacker Green",
            Self::OneDark => "One Dark",
            Self::Nord => "Nord",
            Self::NordLight => "Nord Light",
            Self::SolarizedDark => "Solarized Dark",
            Self::SolarizedLight => "Solarized Light",
            Self::PaperLight => "Paper Light",
        }
    }

    pub fn set_active(theme: AppTheme) {
        // Selecting a built-in clears any active custom UI theme.
        clear_active_custom_ui();
        let idx = Self::ALL.iter().position(|t| *t == theme).unwrap_or(0);
        ACTIVE_THEME.store(idx, Ordering::Relaxed);
    }

    /// This theme's `&'static` color table.
    pub fn colors_ref(&self) -> &'static ThemeColors {
        match self {
            Self::OryxisDark => &ORYXIS_DARK,
            Self::OryxisLight => &ORYXIS_LIGHT,
            Self::Termius => &TERMIUS,
            Self::Darcula => &DARCULA,
            Self::IslandsDark => &ISLANDS_DARK,
            Self::Dracula => &DRACULA,
            Self::Monokai => &MONOKAI,
            Self::HackerGreen => &HACKER_GREEN,
            Self::OneDark => &ONE_DARK,
            Self::Nord => &NORD,
            Self::NordLight => &NORD_LIGHT,
            Self::SolarizedDark => &SOLARIZED_DARK,
            Self::SolarizedLight => &SOLARIZED_LIGHT,
            Self::PaperLight => &PAPER_LIGHT,
        }
    }

    /// The built-in theme in force: the one of the window being drawn
    /// when a view or a draw is in progress, else the process-wide one.
    pub fn active() -> AppTheme {
        scoped().map_or_else(Self::global, |s| s.builtin)
    }

    fn global() -> AppTheme {
        let idx = ACTIVE_THEME.load(Ordering::Relaxed);
        Self::ALL.get(idx).copied().unwrap_or(AppTheme::OryxisDark)
    }

    /// Inverse of `name()`, used when re-hydrating the persisted
    /// `app_theme` setting on boot. Unknown / stale strings fall back
    /// to the default so a renamed theme can never make the app
    /// unusable.
    pub fn from_name(name: &str) -> AppTheme {
        Self::ALL
            .iter()
            .copied()
            .find(|t| t.name() == name)
            .unwrap_or(AppTheme::OryxisDark)
    }
}

/// Oryxis UI colors, resolved from the active theme.
/// All methods are static lookups so existing `OryxisColors::ACCENT` style calls
/// resolve through `OryxisColors::t()`, which follows the active theme.
pub struct OryxisColors;

impl OryxisColors {
    // ── Theme-aware accessors ──
    pub fn t() -> &'static ThemeColors {
        if let Some(selection) = scoped() {
            return selection.colors();
        }
        let custom = ACTIVE_CUSTOM.load(Ordering::Relaxed);
        if !custom.is_null() {
            // SAFETY: `ACTIVE_CUSTOM` is only ever set to a `Box::leak`'d
            // `ThemeColors` (never freed), so the reference is `'static`.
            return unsafe { &*custom };
        }
        AppTheme::active().colors_ref()
    }
}

/// Raw color data for a theme.
#[derive(Debug, Clone, Copy)]
pub struct ThemeColors {
    pub bg_primary: Color,
    pub bg_sidebar: Color,
    pub bg_surface: Color,
    pub bg_hover: Color,
    pub bg_selected: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub terminal_bg: Color,
    pub terminal_fg: Color,
    pub terminal_cursor: Color,
    pub border: Color,
    pub border_focus: Color,
    /// Filled background for primary CTA buttons (`+ HOST`, `+ ADD`,
    /// modal Save, etc.). Per-theme so we can ship readable foregrounds
    /// even on themes whose `accent` is too pale or too saturated for a
    /// generic auto-contrast pick. The buttons that paint with this
    /// also paint their label with `button_text`.
    pub button_bg: Color,
    pub button_bg_hover: Color,
    pub button_text: Color,
}

/// The 21 editable UI color fields in a stable order: `(label, group)`.
/// Custom UI themes store their colors as a `[String; 21]` indexed by this
/// order, so there's no per-field enum to keep in sync.
pub const UI_COLOR_FIELDS: [(&str, &str); 21] = [
    ("Primary background", "Backgrounds"),
    ("Sidebar", "Backgrounds"),
    ("Surface", "Backgrounds"),
    ("Hover", "Backgrounds"),
    ("Selected", "Backgrounds"),
    ("Primary text", "Text"),
    ("Secondary text", "Text"),
    ("Muted text", "Text"),
    ("Accent", "Accent"),
    ("Accent hover", "Accent"),
    ("Success", "Semantic"),
    ("Warning", "Semantic"),
    ("Error", "Semantic"),
    ("Terminal background", "Terminal"),
    ("Terminal text", "Terminal"),
    ("Terminal cursor", "Terminal"),
    ("Border", "Borders"),
    ("Focus border", "Borders"),
    ("Button background", "Buttons"),
    ("Button hover", "Buttons"),
    ("Button text", "Buttons"),
];

pub(crate) fn color_to_hex(c: Color) -> String {
    let q = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", q(c.r), q(c.g), q(c.b))
}

fn hex_to_color(s: &str, fallback: Color) -> Color {
    let h = s.trim().trim_start_matches('#');
    if h.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&h[0..2], 16),
            u8::from_str_radix(&h[2..4], 16),
            u8::from_str_radix(&h[4..6], 16),
        )
    {
        Color::from_rgb8(r, g, b)
    } else {
        fallback
    }
}

/// `ThemeColors` -> the 21 hex strings (UI_COLOR_FIELDS order). Used to seed
/// a new custom UI theme from a built-in.
pub fn theme_colors_to_hex(c: &ThemeColors) -> [String; 21] {
    [
        color_to_hex(c.bg_primary),
        color_to_hex(c.bg_sidebar),
        color_to_hex(c.bg_surface),
        color_to_hex(c.bg_hover),
        color_to_hex(c.bg_selected),
        color_to_hex(c.text_primary),
        color_to_hex(c.text_secondary),
        color_to_hex(c.text_muted),
        color_to_hex(c.accent),
        color_to_hex(c.accent_hover),
        color_to_hex(c.success),
        color_to_hex(c.warning),
        color_to_hex(c.error),
        color_to_hex(c.terminal_bg),
        color_to_hex(c.terminal_fg),
        color_to_hex(c.terminal_cursor),
        color_to_hex(c.border),
        color_to_hex(c.border_focus),
        color_to_hex(c.button_bg),
        color_to_hex(c.button_bg_hover),
        color_to_hex(c.button_text),
    ]
}

/// The 21 hex strings -> `ThemeColors` (invalid entries fall back to the
/// corresponding Oryxis Dark color so a malformed theme still renders).
pub fn theme_colors_from_hex(h: &[String; 21]) -> ThemeColors {
    let d = &ORYXIS_DARK;
    ThemeColors {
        bg_primary: hex_to_color(&h[0], d.bg_primary),
        bg_sidebar: hex_to_color(&h[1], d.bg_sidebar),
        bg_surface: hex_to_color(&h[2], d.bg_surface),
        bg_hover: hex_to_color(&h[3], d.bg_hover),
        bg_selected: hex_to_color(&h[4], d.bg_selected),
        text_primary: hex_to_color(&h[5], d.text_primary),
        text_secondary: hex_to_color(&h[6], d.text_secondary),
        text_muted: hex_to_color(&h[7], d.text_muted),
        accent: hex_to_color(&h[8], d.accent),
        accent_hover: hex_to_color(&h[9], d.accent_hover),
        success: hex_to_color(&h[10], d.success),
        warning: hex_to_color(&h[11], d.warning),
        error: hex_to_color(&h[12], d.error),
        terminal_bg: hex_to_color(&h[13], d.terminal_bg),
        terminal_fg: hex_to_color(&h[14], d.terminal_fg),
        terminal_cursor: hex_to_color(&h[15], d.terminal_cursor),
        border: hex_to_color(&h[16], d.border),
        border_focus: hex_to_color(&h[17], d.border_focus),
        button_bg: hex_to_color(&h[18], d.button_bg),
        button_bg_hover: hex_to_color(&h[19], d.button_bg_hover),
        button_text: hex_to_color(&h[20], d.button_text),
    }
}

pub const ORYXIS_DARK: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb(0.086, 0.102, 0.098),
    bg_sidebar: Color::from_rgb(0.067, 0.082, 0.078),
    bg_surface: Color::from_rgb(0.118, 0.137, 0.133),
    bg_hover: Color::from_rgb(0.145, 0.169, 0.165),
    bg_selected: Color::from_rgb(0.173, 0.200, 0.196),
    text_primary: Color::from_rgb(0.90, 0.91, 0.90),
    text_secondary: Color::from_rgb(0.55, 0.57, 0.56),
    text_muted: Color::from_rgb(0.35, 0.37, 0.36),
    accent: Color::from_rgb(0.133, 0.60, 0.569),
    accent_hover: Color::from_rgb(0.20, 0.70, 0.667),
    success: Color::from_rgb(0.30, 0.78, 0.55),
    warning: Color::from_rgb(0.95, 0.73, 0.25),
    error: Color::from_rgb(0.92, 0.33, 0.38),
    terminal_bg: Color::from_rgb(0.055, 0.071, 0.067),
    terminal_fg: Color::from_rgb(0.85, 0.87, 0.85),
    terminal_cursor: Color::from_rgb(0.133, 0.60, 0.569),
    border: Color::from_rgb(0.157, 0.196, 0.192),
    border_focus: Color::from_rgb(0.133, 0.60, 0.569),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical;
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb(0.133, 0.60, 0.569),
    button_bg_hover: Color::from_rgb(0.20, 0.70, 0.667),
    button_text: Color::WHITE,
};

pub const ORYXIS_LIGHT: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb(0.95, 0.96, 0.95),
    bg_sidebar: Color::from_rgb(0.92, 0.93, 0.92),
    bg_surface: Color::from_rgb(1.0, 1.0, 1.0),
    bg_hover: Color::from_rgb(0.90, 0.91, 0.90),
    bg_selected: Color::from_rgb(0.85, 0.87, 0.86),
    text_primary: Color::from_rgb(0.12, 0.14, 0.13),
    text_secondary: Color::from_rgb(0.40, 0.42, 0.41),
    text_muted: Color::from_rgb(0.60, 0.62, 0.61),
    accent: Color::from_rgb(0.10, 0.50, 0.47),
    accent_hover: Color::from_rgb(0.133, 0.60, 0.569),
    success: Color::from_rgb(0.20, 0.65, 0.45),
    warning: Color::from_rgb(0.85, 0.63, 0.15),
    error: Color::from_rgb(0.82, 0.23, 0.28),
    terminal_bg: Color::from_rgb(0.98, 0.98, 0.98),
    terminal_fg: Color::from_rgb(0.15, 0.17, 0.16),
    terminal_cursor: Color::from_rgb(0.10, 0.50, 0.47),
    border: Color::from_rgb(0.85, 0.87, 0.86),
    border_focus: Color::from_rgb(0.10, 0.50, 0.47),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical;
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb(0.10, 0.50, 0.47),
    button_bg_hover: Color::from_rgb(0.133, 0.60, 0.569),
    button_text: Color::WHITE,
};

/// Termius, neutral dark navy with cyan accent. Re-tuned off real screenshots:
/// surfaces are gray-blue (not navy-heavy), accent matches the "+ HOST" button.
pub const TERMIUS: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb8(27, 31, 40),        // #1B1F28
    bg_sidebar: Color::from_rgb8(20, 24, 31),        // #14181F
    bg_surface: Color::from_rgb8(42, 47, 56),        // #2A2F38, gray-blue card
    bg_hover: Color::from_rgb8(49, 55, 65),          // #313741
    bg_selected: Color::from_rgb8(56, 63, 74),       // #383F4A
    text_primary: Color::from_rgb8(237, 240, 245),   // #EDF0F5
    text_secondary: Color::from_rgb8(176, 184, 196), // #B0B8C4
    text_muted: Color::from_rgb8(122, 132, 146),     // #7A8492
    accent: Color::from_rgb8(43, 194, 208),          // #2BC2D0, Termius cyan
    accent_hover: Color::from_rgb8(80, 214, 226),    // #50D6E2
    success: Color::from_rgb8(95, 211, 101),         // #5FD365, Connect green
    warning: Color::from_rgb8(231, 171, 82),
    error: Color::from_rgb8(232, 98, 98),
    terminal_bg: Color::from_rgb8(22, 26, 33),
    terminal_fg: Color::from_rgb8(224, 229, 237),
    terminal_cursor: Color::from_rgb8(43, 194, 208),
    border: Color::from_rgb8(46, 52, 66),            // #2E3442
    border_focus: Color::from_rgb8(43, 194, 208),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical;
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb8(43, 194, 208),
    button_bg_hover: Color::from_rgb8(80, 214, 226),
    button_text: Color::WHITE,
};

/// Darcula, JetBrains' signature dark theme (editor bg `#2B2B2B`, tool window
/// bg `#3C3F41`, keyword orange, string green, selection blue).
pub const DARCULA: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb8(43, 43, 43),        // #2B2B2B, editor bg
    bg_sidebar: Color::from_rgb8(60, 63, 65),        // #3C3F41, tool window
    bg_surface: Color::from_rgb8(49, 51, 53),        // #313335, panel surface
    bg_hover: Color::from_rgb8(65, 69, 71),          // #414547
    bg_selected: Color::from_rgb8(75, 110, 175),     // #4B6EAF, selection blue
    text_primary: Color::from_rgb8(169, 183, 198),   // #A9B7C6, editor fg
    text_secondary: Color::from_rgb8(187, 181, 159), // #BBB59F
    text_muted: Color::from_rgb8(128, 128, 128),     // #808080
    accent: Color::from_rgb8(204, 120, 50),          // #CC7832, keyword orange
    accent_hover: Color::from_rgb8(255, 198, 109),   // #FFC66D
    success: Color::from_rgb8(106, 135, 89),         // #6A8759, string green
    warning: Color::from_rgb8(255, 198, 109),        // #FFC66D
    error: Color::from_rgb8(207, 91, 86),            // #CF5B56
    terminal_bg: Color::from_rgb8(43, 43, 43),
    terminal_fg: Color::from_rgb8(169, 183, 198),
    terminal_cursor: Color::from_rgb8(204, 120, 50),
    border: Color::from_rgb8(81, 81, 81),            // #515151
    border_focus: Color::from_rgb8(204, 120, 50),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical;
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb8(204, 120, 50),
    button_bg_hover: Color::from_rgb8(255, 198, 109),
    button_text: Color::WHITE,
};

/// Islands Dark, JetBrains' New UI Islands variant. Same palette as Darcula
/// but with noticeably lifted surfaces to produce the "floating panel" look
/// (bg is slightly darker, cards are distinctly brighter than the frame).
pub const ISLANDS_DARK: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb8(30, 31, 34),        // #1E1F22, outer frame
    bg_sidebar: Color::from_rgb8(30, 31, 34),        // #1E1F22, same as frame
    bg_surface: Color::from_rgb8(49, 51, 56),        // #313338, raised island
    bg_hover: Color::from_rgb8(60, 62, 66),          // #3C3E42
    bg_selected: Color::from_rgb8(71, 97, 151),      // #476197, softer blue
    text_primary: Color::from_rgb8(223, 225, 229),   // #DFE1E5, crisper text
    text_secondary: Color::from_rgb8(178, 181, 188), // #B2B5BC
    text_muted: Color::from_rgb8(123, 127, 137),     // #7B7F89
    accent: Color::from_rgb8(117, 163, 255),         // #75A3FF, UI blue
    accent_hover: Color::from_rgb8(140, 180, 255),   // #8CB4FF
    success: Color::from_rgb8(98, 174, 108),         // #62AE6C
    warning: Color::from_rgb8(233, 174, 76),         // #E9AE4C
    error: Color::from_rgb8(221, 92, 92),            // #DD5C5C
    terminal_bg: Color::from_rgb8(30, 31, 34),
    terminal_fg: Color::from_rgb8(223, 225, 229),
    terminal_cursor: Color::from_rgb8(117, 163, 255),
    border: Color::from_rgb8(46, 48, 53),            // #2E3035, faint ring
    border_focus: Color::from_rgb8(117, 163, 255),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical;
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb8(117, 163, 255),
    button_bg_hover: Color::from_rgb8(140, 180, 255),
    button_text: Color::WHITE,
};

/// Nord Light, Snow Storm base (snow-white bg, frost-blue accent). Pairs
/// with the dark Nord theme as its light counterpart.
pub const NORD_LIGHT: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb8(236, 239, 244),   // #ECEFF4, nord6
    bg_sidebar: Color::from_rgb8(229, 233, 240),   // #E5E9F0, nord5
    bg_surface: Color::from_rgb8(252, 253, 254),   // near-white card
    bg_hover: Color::from_rgb8(222, 226, 234),     // subtle hover
    bg_selected: Color::from_rgb8(209, 216, 228),
    text_primary: Color::from_rgb8(46, 52, 64),    // #2E3440, nord0
    text_secondary: Color::from_rgb8(59, 66, 82),  // #3B4252, nord1
    text_muted: Color::from_rgb8(100, 111, 130),   // readable mid tone
    accent: Color::from_rgb8(94, 129, 172),        // #5E81AC, nord10 frost
    accent_hover: Color::from_rgb8(129, 161, 193), // #81A1C1, nord9
    success: Color::from_rgb8(163, 190, 140),      // nord14
    warning: Color::from_rgb8(235, 203, 139),      // nord13
    error: Color::from_rgb8(191, 97, 106),         // nord11
    terminal_bg: Color::from_rgb8(252, 253, 254),
    terminal_fg: Color::from_rgb8(46, 52, 64),
    terminal_cursor: Color::from_rgb8(94, 129, 172),
    border: Color::from_rgb8(209, 216, 228),
    border_focus: Color::from_rgb8(94, 129, 172),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical;
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb8(94, 129, 172),
    button_bg_hover: Color::from_rgb8(129, 161, 193),
    button_text: Color::WHITE,
};

/// Solarized Dark, Ethan Schoonover's classic deep-cyan/yellow palette.
/// Mirrors the light variant against base03 (#002B36), with the same blue
/// accent and coherent hue progression as the rest of the Solarized set.
pub const SOLARIZED_DARK: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb8(0, 43, 54),       // #002B36, base03
    bg_sidebar: Color::from_rgb8(7, 54, 66),       // #073642, base02
    bg_surface: Color::from_rgb8(0, 43, 54),       // #002B36
    bg_hover: Color::from_rgb8(7, 54, 66),         // #073642
    bg_selected: Color::from_rgb8(20, 67, 79),     // slight lift over base02
    text_primary: Color::from_rgb8(147, 161, 161), // #93A1A1, base1
    text_secondary: Color::from_rgb8(131, 148, 150), // #839496, base0
    text_muted: Color::from_rgb8(101, 123, 131),   // #657B83, base00
    accent: Color::from_rgb8(38, 139, 210),        // #268BD2, blue
    accent_hover: Color::from_rgb8(42, 161, 152),  // #2AA198, cyan
    success: Color::from_rgb8(133, 153, 0),        // #859900, green
    warning: Color::from_rgb8(181, 137, 0),        // #B58900, yellow
    error: Color::from_rgb8(220, 50, 47),          // #DC322F, red
    terminal_bg: Color::from_rgb8(0, 43, 54),
    terminal_fg: Color::from_rgb8(131, 148, 150),
    terminal_cursor: Color::from_rgb8(131, 148, 150),
    border: Color::from_rgb8(7, 54, 66),
    border_focus: Color::from_rgb8(38, 139, 210),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb8(38, 139, 210),
    button_bg_hover: Color::from_rgb8(42, 161, 152),
    button_text: Color::WHITE,
};

/// Solarized Light, Ethan Schoonover's classic cream/beige palette. The "pardo"
/// light: warm tan background, navy ink, distinctive coherent hue progression.
pub const SOLARIZED_LIGHT: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb8(253, 246, 227),   // #FDF6E3, base3 (cream)
    bg_sidebar: Color::from_rgb8(238, 232, 213),   // #EEE8D5, base2
    bg_surface: Color::from_rgb8(253, 246, 227),   // #FDF6E3
    bg_hover: Color::from_rgb8(238, 232, 213),     // #EEE8D5
    bg_selected: Color::from_rgb8(220, 215, 197),  // slight darken
    // base02 instead of base01 so AA contrast lands above 4.5 on the
    // base2 sidebar, the original base01 sat at 4.39:1 (failed the
    // automated theme contrast test).
    text_primary: Color::from_rgb8(7, 54, 66),     // #073642, base02
    text_secondary: Color::from_rgb8(88, 110, 117), // #586E75, base01
    text_muted: Color::from_rgb8(147, 161, 161),   // #93A1A1, base1
    accent: Color::from_rgb8(38, 139, 210),        // #268BD2, blue
    accent_hover: Color::from_rgb8(42, 161, 152),  // #2AA198, cyan
    success: Color::from_rgb8(133, 153, 0),        // #859900, green
    warning: Color::from_rgb8(181, 137, 0),        // #B58900, yellow
    error: Color::from_rgb8(220, 50, 47),          // #DC322F, red
    terminal_bg: Color::from_rgb8(253, 246, 227),
    terminal_fg: Color::from_rgb8(88, 110, 117),
    terminal_cursor: Color::from_rgb8(38, 139, 210),
    border: Color::from_rgb8(220, 215, 197),
    border_focus: Color::from_rgb8(38, 139, 210),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical;
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb8(38, 139, 210),
    button_bg_hover: Color::from_rgb8(42, 161, 152),
    button_text: Color::WHITE,
};

/// Paper Light, minimal warm white with muted teal. Cleaner alternative to
/// Solarized for users who want light but not tan.
pub const PAPER_LIGHT: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb8(250, 248, 245),   // #FAF8F5, warm white
    bg_sidebar: Color::from_rgb8(243, 240, 235),   // #F3F0EB
    bg_surface: Color::from_rgb8(255, 255, 255),   // pure white panels
    bg_hover: Color::from_rgb8(240, 237, 232),     // #F0EDE8
    bg_selected: Color::from_rgb8(226, 222, 215),  // stronger pick
    text_primary: Color::from_rgb8(45, 55, 72),    // #2D3748
    text_secondary: Color::from_rgb8(74, 85, 104), // #4A5568
    text_muted: Color::from_rgb8(113, 128, 150),   // #718096
    accent: Color::from_rgb8(44, 122, 123),        // #2C7A7B, deep teal
    accent_hover: Color::from_rgb8(56, 178, 172),  // #38B2AC
    success: Color::from_rgb8(56, 161, 105),       // #38A169
    warning: Color::from_rgb8(214, 158, 46),       // #D69E2E
    error: Color::from_rgb8(197, 48, 48),          // #C53030
    terminal_bg: Color::from_rgb8(255, 255, 255),
    terminal_fg: Color::from_rgb8(45, 55, 72),
    terminal_cursor: Color::from_rgb8(44, 122, 123),
    border: Color::from_rgb8(226, 222, 215),
    border_focus: Color::from_rgb8(44, 122, 123),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical;
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb8(44, 122, 123),
    button_bg_hover: Color::from_rgb8(56, 178, 172),
    button_text: Color::WHITE,
};

/// Dracula, Zeno Rocha's classic theme (purple/pink with vivid accents).
/// Distinct from Darcula (JetBrains); both are kept since the look differs.
pub const DRACULA: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb8(40, 42, 54),        // #282A36
    bg_sidebar: Color::from_rgb8(33, 34, 44),        // #21222C
    bg_surface: Color::from_rgb8(68, 71, 90),        // #44475A, "current line"
    bg_hover: Color::from_rgb8(55, 57, 73),
    bg_selected: Color::from_rgb8(98, 114, 164),     // #6272A4, comment blue
    text_primary: Color::from_rgb8(248, 248, 242),   // #F8F8F2, foreground
    text_secondary: Color::from_rgb8(189, 147, 249), // #BD93F9, purple
    text_muted: Color::from_rgb8(139, 148, 180),     // readable comment tone
    accent: Color::from_rgb8(189, 147, 249),         // #BD93F9, Dracula purple
    accent_hover: Color::from_rgb8(210, 170, 255),
    success: Color::from_rgb8(80, 250, 123),         // #50FA7B, green
    warning: Color::from_rgb8(241, 250, 140),        // #F1FA8C, yellow
    error: Color::from_rgb8(255, 85, 85),            // #FF5555, red
    terminal_bg: Color::from_rgb8(40, 42, 54),
    terminal_fg: Color::from_rgb8(248, 248, 242),
    terminal_cursor: Color::from_rgb8(248, 248, 242),
    border: Color::from_rgb8(68, 71, 90),
    border_focus: Color::from_rgb8(189, 147, 249),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical;
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb8(189, 147, 249),
    button_bg_hover: Color::from_rgb8(210, 170, 255),
    button_text: Color::WHITE,
};

/// One Dark, the Atom editor classic (also the base of VS Code's One Dark
/// Pro). Blue function accent, muted gray chrome, green/yellow/red
/// semantics straight from the syntax palette. Button text is dark: white
/// fails contrast on the light #61AFEF accent.
pub const ONE_DARK: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb8(40, 44, 52),        // #282C34, editor bg
    bg_sidebar: Color::from_rgb8(33, 37, 43),        // #21252B, tree view
    bg_surface: Color::from_rgb8(44, 49, 58),        // #2C313A
    bg_hover: Color::from_rgb8(53, 59, 69),          // #353B45
    bg_selected: Color::from_rgb8(62, 68, 81),       // #3E4451, selection
    text_primary: Color::from_rgb8(171, 178, 191),   // #ABB2BF, editor fg
    text_secondary: Color::from_rgb8(140, 148, 162), // #8C94A2
    text_muted: Color::from_rgb8(92, 99, 112),       // #5C6370, comments
    accent: Color::from_rgb8(97, 175, 239),          // #61AFEF, function blue
    accent_hover: Color::from_rgb8(130, 192, 245),   // #82C0F5
    success: Color::from_rgb8(152, 195, 121),        // #98C379, string green
    warning: Color::from_rgb8(229, 192, 123),        // #E5C07B
    error: Color::from_rgb8(224, 108, 117),          // #E06C75
    terminal_bg: Color::from_rgb8(40, 44, 52),
    terminal_fg: Color::from_rgb8(171, 178, 191),
    terminal_cursor: Color::from_rgb8(82, 139, 255), // #528BFF, Atom caret
    border: Color::from_rgb8(62, 68, 81),            // #3E4451
    border_focus: Color::from_rgb8(97, 175, 239),
    button_bg: Color::from_rgb8(97, 175, 239),
    button_bg_hover: Color::from_rgb8(130, 192, 245),
    button_text: Color::from_rgb8(40, 44, 52),       // dark on light blue
};

/// Monokai, Wimer Hazenberg's classic (pink keyword, green string, dark bg).
pub const MONOKAI: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb8(39, 40, 34),        // #272822
    bg_sidebar: Color::from_rgb8(29, 31, 26),        // darker
    bg_surface: Color::from_rgb8(52, 53, 46),        // #34352E
    bg_hover: Color::from_rgb8(62, 63, 56),
    bg_selected: Color::from_rgb8(73, 72, 62),       // #49483E
    text_primary: Color::from_rgb8(248, 248, 242),   // #F8F8F2
    text_secondary: Color::from_rgb8(166, 226, 46),  // #A6E22E, green ident
    text_muted: Color::from_rgb8(117, 113, 94),      // #75715E, comment
    accent: Color::from_rgb8(249, 38, 114),          // #F92672, pink
    accent_hover: Color::from_rgb8(255, 80, 145),
    success: Color::from_rgb8(166, 226, 46),         // #A6E22E
    warning: Color::from_rgb8(230, 219, 116),        // #E6DB74
    error: Color::from_rgb8(249, 38, 114),
    terminal_bg: Color::from_rgb8(39, 40, 34),
    terminal_fg: Color::from_rgb8(248, 248, 242),
    terminal_cursor: Color::from_rgb8(249, 38, 114),
    border: Color::from_rgb8(73, 72, 62),
    border_focus: Color::from_rgb8(249, 38, 114),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical;
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb8(249, 38, 114),
    button_bg_hover: Color::from_rgb8(255, 80, 145),
    button_text: Color::WHITE,
};

/// Hacker Green, near-black background, phosphor-green text. "Matrix" vibe.
pub const HACKER_GREEN: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb8(8, 12, 8),          // near-black with green tint
    bg_sidebar: Color::from_rgb8(3, 6, 3),
    bg_surface: Color::from_rgb8(14, 22, 14),
    bg_hover: Color::from_rgb8(22, 34, 22),
    bg_selected: Color::from_rgb8(30, 50, 30),
    text_primary: Color::from_rgb8(92, 235, 101),    // #5CEB65, primary green
    text_secondary: Color::from_rgb8(76, 200, 85),
    text_muted: Color::from_rgb8(58, 140, 65),
    accent: Color::from_rgb8(92, 235, 101),
    accent_hover: Color::from_rgb8(130, 255, 140),
    success: Color::from_rgb8(130, 255, 140),
    warning: Color::from_rgb8(235, 220, 92),
    error: Color::from_rgb8(235, 92, 92),
    terminal_bg: Color::from_rgb8(4, 6, 4),
    terminal_fg: Color::from_rgb8(92, 235, 101),
    terminal_cursor: Color::from_rgb8(92, 235, 101),
    border: Color::from_rgb8(34, 70, 34),
    border_focus: Color::from_rgb8(92, 235, 101),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical;
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb8(92, 235, 101),
    button_bg_hover: Color::from_rgb8(130, 255, 140),
    button_text: Color::WHITE,
};

pub const NORD: ThemeColors = ThemeColors {
    bg_primary: Color::from_rgb8(46, 52, 64),        // nord0
    bg_sidebar: Color::from_rgb8(59, 66, 82),        // nord1
    bg_surface: Color::from_rgb8(67, 76, 94),        // nord2
    bg_hover: Color::from_rgb8(76, 86, 106),         // nord3
    bg_selected: Color::from_rgb8(94, 105, 128),     // nord3 lifted, distinct from hover
    text_primary: Color::from_rgb8(236, 239, 244),   // nord6, brightest snow
    text_secondary: Color::from_rgb8(216, 222, 233), // nord4, general secondary text
    text_muted: Color::from_rgb8(143, 160, 191),     // mid snow, readable on all bg tiers
    accent: Color::from_rgb8(136, 192, 208),         // nord8
    accent_hover: Color::from_rgb8(163, 209, 222),   // nord8 lifted
    success: Color::from_rgb8(163, 190, 140),        // nord14
    warning: Color::from_rgb8(235, 203, 139),        // nord13
    error: Color::from_rgb8(191, 97, 106),           // nord11
    terminal_bg: Color::from_rgb8(46, 52, 64),
    terminal_fg: Color::from_rgb8(216, 222, 233),
    terminal_cursor: Color::from_rgb8(216, 222, 233),
    border: Color::from_rgb8(94, 105, 128),          // visible against bg_hover
    border_focus: Color::from_rgb8(136, 192, 208),
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical;
    // CTA button surface, defaults mirror `accent` /
    // `accent_hover` so existing renderings stay identical.
    // Override per-theme if white text doesn't read well
    // against this accent.
    button_bg: Color::from_rgb8(136, 192, 208),
    button_bg_hover: Color::from_rgb8(163, 209, 222),
    button_text: Color::WHITE,
};

// ---------------------------------------------------------------------------
// Contrast helpers (WCAG 2.x relative luminance)
// ---------------------------------------------------------------------------

/// WCAG 2.x relative luminance for an sRGB color in [0, 1] components.
/// Used by `contrast_text_for` and the contrast tests; see
/// <https://www.w3.org/TR/WCAG20/#relativeluminancedef>.
fn relative_luminance(c: Color) -> f32 {
    fn channel(v: f32) -> f32 {
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}

/// WCAG contrast ratio between two opaque sRGB colors. Range 1.0 (no
/// contrast) up to 21.0 (white-on-black). AA-compliant body text
/// requires at least 4.5; large/bold text at least 3.0. Drives the
/// theme tests and the `readable_accent_on` validator;
/// `contrast_text_for` deliberately uses a plain luminance threshold
/// instead for visual consistency.
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (lighter, darker) = if la >= lb { (la, lb) } else { (lb, la) };
    (lighter + 0.05) / (darker + 0.05)
}

/// Pick a foreground (white vs near-black) for the given button-like
/// background. Decided by background luminance, not raw WCAG ratio:
/// any non-pale fill reads better with white text in flat UI (the
/// Termius cyan, Darcula orange, OryxisDark teal etc. all sit between
/// L≈0.25 and L≈0.45 and look unambiguously "white text" tints to
/// most users), so we only flip to near-black when the background is
/// genuinely pale, yellow warning chips, paper-light surfaces, etc.
/// 0.62 is the empirical hand-tuned cutoff: above it (warning yellow,
/// pure white) black wins; below it (every accent in every theme we
/// ship) white wins, matching the existing `text_primary` look that
/// shipped before the helper existed.
pub fn contrast_text_for(bg: Color) -> Color {
    const LIGHT_BG_LUMINANCE_CUTOFF: f32 = 0.55;
    if relative_luminance(bg) >= LIGHT_BG_LUMINANCE_CUTOFF {
        Color::from_rgb(0.05, 0.06, 0.07)
    } else {
        Color::WHITE
    }
}

/// True when `bg` is a dark surface (so foreground accents should be
/// darkened to blend in) and false when it's a light/paper surface
/// (accents should be lightened instead). Uses the same WCAG
/// luminance basis as `contrast_text_for`, with a neutral 0.5 split.
pub fn is_dark_surface(bg: Color) -> bool {
    relative_luminance(bg) < 0.5
}

/// Linear blend from `a` toward `b` by `t` in [0, 1], returning an
/// opaque colour (alpha forced to 1.0). Used to wash a surface with a
/// fraction of an accent colour (e.g. the top-bar accent wash).
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.0,
    }
}

/// Minimum WCAG ratio for accent-coloured text over a surface. 4.5:1 is
/// the AA threshold for small text; tab labels render at 12 px.
const MIN_ACCENT_TEXT_CONTRAST: f32 = 4.5;

/// Contrast validator for an accent colour that is about to render as
/// TEXT (or a hairline stroke) on `bg` (issue #79: AlmaLinux's brand
/// black painted the active-tab label invisible on dark themes).
/// Colours that already meet AA small-text contrast (4.5:1) return
/// unchanged, so Ubuntu orange etc. keep their exact brand value; a
/// failing colour is blended toward the readable pole (white over dark
/// surfaces, near-black over light ones) by the SMALLEST amount that
/// reaches the threshold, keeping as much of the brand hue as possible.
/// On surfaces where no colour can reach 4.5:1 (mid-grey) the pole
/// itself comes back, the best available.
pub fn readable_accent_on(accent: Color, bg: Color) -> Color {
    if contrast_ratio(accent, bg) >= MIN_ACCENT_TEXT_CONTRAST {
        return accent;
    }
    // Head toward whichever pole can buy the most contrast on this
    // surface (not the 0.5 luminance split: on a mid-tone background
    // the nearer pole may never reach the threshold at all).
    let dark_pole = Color::from_rgb(0.05, 0.06, 0.07);
    let pole = if contrast_ratio(Color::WHITE, bg) >= contrast_ratio(dark_pole, bg) {
        Color::WHITE
    } else {
        dark_pole
    };
    // The pass/fail predicate is monotone in the blend factor (past the
    // point where the blend crosses the background's luminance the ratio
    // only grows toward the pole), so binary-search the smallest passing
    // mix. 16 rounds resolve t below one 8-bit channel step.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..16 {
        let mid = (lo + hi) / 2.0;
        if contrast_ratio(mix(accent, pole, mid), bg) >= MIN_ACCENT_TEXT_CONTRAST {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    mix(accent, pole, hi)
}

/// Tone an accent colour toward the current surface: darken it on dark
/// themes, lighten it on light themes, by `amount` in [0, 1]. Keeps the
/// colour's alpha. Lets a vivid brand colour wash into a card without
/// glaring against the surface.
pub fn tone_toward_surface(color: Color, bg: Color, amount: f32) -> Color {
    let target = if is_dark_surface(bg) { 0.0 } else { 1.0 };
    Color {
        r: color.r + (target - color.r) * amount,
        g: color.g + (target - color.g) * amount,
        b: color.b + (target - color.b) * amount,
        a: color.a,
    }
}

#[cfg(test)]
#[path = "theme_tests.rs"]
mod tests;
