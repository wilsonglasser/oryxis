//! Guards Cargo.lock resolution invariants that cargo cannot express.
//!
//! `gpu-allocator 0.28` accepts `windows >=0.58,<=0.62`, a range that
//! spans semver-incompatible majors, so a full re-resolution is free
//! to unify it onto any other `windows` major the lock happens to
//! carry (0.61 came in through notify-rust's Windows backend until
//! that moved to 0.62). wgpu-hal 30 compiles its DX12 suballocator
//! against `windows 0.62` types, so that unification breaks the
//! Windows build (ID3D12Device / D3D12_RESOURCE_DESC mismatches),
//! and only on Windows, which local Linux gates never see. It has
//! happened twice (fixed in 155a572, regressed by a lock refresh on
//! 2026-07-10); this test makes the third time a red test run
//! instead of a broken nightly.
//!
//! Reading the resolved version is two cases, and missing the second
//! one silently broke this guard once already: Cargo puts a version on
//! a dependency line ONLY when the package name is ambiguous. While the
//! lock carried several `windows` majors the edge read
//! `windows 0.62.2`; once the family was unified to one version the
//! same edge became a bare `windows`, the `starts_with("windows ")`
//! lookup found nothing, and the test failed claiming gpu-allocator had
//! no `windows` dependency at all. Both spellings mean the same thing
//! and both have to resolve.
//!
//! The second invariant is the `windows-sys` line. The lock carries
//! several and only the newest is compiled into a release build: each
//! older one is held by a package that asks for it exactly and is never
//! compiled for Windows (see `PINNED_TO_OLD_WINDOWS_SYS`).
//! Many other packages accept a range that spans both (`errno` and
//! `rustix` take `>=0.52, <0.62`), so for them the lock's edge is a
//! preference and nothing more, and any pass of the resolver, a
//! `cargo update -p <anything>` included, is free to move them onto the
//! older line. Every gate stays green when that happens; the Windows
//! build just compiles `windows-sys` twice from then on.

use std::path::Path;

/// Returns the dependency lines of `package`'s block in Cargo.lock.
fn lock_dependencies(lock: &str, package: &str) -> Vec<String> {
    let header = format!("name = \"{package}\"");
    let mut in_block = false;
    let mut deps = Vec::new();
    for line in lock.lines() {
        if line.starts_with("name = ") {
            in_block = line.trim() == header;
            continue;
        }
        if in_block {
            if line.starts_with("[[package]]") {
                break;
            }
            let line = line.trim();
            if let Some(dep) = line.strip_prefix('"').and_then(|l| l.strip_suffix("\",")) {
                deps.push(dep.to_owned());
            }
        }
    }
    deps
}

#[test]
fn gpu_allocator_binds_windows_062() {
    let lock_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    let lock = std::fs::read_to_string(&lock_path).expect("read workspace Cargo.lock");

    let deps = lock_dependencies(&lock, "gpu-allocator");
    assert!(
        !deps.is_empty(),
        "gpu-allocator not found in Cargo.lock; if it left the graph, delete this test"
    );

    let windows_dep = deps
        .iter()
        .find(|d| d == &"windows" || d.starts_with("windows "))
        .expect("gpu-allocator should depend on the `windows` crate");

    // Cargo writes the version into a dependency line ONLY when the name
    // is ambiguous. Since the family was unified to a single version the
    // edge reads as a bare `windows`, so the version has to be read from
    // the package blocks instead: with exactly one of them, whatever it
    // says is what every dependant resolved onto.
    let resolved = match windows_dep.strip_prefix("windows ") {
        Some(version) => version.to_owned(),
        None => {
            let versions = package_versions(&lock, "windows");
            assert_eq!(
                versions.len(),
                1,
                "gpu-allocator's `windows` edge carries no version, which \
                 only happens when the name is unambiguous, yet Cargo.lock \
                 holds {} of them: {versions:?}",
                versions.len()
            );
            versions.into_iter().next().expect("length checked")
        }
    };
    assert!(
        resolved.starts_with("0.62"),
        "gpu-allocator resolved onto windows {resolved} instead of 0.62; \
         this breaks the Windows DX12 build against wgpu-hal 30. Find the \
         package that brought the other major into Cargo.lock and re-pin \
         the edge before pushing."
    );
}

/// Every version of `package` that has a block in Cargo.lock.
fn package_versions(lock: &str, package: &str) -> Vec<String> {
    let header = format!("name = \"{package}\"");
    let mut versions = Vec::new();
    let mut in_block = false;
    for line in lock.lines() {
        let line = line.trim();
        if line.starts_with("name = ") {
            in_block = line == header;
            continue;
        }
        if in_block && let Some(rest) = line.strip_prefix("version = \"") {
            if let Some(version) = rest.strip_suffix('"') {
                versions.push(version.to_owned());
            }
            in_block = false;
        }
    }
    versions
}

/// Packages that ask for the older `windows-sys` line by an exact
/// requirement, so no resolution can move them, and that never put it
/// in a build of the app:
///
/// - `ring` wants `0.52` on aarch64 Windows only, and nothing compiles
///   it: the workspace is on aws-lc-rs, tests included. It stays in the
///   lock through quinn-proto's wasm-only dependency.
///
/// - `jni` 0.21 wants `0.45` (its own Windows target), and only cpal's
///   ANDROID build depends on it (the embedded remote desktop's audio):
///   no Windows build of the app has it in the graph.
///
/// Before adding a name here, check that it is the same case:
/// `cargo tree --target x86_64-pc-windows-msvc -i windows-sys@<old>`
/// has to stay empty, and the same for aarch64.
const PINNED_TO_OLD_WINDOWS_SYS: &[&str] = &["ring", "jni"];

#[test]
fn windows_sys_edges_stay_on_the_newest_line() {
    let lock_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    let lock = std::fs::read_to_string(&lock_path).expect("read workspace Cargo.lock");

    let versions = package_versions(&lock, "windows-sys");
    assert!(
        !versions.is_empty(),
        "windows-sys not found in Cargo.lock; if it left the graph, delete this test"
    );
    // With a single version in the lock every edge is a bare
    // `windows-sys` and there is nothing to drift onto.
    let newest = versions
        .iter()
        .max_by_key(|v| version_key(v))
        .expect("checked non-empty");

    let strays: Vec<String> = lock_packages(&lock)
        .into_iter()
        .filter(|package| !PINNED_TO_OLD_WINDOWS_SYS.contains(&package.name.as_str()))
        .flat_map(|package| {
            let LockPackage { name, version, deps } = package;
            deps.into_iter()
                .filter_map(move |dep| {
                    let resolved = dep.strip_prefix("windows-sys ")?;
                    (resolved != newest).then(|| format!("{name} {version} -> windows-sys {resolved}"))
                })
        })
        .collect();

    assert!(
        strays.is_empty(),
        "these packages resolved onto an older windows-sys than {newest}, \
         which makes the Windows build compile it twice: {strays:#?}. A \
         resolver pass re-decided edges the change never asked about \
         (`cargo update -p` does that). Restore Cargo.lock and make the \
         change by editing the lock by hand (a fork is re-pinned by \
         rewriting its revision), then validate with `--locked`."
    );
}

/// The oldest `tokio` the lock may carry. 1.54.0 was yanked for
/// RUSTSEC-2026-0384 (CVE-2026-115567): `Interval::poll_tick` on the
/// multi-thread runtime races the time driver and frees a timer entry
/// the driver still fires, a use-after-free in safe Rust that upstream
/// reproduced as panics and heap corruption. The app runs on iced's
/// multi-thread runtime and polls `Interval`s on paths a user reaches
/// (the sync snapshot ticker, the SFTP drop progress tick, the relay),
/// so that version is a crash shipped. A yanked version already in the
/// lock still builds under `--locked`, so no other gate sees it: this
/// one does. Raise the floor, never lower it.
const TOKIO_FLOOR: &str = "1.54.1";

#[test]
fn tokio_stays_at_or_above_the_advisory_floor() {
    let lock_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    let lock = std::fs::read_to_string(&lock_path).expect("read workspace Cargo.lock");

    let versions = package_versions(&lock, "tokio");
    assert!(!versions.is_empty(), "tokio not found in Cargo.lock; if it left the graph, delete this test");
    let floor = version_key(TOKIO_FLOOR);
    let below: Vec<&String> = versions.iter().filter(|v| version_key(v) < floor).collect();
    assert!(
        below.is_empty(),
        "Cargo.lock carries tokio {below:?}, below {TOKIO_FLOOR} (RUSTSEC-2026-0384: a \
         use-after-free in tokio::time::Interval; 1.54.0 is yanked). Rewrite the tokio \
         block's version and checksum by hand to a release at or above the floor and \
         validate with `--locked`."
    );
}

/// Advisory floors of the RustCrypto arithmetic under the vault's RSA
/// signing (`rsa` -> `crypto-bigint`) and the FIDO2 curves (`p256` ->
/// `elliptic-curve` -> `crypto-bigint`): (crate, release line the floor
/// governs, oldest allowed, why). Both advisories are timing side
/// channels in operations meant to be constant-time on secret integers.
/// A vulnerable version already in the lock still builds under
/// `--locked`, so no other gate sees it. Raise a floor, never lower it.
const CRYPTO_FLOORS: &[(&str, &str, &str, &str)] = &[
    // RUSTSEC-2026-0387: secret-dependent branches in subtraction,
    // division, Montgomery multiplication, `BoxedMontyForm::invert`.
    // Patched in 0.7.6; 0.7.6 to 0.7.8 are yanked, so the floor is the
    // first release that is neither.
    ("crypto-bigint", "0.7.", "0.7.9", "RUSTSEC-2026-0387"),
    // RUSTSEC-2026-0385: branching mask generation in `ctutils::Choice`.
    ("ctutils", "0.4.", "0.4.4", "RUSTSEC-2026-0385"),
];

#[test]
fn crypto_arithmetic_stays_at_or_above_the_advisory_floors() {
    let lock_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    let lock = std::fs::read_to_string(&lock_path).expect("read workspace Cargo.lock");

    for (name, line, floor, advisory) in CRYPTO_FLOORS {
        let floor_key = version_key(floor);
        let below: Vec<String> = package_versions(&lock, name)
            .into_iter()
            .filter(|v| v.starts_with(line) && version_key(v) < floor_key)
            .collect();
        assert!(
            below.is_empty(),
            "Cargo.lock carries {name} {below:?}, below {floor} ({advisory}). Rewrite the \
             {name} block's version and checksum by hand to a release at or above the \
             floor and validate with `--locked`."
        );
    }
}

/// One `[[package]]` block of Cargo.lock.
struct LockPackage {
    name: String,
    version: String,
    deps: Vec<String>,
}

/// Every package block in Cargo.lock, with its dependency lines.
fn lock_packages(lock: &str) -> Vec<LockPackage> {
    let mut packages: Vec<LockPackage> = Vec::new();
    for line in lock.lines() {
        let line = line.trim();
        if line == "[[package]]" {
            packages.push(LockPackage {
                name: String::new(),
                version: String::new(),
                deps: Vec::new(),
            });
            continue;
        }
        let Some(package) = packages.last_mut() else {
            continue;
        };
        if let Some(name) = quoted_value(line, "name = ") {
            package.name = name.to_owned();
        } else if let Some(version) = quoted_value(line, "version = ") {
            package.version = version.to_owned();
        } else if let Some(dep) = line.strip_prefix('"').and_then(|l| l.strip_suffix("\",")) {
            package.deps.push(dep.to_owned());
        }
    }
    packages
}

/// The text between the quotes of a `key = "value"` line.
fn quoted_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.strip_prefix(key)?.strip_prefix('"')?.strip_suffix('"')
}

/// A version's numeric components, for ordering `0.9.0` below `0.61.2`.
fn version_key(version: &str) -> Vec<u64> {
    version
        .split(['.', '-', '+'])
        .map_while(|part| part.parse().ok())
        .collect()
}
