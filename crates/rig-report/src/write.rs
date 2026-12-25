//! How files are written: never through a link, never onto a device or anything else that is not a
//! plain file. The results folder is shared, so a name in it may be a trap.
use crate::{export, safe_host, Format};
use rig_core::Snapshot;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

fn refused(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("not written: {why}"))
}

/// A raw drive or another device, told from the text alone, so that nothing gets opened.
pub fn is_device_path(path: &Path) -> bool {
    if cfg!(unix) && path.starts_with("/dev") && !path.starts_with("/dev/shm") {
        return true;
    }
    let p = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    match p.strip_prefix("//?/") {
        // `\\?\C:\…` and `\\?\UNC\…` are ordinary paths written long; anything else is a device.
        Some(rest) => !(rest.starts_with("unc/") || rest.get(1..3) == Some(":/")),
        None => p.starts_with("//./"),
    }
}

fn check_device(path: &Path) -> io::Result<()> {
    if is_device_path(path) {
        return Err(refused("it is a device"));
    }
    Ok(())
}

fn no_follow(options: &mut OpenOptions) {
    // O_NONBLOCK: a pipe put in the way must not hang the open.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(options, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(options, 0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
}

/// Opens a plain file the way `options` say. They must not truncate: that would happen before the
/// checks.
pub fn open_file(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    const NOT_PLAIN: &str = "it is a link, folder or device, not a plain file";
    check_device(path)?;
    // Before opening: opening a device or a pipe can already act on it.
    if path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
        return Err(refused(NOT_PLAIN));
    }
    no_follow(options);
    let file = options.open(path)?;
    // And what was really opened: the name may have changed in between.
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(refused(NOT_PLAIN));
    }
    // ponytail: hard links are seen on Unix only; Windows needs GetFileInformationByHandle.
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&meta) > 1 {
        return Err(refused("the file has other names (hard links)"));
    }
    Ok(file)
}

/// Replaces what is in `path`, or creates it. Needs no right to read or rename, so it works on a
/// share where a computer may only create and change its own file.
pub fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = open_file(
        path,
        OpenOptions::new().write(true).create(true).truncate(false),
    )?;
    file.set_len(0)?;
    file.write_all(bytes)
}

/// For names that carry a time: never over something that is there. Needs only the right to create.
pub fn create_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    check_device(path)?;
    let mut options = OpenOptions::new();
    no_follow(options.write(true).create_new(true));
    options.open(path)?.write_all(bytes)
}

/// Writes `DIR/live/<HOST>.json`, the current readings of one computer. `live` must be a folder
/// itself: a link there would send the write somewhere else.
pub fn write_live(dir: &Path, s: &Snapshot) -> Result<PathBuf, String> {
    let live = dir.join("live");
    let name = format!("{}.json", safe_host(&s.host));
    let path = live.join(&name);
    let write = || -> io::Result<()> {
        std::fs::create_dir_all(&live)?;
        if !live.symlink_metadata()?.is_dir() {
            return Err(refused("the live folder is a link"));
        }
        // Linux: hold on to the folder, so it cannot be swapped for a link after the check.
        // ponytail: elsewhere that swap is a race, open to whoever may rename folders in `dir`.
        #[cfg(target_os = "linux")]
        let folder = {
            use std::os::unix::fs::OpenOptionsExt;
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(&live)?
        };
        #[cfg(target_os = "linux")]
        let target = {
            use std::os::fd::AsRawFd;
            PathBuf::from(format!("/proc/self/fd/{}/{name}", folder.as_raw_fd()))
        };
        #[cfg(not(target_os = "linux"))]
        let target = path.clone();
        write_file(&target, export(s, Format::Json).as_bytes())
    };
    write().map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}
