//! Files for blank CompactFlash cards.

use std::io::Write;
use std::path::{Path, PathBuf};

pub use mindset::card::{blank, SIZES};

/// Write a blank card of `mb` megabytes. An existing file is never replaced.
pub fn create(path: &Path, mb: u32) -> Result<(), String> {
    let mut f = std::fs::File::create_new(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            format!("{} exists already. Choose a new name.", path.display())
        } else {
            format!("{}: {e}", path.display())
        }
    })?;
    f.write_all(&blank(mb)).map_err(|e| {
        let _ = std::fs::remove_file(path);
        format!("{}: {e}", path.display())
    })
}

/// A name that is still free in this folder.
pub fn free_name(dir: &Path) -> PathBuf {
    (1..)
        .map(|n| match n {
            1 => dir.join("mindset-card.img"),
            n => dir.join(format!("mindset-card-{n}.img")),
        })
        .find(|p| p.symlink_metadata().is_err())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_never_replace_a_file() {
        let dir = std::env::temp_dir().join(format!("mindset-card-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = free_name(&dir);
        std::fs::write(&p, b"mine").unwrap();
        assert!(create(&p, 1).unwrap_err().contains("exists already"));
        assert_eq!(std::fs::read(&p).unwrap(), b"mine");
        let q = free_name(&dir);
        assert_eq!(q.file_name().unwrap(), "mindset-card-2.img");
        create(&q, 1).unwrap();
        assert_eq!(free_name(&dir).file_name().unwrap(), "mindset-card-3.img");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
