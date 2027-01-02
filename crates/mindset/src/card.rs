//! Blank CompactFlash card images: one FAT12 partition, formatted, without
//! DOS. The same as `mindsetcf.pl --blank` of XTIDE_Mindset, where the two
//! boot sectors come from (source: `card/mindsetcf.asm`).

/// Sizes in MB. Mindset's boot sector can't load DOS from the larger
/// clusters that a bigger partition would need.
pub const SIZES: [u32; 5] = [1, 2, 4, 8, 16];

const SECTOR: usize = 512;
const HEADS: usize = 16;
const SPT: usize = 63;
const ROOT_ENTRIES: usize = 512;

static MBR: &[u8; SECTOR] = include_bytes!("card/mbr.sec");
static BOOT: &[u8; SECTOR] = include_bytes!("card/boot.sec");

/// A blank card of `mb` megabytes, one of [`SIZES`].
pub fn blank(mb: u32) -> Vec<u8> {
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
                let to = std::path::PathBuf::from(to).join(format!("{mb}.img"));
                std::fs::write(to, &d).unwrap();
            }
        }
    }
}
