//! What happens when the renderer panics: the app comes back on a safer
//! backend, by itself.
//!
//! Some GPU/driver stacks (VMs, old drivers, software Vulkan) expose an
//! adapter whose shader capabilities don't match what iced_wgpu requires
//! (e.g. `SHADER_FLOAT16_IN_FLOAT32`), so wgpu panics during shader
//! validation *after* the device is created, which is past the point where
//! iced would fall back to its vello-cpu software renderer. The hook here
//! catches that panic, escalates the renderer ([`action`]) and re-execs.
//!
//! The safer backend is slower, the software one by far, so it is kept no
//! longer than it has a reason to be ([`keeps`], [`still_applies`]):
//!
//! - A renderer that dies while starting would die on every launch: the
//!   safer one is remembered, for this build only. An update may have fixed
//!   it, so the next build tries the chosen renderer again.
//! - One that dies later has worked on this machine (a driver updated under
//!   the app, a GPU reset): the relaunch is safer, the next start is not.
//!
//! It is remembered beside the user's choice (`renderer_backend`), never in
//! its place, and the relaunched window says what happened.

use std::ffi::OsString;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Device setting with the backend a crash left us on, as
/// `<backend>@<build>`.
const KEY: &str = "renderer_fallback";

/// Set for the process a crash relaunches; counts the relaunches in a row.
const RETRY_ENV: &str = "ORYXIS_RENDER_RETRY";

/// A renderer that lived this long can draw on this machine.
const STARTING: Duration = Duration::from_secs(30);

static STARTED: OnceLock<Instant> = OnceLock::new();

/// This build, as a kept fallback names it. The commit is in it because
/// nightlies share a version.
fn build() -> String {
    format!("{}-{}", env!("CARGO_PKG_VERSION"), env!("ORYXIS_GIT_SHA"))
}

/// Whether the next cold start has to skip the renderer that just died.
fn keeps(uptime: Duration) -> bool {
    uptime < STARTING
}

/// The backend in a stored `<backend>@<build>`, when `build` wrote it.
fn still_applies(stored: &str, build: &str) -> Option<String> {
    let (backend, by) = stored.split_once('@')?;
    (by == build && matches!(backend, "opengl" | "software")).then(|| backend.to_string())
}

/// The backend a crash of this build left us on, if any.
pub fn kept() -> Option<String> {
    let stored = oryxis_vault::device::installed()?.get(KEY)?;
    still_applies(&stored, &build())
}

/// Forget the kept backend: the user picked a renderer.
pub fn forget() {
    if let Some(device) = oryxis_vault::device::installed()
        && let Err(e) = device.delete_with_prefix(KEY)
    {
        tracing::warn!("renderer fallback not forgotten: {e}");
    }
}

/// Whether this process is the relaunch after a renderer crash.
pub fn relaunched() -> bool {
    std::env::var_os(RETRY_ENV).is_some()
}

/// Decide how to recover from a panic, given the retry count, the panic text
/// (message + source file), and which backend is currently forced. Returns the
/// `(renderer_backend setting, env key, env value)` to relaunch with, or `None`
/// to let the process crash. Pure so it can be unit-tested without a GPU.
///
/// Ladder: auto -> GL -> software. `retry >= 2` and "already on software" both
/// stop, so a genuinely unrenderable setup can't loop forever.
fn action(
    retry: u32,
    panic_text: &str,
    on_gl: bool,
    on_software: bool,
) -> Option<(&'static str, &'static str, &'static str)> {
    // Hard loop guard.
    if retry >= 2 {
        return None;
    }
    // Only act on renderer-related panics.
    const RENDERER_MARKERS: &[&str] = &[
        "wgpu",
        "naga",
        "create_shader",
        "Validation Error",
        "surface",
        "Surface",
        "adapter",
        "Backends",
        "iced_wgpu",
    ];
    if !RENDERER_MARKERS.iter().any(|k| panic_text.contains(k)) {
        return None;
    }
    if on_software {
        None // already on the software renderer, nothing safer to try
    } else if on_gl {
        Some(("software", "ICED_BACKEND", crate::renderer_probe::SOFTWARE_BACKEND))
    } else {
        Some(("opengl", "WGPU_BACKEND", "gl"))
    }
}

/// The variables that pick a renderer.
const BACKEND_ENVS: [&str; 2] = ["ICED_BACKEND", "WGPU_BACKEND"];

/// The ones this process set for itself, with what the environment said
/// before (`None`: nothing).
static FORCED: Mutex<Vec<(&'static str, Option<OsString>)>> = Mutex::new(Vec::new());

/// Pick a renderer for this process, and remember that it was us and not
/// the environment, for [`release_env`].
///
/// # Safety
///
/// Same as [`std::env::set_var`]: before any other thread exists.
pub unsafe fn force_env(key: &'static str, value: &str) {
    if let Ok(mut forced) = FORCED.lock()
        && forced.iter().all(|(k, _)| *k != key)
    {
        forced.push((key, std::env::var_os(key)));
    }
    unsafe { std::env::set_var(key, value) };
}

/// Whether the environment picks the renderer, by the variable only iced
/// programs read.
pub fn picked_by_env() -> bool {
    std::env::var_os("ICED_BACKEND").is_some()
}

/// Take back what the environment says about the renderer, for a pick that
/// wins over it. Remembered for [`release_env`], like [`force_env`].
///
/// # Safety
///
/// Same as [`std::env::remove_var`]: before any other thread exists.
pub unsafe fn clear_env() {
    for key in BACKEND_ENVS {
        let Some(value) = std::env::var_os(key) else {
            continue;
        };
        if let Ok(mut forced) = FORCED.lock()
            && forced.iter().all(|(k, _)| *k != key)
        {
            forced.push((key, Some(value)));
        }
        unsafe { std::env::remove_var(key) };
    }
}

/// Hand a relaunch the environment without the renderer this process runs
/// on. The child reads the setting by itself; inheriting our variable would
/// win over it, and a switch from Software to Automatic would restart into
/// Software.
pub fn release_env(command: &mut Command) {
    let forced = FORCED.lock().map(|f| f.clone()).unwrap_or_default();
    release(command, &forced, relaunched());
}

fn release(command: &mut Command, forced: &[(&'static str, Option<OsString>)], relaunched: bool) {
    // After a crash the variables came from the process that crashed.
    if relaunched {
        for key in BACKEND_ENVS {
            command.env_remove(key);
        }
        command.env_remove(RETRY_ENV);
        return;
    }
    for (key, before) in forced {
        match before {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
}

/// Install the panic hook (see the module docs). Call it at process start:
/// how long the renderer lived is counted from here.
pub fn install_hook() {
    let _ = STARTED.set(Instant::now());
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Surface the panic first (stderr / logs), then try to heal.
        prev(info);

        // The renderer lives on the main thread. A panic elsewhere leaves
        // the window running, so a relaunch would be a second one; and the
        // markers match more than renderers (the RDP decoder has a
        // `surface.rs` of its own).
        if std::thread::current().name() != Some("main") {
            return;
        }

        let retry: u32 = std::env::var(RETRY_ENV)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let file = info
            .location()
            .map(|l| l.file().to_string())
            .unwrap_or_default();
        let panic_text = format!("{msg} {file}");
        let on_software = std::env::var("ICED_BACKEND").ok().as_deref()
            == Some(crate::renderer_probe::SOFTWARE_BACKEND);
        let on_gl = std::env::var("WGPU_BACKEND").ok().as_deref() == Some("gl");

        let Some((setting, env_key, env_val)) =
            action(retry, &panic_text, on_gl, on_software)
        else {
            return;
        };

        // Kept so the next cold launch skips the crash, then relaunch with
        // the safer backend forced directly (works even if the write failed).
        // A device setting: written straight to the device store, no
        // vault open inside a panic hook.
        let uptime = STARTED.get().map_or(Duration::ZERO, Instant::elapsed);
        if keeps(uptime)
            && let Some(device) = oryxis_vault::device::installed()
        {
            let _ = device.set(KEY, &format!("{setting}@{}", build()));
        }
        let _ = Command::new(&exe)
            .args(&args)
            .env(env_key, env_val)
            .env(RETRY_ENV, (retry + 1).to_string())
            .spawn();
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_non_renderer_panics() {
        // A normal panic (no renderer marker) must not relaunch anything.
        assert_eq!(
            action(0, "index out of bounds: the len is 3 at app.rs", false, false),
            None
        );
    }

    #[test]
    fn auto_escalates_to_gl() {
        // The real-world float16 crash text, on the default (auto) backend.
        let text = "wgpu error: Validation Error in Device::create_shader_module wgpu_core.rs";
        assert_eq!(
            action(0, text, false, false),
            Some(("opengl", "WGPU_BACKEND", "gl"))
        );
    }

    #[test]
    fn gl_escalates_to_software() {
        assert_eq!(
            action(1, "wgpu_core surface error", true, false),
            Some(("software", "ICED_BACKEND", crate::renderer_probe::SOFTWARE_BACKEND))
        );
    }

    #[test]
    fn software_is_the_end_of_the_ladder() {
        assert_eq!(
            action(1, "wgpu Validation Error", false, true),
            None
        );
    }

    #[test]
    fn retry_cap_stops_the_loop() {
        assert_eq!(
            action(2, "wgpu Validation Error", false, false),
            None
        );
    }

    #[test]
    fn detects_each_renderer_marker() {
        for marker in [
            "wgpu",
            "naga",
            "create_shader",
            "Validation Error",
            "iced_wgpu",
            "Surface",
            "adapter",
            "Backends",
        ] {
            let text = format!("thread 'main' panicked: {marker}");
            assert!(
                action(0, &text, false, false).is_some(),
                "marker {marker:?} should be detected as a renderer panic"
            );
        }
    }

    #[test]
    fn only_a_renderer_that_died_starting_is_skipped_next_time() {
        assert!(keeps(Duration::from_secs(2)));
        assert!(!keeps(Duration::from_secs(3600)));
    }

    #[test]
    fn a_kept_fallback_ends_with_the_build_that_wrote_it() {
        assert_eq!(still_applies("software@0.24.1-abc", "0.24.1-abc").as_deref(), Some("software"));
        // A new version, and a nightly of the same version.
        assert_eq!(still_applies("software@0.24.1-abc", "0.25.0-def"), None);
        assert_eq!(still_applies("opengl@0.24.1-abc", "0.24.1-def"), None);
        assert_eq!(still_applies("software", "0.24.1-abc"), None);
        assert_eq!(still_applies("vulkan@0.24.1-abc", "0.24.1-abc"), None);
    }

    /// What `release` changes in the child's environment.
    fn released(
        forced: &[(&'static str, Option<OsString>)],
        relaunched: bool,
    ) -> Vec<(String, Option<String>)> {
        let mut command = Command::new("oryxis");
        release(&mut command, forced, relaunched);
        let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
        command.get_envs().map(|(k, v)| (text(k), v.map(text))).collect()
    }

    #[test]
    fn a_restart_does_not_inherit_the_renderer_we_forced() {
        assert_eq!(
            released(&[("ICED_BACKEND", None)], false),
            [("ICED_BACKEND".to_string(), None)]
        );
        // The user's own override comes back as it was.
        assert_eq!(
            released(&[("ICED_BACKEND", Some("wgpu".into()))], false),
            [("ICED_BACKEND".to_string(), Some("wgpu".to_string()))]
        );
        // And one we never touched is left alone.
        assert!(released(&[], false).is_empty());
    }

    #[test]
    fn a_restart_after_a_crash_drops_what_the_crash_forced() {
        let changed = released(&[], true);
        for key in ["ICED_BACKEND", "WGPU_BACKEND", RETRY_ENV] {
            assert!(changed.contains(&(key.to_string(), None)), "{key}");
        }
    }
}
