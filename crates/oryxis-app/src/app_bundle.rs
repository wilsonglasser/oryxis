//! Updating the macOS app: `Oryxis.app` is replaced whole by the one in
//! the published `.dmg`.
//!
//! Whole, because the bundle is what is signed: another executable inside
//! the old one breaks the seal over it, and the code identity the Keychain
//! and the privacy permissions go by with it. Moved into place, never
//! written over, because macOS remembers a file it has validated and kills
//! the process whose file changed underneath.
//!
//! Only `std` here, so `.github/workflows/macos-update.yml` can compile
//! this file alone and run it against a real disk image and `codesign`.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Why the installed app was not replaced. It is still in its place.
#[derive(Debug)]
pub enum ReplaceError {
    /// The folder the app is in cannot be written to: another account's,
    /// or the read-only place macOS runs an app from while it is still on
    /// the disk image or was never moved out of Downloads.
    Locked(io::Error),
    Failed(io::Error),
}

impl From<io::Error> for ReplaceError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => Self::Locked(e),
            _ => Self::Failed(e),
        }
    }
}

/// The `.app` an executable belongs to; `None` for a bare binary.
pub fn enclosing_app(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent().filter(|d| d.ends_with("Contents/MacOS"))?;
    let app = macos.parent()?.parent()?;
    app.extension()?.eq_ignore_ascii_case("app").then(|| app.to_path_buf())
}

/// Copy the app out of the disk image `dmg` into the image's own folder,
/// and delete the image.
pub fn unpack(dmg: &Path) -> Result<PathBuf, String> {
    let dir = dmg.parent().ok_or("the disk image is in no folder")?;
    let volume = dir.join("volume");
    // An attempt that was cut short may have left its image mounted here.
    eject(&volume);
    std::fs::create_dir_all(&volume).map_err(|e| format!("mount folder: {e}"))?;
    let attached = run(Command::new("/usr/bin/hdiutil")
        .args(["attach", "-readonly", "-nobrowse", "-noautoopen", "-mountpoint"])
        .arg(&volume)
        .arg(dmg));
    let app = attached.and_then(|()| copy_app_from(&volume, dir));
    eject(&volume);
    let _ = std::fs::remove_dir(&volume);
    let _ = std::fs::remove_file(dmg);
    app
}

/// Unmount `volume`, by force when something (Spotlight) still reads it.
fn eject(volume: &Path) {
    let detach = |force: &[&str]| {
        run(Command::new("/usr/bin/hdiutil").arg("detach").args(force).arg(volume))
    };
    if volume.is_dir() && detach(&[]).is_err() {
        let _ = detach(&["-force"]);
    }
}

fn copy_app_from(volume: &Path, dir: &Path) -> Result<PathBuf, String> {
    let app = std::fs::read_dir(volume)
        .map_err(|e| format!("read the disk image: {e}"))?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|e| e == "app"))
        .ok_or("the disk image holds no app")?;
    let copy = dir.join(app.file_name().unwrap_or_default());
    // A download that was never installed.
    clear(&copy).map_err(|e| format!("clear the last download: {e}"))?;
    copy_app(&app, &copy).map_err(|e| format!("copy the app: {e}"))?;
    Ok(copy)
}

/// Put the app at `new` where `installed` is, which keeps the name it has
/// there. On an error the old app is in its place and `new` can be tried
/// again.
pub fn replace(new: &Path, installed: &Path) -> Result<(), ReplaceError> {
    let staged = beside(installed, "new");
    let old = beside(installed, "old");
    clear(&staged)?;
    clear(&old)?;
    // Beside the app first, so both steps of the swap are renames.
    match std::fs::rename(new, &staged) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => copy_app(new, &staged)?,
        moved => moved?,
    }
    let swapped = std::fs::rename(installed, &old).and_then(|()| {
        std::fs::rename(&staged, installed).inspect_err(|_| {
            let _ = std::fs::rename(&old, installed);
        })
    });
    if let Err(e) = swapped {
        // A copy across volumes left `new` where it was.
        if new.exists() {
            let _ = clear(&staged);
        } else {
            let _ = std::fs::rename(&staged, new);
        }
        return Err(e.into());
    }
    // This process still runs from the old one; its open files outlive it.
    let _ = clear(&old);
    let _ = clear(new);
    Ok(())
}

/// Start the app that was just put in place, next to this process, which
/// is about to exit. Through LaunchServices, so the new process answers
/// for its own privacy permissions instead of for the app it replaced.
pub fn open(app: &Path) -> Result<(), String> {
    run(Command::new("/usr/bin/open").arg("-n").arg(app))
}

/// `/Applications/.Oryxis.app.old`: hidden, and by its extension no app
/// that Launchpad would list.
fn beside(app: &Path, suffix: &str) -> PathBuf {
    let name = app.file_name().unwrap_or_default().to_string_lossy();
    app.with_file_name(format!(".{name}.{suffix}"))
}

fn clear(dir: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// `cp`, because it takes along the links and the extended attributes a
/// signed bundle may hold.
fn copy_app(from: &Path, to: &Path) -> io::Result<()> {
    run(Command::new("/bin/cp").arg("-pR").arg(from).arg(to)).map_err(io::Error::other)
}

/// Run a system tool; what it says on stderr is the error.
fn run(command: &mut Command) -> Result<(), String> {
    let out = command.output().map_err(|e| format!("{:?}: {e}", command.get_program()))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!("{:?}: {}", command.get_program(), String::from_utf8_lossy(&out.stderr).trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    /// A folder of the test's own, removed with it.
    struct Folder(PathBuf);

    impl Folder {
        fn new(test: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("oryxis-{test}-{}", std::process::id()));
            clear(&dir).unwrap();
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn app(&self, path: &str, version: &str) -> PathBuf {
            let app = self.0.join(path);
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join("Contents/MacOS/oryxis"), version).unwrap();
            app
        }

        fn names(&self, path: &str) -> Vec<String> {
            let entries = std::fs::read_dir(self.0.join(path)).unwrap();
            let mut names: Vec<_> =
                entries.map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = clear(&self.0);
        }
    }

    fn version(app: &Path) -> String {
        std::fs::read_to_string(app.join("Contents/MacOS/oryxis")).unwrap()
    }

    #[test]
    fn the_app_is_the_folder_around_the_executable() {
        let app = |exe: &str| enclosing_app(Path::new(exe));
        assert_eq!(
            app("/Applications/Oryxis.app/Contents/MacOS/oryxis"),
            Some(PathBuf::from("/Applications/Oryxis.app")),
        );
        assert_eq!(app("/usr/local/bin/oryxis"), None);
        assert_eq!(app("/Users/me/oryxis/Contents/MacOS/oryxis"), None);
        assert_eq!(app("oryxis"), None);
    }

    #[test]
    fn the_new_app_takes_the_place_and_name_of_the_old_one() {
        let folder = Folder::new("swap");
        let installed = folder.app("Applications/My Oryxis.app", "1");
        std::fs::write(installed.join("Contents/only-in-1"), "").unwrap();
        let new = folder.app("updates/Oryxis.app", "2");
        // What an update that was cut short left behind.
        folder.app("Applications/.My Oryxis.app.new", "0");
        folder.app("Applications/.My Oryxis.app.old", "0");

        replace(&new, &installed).unwrap();
        assert_eq!(version(&installed), "2");
        assert!(!installed.join("Contents/only-in-1").exists());
        assert_eq!(folder.names("Applications"), ["My Oryxis.app"]);
        assert!(folder.names("updates").is_empty());
    }

    #[test]
    fn a_folder_that_cannot_be_written_keeps_the_app_and_the_download() {
        let folder = Folder::new("locked");
        let installed = folder.app("Applications/Oryxis.app", "1");
        let new = folder.app("updates/Oryxis.app", "2");
        let parent = folder.0.join("Applications");
        let mode = |mode| {
            std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        mode(0o555);
        // Permissions stop nobody who runs as root.
        let root = std::fs::write(parent.join("probe"), "").is_ok();
        let result = replace(&new, &installed);
        mode(0o755);
        if root {
            return;
        }
        assert!(matches!(result, Err(ReplaceError::Locked(_))), "{result:?}");
        assert_eq!((version(&installed), version(&new)), ("1".into(), "2".into()));
        assert_eq!(folder.names("Applications"), ["Oryxis.app"]);
    }

    #[test]
    fn a_swap_that_fails_leaves_the_download_to_try_again() {
        let folder = Folder::new("failed");
        let new = folder.app("updates/Oryxis.app", "2");
        std::fs::create_dir(folder.0.join("Applications")).unwrap();
        let missing = folder.0.join("Applications/Oryxis.app");
        assert!(matches!(replace(&new, &missing), Err(ReplaceError::Failed(_))));
        assert_eq!(version(&new), "2");
        assert!(folder.names("Applications").is_empty());
    }

    /// The whole update on a real Mac: a signed app in a disk image, packed
    /// as the workflows pack it, over a running one.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_running_app_is_replaced_by_the_signed_one_in_the_disk_image() {
        let sh = |script: &str, dir: &Path| {
            let out = Command::new("/bin/sh").args(["-euc", script]).current_dir(dir).output();
            let out = out.unwrap();
            assert!(out.status.success(), "{script}\n{}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        // Leaves its version beside the app when it starts, then stays up.
        let build = "
            mkdir -p Oryxis.app/Contents/MacOS Oryxis.app/Contents/Resources
            echo icon > Oryxis.app/Contents/Resources/Oryxis.icns
            cat > main.c <<C
            #include <libgen.h>
            #include <mach-o/dyld.h>
            #include <stdio.h>
            #include <unistd.h>
            int main(void) {
                char path[4096]; unsigned size = sizeof path;
                _NSGetExecutablePath(path, &size);
                chdir(dirname(path));
                FILE *f = fopen(\"../../../started\", \"w\");
                fprintf(f, \"%d\", VERSION); fclose(f);
                sleep(20);
            }
C
            cc -DVERSION=$V -o Oryxis.app/Contents/MacOS/oryxis main.c
            plutil -create xml1 Oryxis.app/Contents/Info.plist
            plutil -insert CFBundleIdentifier -string app.oryxis.update-test Oryxis.app/Contents/Info.plist
            plutil -insert CFBundleExecutable -string oryxis Oryxis.app/Contents/Info.plist
            plutil -insert CFBundlePackageType -string APPL Oryxis.app/Contents/Info.plist
            plutil -insert CFBundleShortVersionString -string $V Oryxis.app/Contents/Info.plist
            codesign --force --deep --sign - Oryxis.app";
        let folder = Folder::new("real");
        for dir in ["Applications", "build", "updates"] {
            std::fs::create_dir(folder.0.join(dir)).unwrap();
        }
        let applications = folder.0.join("Applications");
        let installed = applications.join("Oryxis.app");
        sh(&format!("V=1{build}\nrm main.c"), &applications);
        sh(
            &format!(
                "V=2{build}\nrm main.c\nln -s /Applications Applications\n\
                 hdiutil create -volname Oryxis -srcfolder . -ov -format UDZO ../updates/Oryxis.dmg"
            ),
            &folder.0.join("build"),
        );
        let mut running = Command::new(installed.join("Contents/MacOS/oryxis")).spawn().unwrap();

        let new = unpack(&folder.0.join("updates/Oryxis.dmg")).unwrap();
        assert_eq!(folder.names("updates"), ["Oryxis.app"], "the image is gone and ejected");
        replace(&new, &installed).unwrap();
        assert!(running.try_wait().unwrap().is_none(), "the old process was killed");
        sh("codesign --verify --deep --strict Oryxis.app", &applications);
        let _ = std::fs::remove_file(applications.join("started"));
        assert_eq!(folder.names("Applications"), ["Oryxis.app"]);
        assert!(folder.names("updates").is_empty());

        open(&installed).unwrap();
        let started = (0..50).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(200));
            std::fs::read_to_string(applications.join("started")).ok().filter(|v| !v.is_empty())
        });
        running.kill().unwrap();
        running.wait().unwrap();
        let _ = Command::new("/usr/bin/pkill").arg("-f").arg(&installed).status();
        assert_eq!(started.as_deref(), Some("2"));
    }
}
