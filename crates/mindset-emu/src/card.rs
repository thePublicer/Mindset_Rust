//! Blank CompactFlash card images: one FAT12 partition, formatted, without
//! DOS. The same as `mindsetcf.pl --blank` of XTIDE_Mindset, where the two
//! boot sectors come from (source: `card/mindsetcf.asm`).

use std::io::Write;
use std::path::{Path, PathBuf};

/// Sizes in MB. Mindset's boot sector can't load DOS from the larger
/// clusters that a bigger partition would need.
pub const SIZES: [u32; 5] = [1, 2, 4, 8, 16];

const SECTOR: usize = 512;
const HEADS: usize = 16;
const SPT: usize = 63;
const ROOT_ENTRIES: usize = 512;

static MBR: &[u8; SECTOR] = include_bytes!("card/mbr.sec");
static BOOT: &[u8; SECTOR] = include_bytes!("card/boot.sec");

fn blank(mb: u32) -> Vec<u8> {
    let cylinder = HEADS * SPT;
    let total = mb as usize * 2048 / cylinder * cylinder;
    let start = SPT;
    let count = total - start;
    let cluster = match count {
        0..=2048 => 2,
        2049..=8192 => 4,
        _ => 8,
    };
    let clusters = (count - 1 - ROOT_ENTRIES / 16) / cluster;
    let fat = ((clusters + 2) * 3).div_ceil(2 * SECTOR);

    let mut d = vec![0; total * SECTOR];
    d[..SECTOR].copy_from_slice(MBR);
    let chs = |lba: usize| {
        let c = lba / cylinder;
        let s = (c >> 2 & 0xC0) | (lba % SPT + 1);
        [(lba / SPT % HEADS) as u8, s as u8, c as u8]
    };
    let e = &mut d[0x1BE..0x1CE];
    e[0] = 0x80;
    e[1..4].copy_from_slice(&chs(start));
    e[4] = 1;
    e[5..8].copy_from_slice(&chs(start + count - 1));
    e[8..12].copy_from_slice(&(start as u32).to_le_bytes());
    e[12..].copy_from_slice(&(count as u32).to_le_bytes());

    let b = &mut d[start * SECTOR..][..SECTOR];
    b.copy_from_slice(BOOT);
    b[13] = cluster as u8;
    b[16] = 2;
    b[21] = 0xF8;
    let words = [(14, 1), (17, ROOT_ENTRIES), (19, count), (22, fat), (24, SPT), (26, HEADS), (28, start)];
    for (at, v) in words {
        b[at..at + 2].copy_from_slice(&(v as u16).to_le_bytes());
    }
    for n in 0..2 {
        let at = (start + 1 + n * fat) * SECTOR;
        d[at..at + 3].copy_from_slice(&[0xF8, 0xFF, 0xFF]);
    }
    d
}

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
    fn blank_cards_are_formatted() {
        for mb in SIZES {
            let d = blank(mb);
            let word = |at: usize| u16::from_le_bytes([d[at], d[at + 1]]) as usize;
            let boot = SPT * SECTOR;
            assert!(d.len() <= (mb as usize) << 20 && word(510) == 0xAA55);
            // IO.SYS believes the boot sector only if all of this is so.
            assert!(d[boot] == 0xE9 && word(boot + 510) == 0xAA55);
            assert_eq!(word(boot + 19), word(0x1BE + 12));
            assert_eq!((SPT + word(boot + 19)) * SECTOR, d.len());
            // FAT12, and a FAT that holds all clusters.
            let data = word(boot + 19) - 1 - 2 * word(boot + 22) - ROOT_ENTRIES / 16;
            let clusters = data / d[boot + 13] as usize;
            assert!(clusters < 4085 && (clusters + 2) * 3 <= word(boot + 22) * 1024);
            if let Some(to) = std::env::var_os("CARD_DIR") {
                create(&PathBuf::from(to).join(format!("{mb}.img")), mb).unwrap();
            }
        }
    }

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
