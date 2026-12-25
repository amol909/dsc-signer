//! Saves signed files. It never replaces an existing file.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The part of a file name that can stay before `-signed-2.pdf`. File systems allow 255 bytes.
const MAX_STEM: usize = 200;

/// Writes a complete file or no file. The new file has the same permissions as `source`.
pub fn save(source: &Path, path: &Path, content: &[u8]) -> io::Result<()> {
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(content)?;
    // Without this the file stays private to the user, which is safe. The user can move the
    // source while it is open, and some network disks have no permissions.
    if let Ok(metadata) = std::fs::metadata(source) {
        let _ = file.as_file().set_permissions(metadata.permissions());
    }
    file.as_file().sync_all()?;
    // USB drives (exFAT, FAT32) cannot rename without a replacement. This empty file keeps the
    // name, and fails if the name is not free. Then the rename replaces only this empty file.
    File::create_new(path)?;
    file.persist(path).map_err(|error| {
        let _ = std::fs::remove_file(path);
        error.error
    })?;
    Ok(())
}

/// Saves in `folder` with the first free name: `a-signed.pdf`, `a-signed-2.pdf`.
pub fn save_signed(source: &Path, folder: &Path, content: &[u8]) -> io::Result<PathBuf> {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let base = original_stem(&stem);
    let base = &base[..base.floor_char_boundary(MAX_STEM)];
    for number in 1.. {
        let name = match number {
            1 => format!("{base}-signed.pdf"),
            _ => format!("{base}-signed-{number}.pdf"),
        };
        let path = folder.join(name);
        match save(source, &path, content) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            result => return result.map(|()| path),
        }
    }
    unreachable!("the range has no end")
}

/// Removes the ending that [`save_signed`] adds, so names do not become longer.
fn original_stem(stem: &str) -> &str {
    match stem.rsplit_once("-signed") {
        Some((base, "")) => base,
        Some((base, end))
            if end
                .strip_prefix('-')
                .is_some_and(|number| number.parse::<u32>().is_ok()) =>
        {
            base
        }
        _ => stem,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_file_gets_the_next_free_name() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("lease.pdf");
        std::fs::write(&source, "0").unwrap();
        let first = save_signed(&source, folder.path(), b"1").unwrap();
        let second = save_signed(&first, folder.path(), b"2").unwrap();
        assert_eq!(first.file_name().unwrap(), "lease-signed.pdf");
        assert_eq!(second.file_name().unwrap(), "lease-signed-2.pdf");
        assert_eq!(std::fs::read(first).unwrap(), b"1");
    }

    #[test]
    fn a_long_name_becomes_shorter() {
        let folder = tempfile::tempdir().unwrap();
        // Three bytes for each letter, so the limit is inside a letter.
        let source = folder.path().join(format!("{}.pdf", "अ".repeat(83)));
        std::fs::write(&source, "0").unwrap();
        let first = save_signed(&source, folder.path(), b"1").unwrap();
        let second = save_signed(&first, folder.path(), b"2").unwrap();
        assert!(second.to_str().unwrap().ends_with("अ-signed-2.pdf"));
    }

    #[test]
    fn a_source_that_moved_does_not_stop_the_save() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("lease.pdf");
        let path = save_signed(&source, folder.path(), b"1").unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"1");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn usb_drive_formats_and_a_full_disk() {
        for format in ["ExFAT", "MS-DOS FAT32", "APFS"] {
            let disk = Disk::new(format);
            let folder = disk.0.path().join("disk");
            let source = folder.join("lease.pdf");
            std::fs::write(&source, "0").unwrap();
            let first = save_signed(&source, &folder, b"1").unwrap();
            let second = save_signed(&first, &folder, b"2").unwrap();
            assert_eq!(second.file_name().unwrap(), "lease-signed-2.pdf");
            assert_eq!(std::fs::read(first).unwrap(), b"1", "{format}");
            assert_eq!(std::fs::read(second).unwrap(), b"2", "{format}");

            let too_large = vec![0; 80 << 20];
            let error = save_signed(&source, &folder, &too_large).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::StorageFull, "{format}");
            let mut names: Vec<_> = std::fs::read_dir(&folder)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .filter(|name| name.ends_with(".pdf") && !name.starts_with("._"))
                .collect();
            names.sort();
            assert_eq!(
                names,
                ["lease-signed-2.pdf", "lease-signed.pdf", "lease.pdf"]
            );
        }
    }

    /// A small simulated USB drive.
    #[cfg(target_os = "macos")]
    struct Disk(tempfile::TempDir);

    #[cfg(target_os = "macos")]
    impl Disk {
        fn new(format: &str) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let image = folder.path().join("disk.dmg");
            let disk = folder.path().join("disk");
            std::fs::create_dir(&disk).unwrap();
            let create = ["create", "-size", "64m", "-volname", "TEST", "-fs", format];
            hdiutil(&create, &image);
            // The disk does not show in Finder.
            let attach = ["attach", "-nobrowse", "-mountpoint", disk.to_str().unwrap()];
            hdiutil(&attach, &image);
            Self(folder)
        }
    }

    #[cfg(target_os = "macos")]
    impl Drop for Disk {
        fn drop(&mut self) {
            hdiutil(&["detach", "-force"], &self.0.path().join("disk"));
        }
    }

    #[cfg(target_os = "macos")]
    fn hdiutil(arguments: &[&str], path: &Path) {
        let output = std::process::Command::new("hdiutil")
            .args(arguments)
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    #[test]
    fn other_names_do_not_change() {
        assert_eq!(original_stem("not-signed-yet"), "not-signed-yet");
    }
}
