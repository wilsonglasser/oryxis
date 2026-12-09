//! A folder of this machine as a drive of the desktop ([MS-RDPEFS]),
//! served by IronRDP's native backends: beneath the folder only, links
//! never followed out of it (the Unix backend opens every component
//! without following links; the Windows one opens the root without
//! following reparse points).

use crate::SharedFolder;

/// The drive channel announcing `folder`, or why it cannot be shared.
pub(crate) fn channel(folder: &SharedFolder, client_name: &str) -> Result<ironrdp_rdpdr::Rdpdr, String> {
    let meta = std::fs::metadata(&folder.path).map_err(|e| format!("{}: {e}", folder.path.display()))?;
    if !meta.is_dir() {
        return Err(format!("{}: not a folder", folder.path.display()));
    }
    let name = drive_name(&folder.name);
    let product = factory(folder, &name)?.build_rdpdr_backend().map_err(|e| e.to_string())?;
    let (backend, drives) = product.into_parts();
    let drives = drives.into_iter().map(ironrdp_rdpdr::backend::RdpdrDrive::into_parts).collect();
    Ok(ironrdp_rdpdr::Rdpdr::new(backend, client_name.to_owned()).with_drives(Some(drives)))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn factory(folder: &SharedFolder, name: &str) -> Result<Box<dyn ironrdp_rdpdr::backend::RdpdrBackendFactory>, String> {
    let base = folder.path.to_str().ok_or_else(|| format!("{}: not a UTF-8 path", folder.path.display()))?;
    Ok(Box::new(
        ironrdp_rdpdr_native::backend::NixRdpdrBackendFactory::new(base.to_owned()).with_drive(1, name.to_owned()),
    ))
}

#[cfg(windows)]
fn factory(folder: &SharedFolder, name: &str) -> Result<Box<dyn ironrdp_rdpdr::backend::RdpdrBackendFactory>, String> {
    let drive = ironrdp_rdpdr_native::RedirectedDrive::new(
        ironrdp_rdpdr_native::FIRST_NAMED_DRIVE_DEVICE_ID,
        name,
        &folder.path,
        false,
    )
    .map_err(|e| format!("{}: {e}", folder.path.display()))?;
    Ok(Box::new(ironrdp_rdpdr_native::WindowsRdpdrBackendFactory::new(drive)))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn factory(_folder: &SharedFolder, _name: &str) -> Result<Box<dyn ironrdp_rdpdr::backend::RdpdrBackendFactory>, String> {
    Err("sharing a folder is not supported on this system".to_owned())
}

/// The name the desktop shows: the folder's own, without what a drive
/// name cannot hold (a NUL, a path separator, a drive-letter shape the
/// Windows backend would read as a whole volume), never empty.
fn drive_name(wanted: &str) -> String {
    let cleaned: String = wanted
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':'))
        .collect::<String>()
        .trim()
        .chars()
        .take(64)
        .collect();
    if cleaned.is_empty() || cleaned.chars().count() == 1 { format!("Oryxis {cleaned}").trim().to_owned() } else { cleaned }
}

#[cfg(test)]
mod tests {
    use super::drive_name;

    #[test]
    fn a_folder_becomes_a_drive_channel_and_anything_else_says_why() {
        let dir = std::env::temp_dir().join(format!("oryxis-drive-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let folder = crate::SharedFolder { path: dir.clone(), name: "Share".into() };
        super::channel(&folder, "oryxis").expect("a folder is shared");
        let file = dir.join("not-a-folder");
        std::fs::write(&file, b"x").unwrap();
        let problem = super::channel(&crate::SharedFolder { path: file, name: "x".into() }, "oryxis").unwrap_err();
        assert!(problem.ends_with("not a folder"), "{problem}");
        let gone = super::channel(&crate::SharedFolder { path: dir.join("gone"), name: "x".into() }, "oryxis")
            .unwrap_err();
        assert!(gone.contains("gone"), "{gone}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_drive_name_is_the_folders_own_and_never_a_letter() {
        assert_eq!(drive_name("Downloads"), "Downloads");
        assert_eq!(drive_name("a/b\\c:"), "abc");
        assert_eq!(drive_name("C"), "Oryxis C");
        assert_eq!(drive_name(""), "Oryxis");
        assert_eq!(drive_name("x\0y"), "xy");
    }
}
