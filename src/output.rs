//! Saves signed files. It never replaces an existing file.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Writes a complete file or no file. The new file has the same permissions as `source`.
pub fn save(source: &Path, path: &Path, content: &[u8]) -> io::Result<()> {
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(content)?;
    file.as_file()
        .set_permissions(std::fs::metadata(source)?.permissions())?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

/// Saves next to `source` with the first free name: `a-signed.pdf`, `a-signed-2.pdf`.
pub fn save_next_to(source: &Path, content: &[u8]) -> io::Result<PathBuf> {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let base = original_stem(&stem);
    for number in 1.. {
        let name = match number {
            1 => format!("{base}-signed.pdf"),
            _ => format!("{base}-signed-{number}.pdf"),
        };
        let path = source.with_file_name(name);
        match save(source, &path, content) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            result => return result.map(|()| path),
        }
    }
    unreachable!("the range has no end")
}

/// Removes the ending that [`save_next_to`] adds, so names do not become longer.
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
        let first = save_next_to(&source, b"1").unwrap();
        let second = save_next_to(&first, b"2").unwrap();
        assert_eq!(first.file_name().unwrap(), "lease-signed.pdf");
        assert_eq!(second.file_name().unwrap(), "lease-signed-2.pdf");
        assert_eq!(std::fs::read(first).unwrap(), b"1");
    }

    #[test]
    fn other_names_do_not_change() {
        assert_eq!(original_stem("not-signed-yet"), "not-signed-yet");
    }
}
