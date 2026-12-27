//! A ZIP archive written while it is sent. Files are stored uncompressed (videos, images and PDFs are
//! compressed already), so the length is known in advance and nothing is kept on disk.

use std::fs::File;
use std::io::{self, Cursor, Read};
use std::path::PathBuf;

const BIG: u64 = 0xffff_ffff; // from here on a field needs its ZIP64 form

#[derive(Clone)]
pub struct Item {
    pub path: PathBuf,
    pub name: String, // path inside the archive
    pub size: u64,
    pub mtime: i64, // seconds
}

pub struct Zip {
    items: std::vec::IntoIter<Item>,
    buf: Cursor<Vec<u8>>,
    file: Option<io::Take<File>>,
    dir: Vec<u8>, // central directory, filled as files go out
    count: u64,
    offset: u64,
    ended: bool,
}

impl Zip {
    /// The archive and its length in bytes.
    pub fn new(items: Vec<Item>) -> (Zip, u64) {
        let (mut offset, mut dir) = (0, 0);
        for it in &items {
            dir += central(it, 0, offset).len() as u64;
            offset += local(it, 0).len() as u64 + it.size;
        }
        let len = offset + dir + end(items.len() as u64, dir, offset).len() as u64;
        let zip = Zip {
            items: items.into_iter(),
            buf: Cursor::default(),
            file: None,
            dir: Vec::new(),
            count: 0,
            offset: 0,
            ended: false,
        };
        (zip, len)
    }

    fn start(&mut self, it: Item) -> io::Result<()> {
        // The checksum goes before the content: some unpackers cannot handle it afterwards for stored files
        let mut sum = crc32fast::Hasher::new();
        let (mut file, mut chunk, mut seen) = (File::open(&it.path)?, vec![0; 1 << 18], 0);
        loop {
            let n = file.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            sum.update(&chunk[..n]);
            seen += n as u64;
        }
        if seen != it.size {
            return Err(io::Error::other("the file changed"));
        }
        let crc = sum.finalize();
        let head = local(&it, crc);
        self.dir.extend(central(&it, crc, self.offset));
        self.offset += head.len() as u64 + it.size;
        self.count += 1;
        self.buf = Cursor::new(head);
        self.file = Some(File::open(&it.path)?.take(it.size));
        Ok(())
    }
}

impl Read for Zip {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            let n = self.buf.read(out)?;
            if n > 0 || out.is_empty() {
                return Ok(n);
            }
            if let Some(file) = &mut self.file {
                let n = file.read(out)?;
                if n > 0 {
                    return Ok(n);
                }
                if file.limit() > 0 {
                    return Err(io::Error::other("the file changed")); // better a broken download than a wrong one
                }
                self.file = None;
            }
            if let Some(it) = self.items.next() {
                self.start(it)?;
            } else if self.ended {
                return Ok(0);
            } else {
                let mut tail = std::mem::take(&mut self.dir);
                tail.extend(end(self.count, tail.len() as u64, self.offset));
                self.buf = Cursor::new(tail);
                self.ended = true;
            }
        }
    }
}

macro_rules! bytes {
    ($($v:expr),* $(,)?) => {{ let mut b = Vec::new(); $(b.extend_from_slice(&$v.to_le_bytes());)* b }};
}

fn local(it: &Item, crc: u32) -> Vec<u8> {
    let mut extra = stamp(it);
    if it.size >= BIG {
        extra.extend(bytes![1u16, 16u16, it.size, it.size]);
    }
    let size = it.size.min(BIG) as u32;
    let mut b = bytes![0x0403_4b50u32, 45u16, 0x0800u16, 0u16];
    b.extend(bytes![dos(it.mtime), crc, size, size]);
    b.extend(bytes![it.name.len() as u16, extra.len() as u16]);
    b.extend(it.name.as_bytes());
    b.extend(extra);
    b
}

fn central(it: &Item, crc: u32, offset: u64) -> Vec<u8> {
    let mut extra = stamp(it);
    let big = it.size >= BIG || offset >= BIG;
    if big {
        extra.extend(bytes![1u16, 24u16, it.size, it.size, offset]);
    }
    let cut = |n: u64| if big { BIG as u32 } else { n as u32 };
    let mut b = bytes![0x0201_4b50u32, 0x032du16, 45u16, 0x0800u16, 0u16];
    b.extend(bytes![dos(it.mtime), crc, cut(it.size), cut(it.size)]);
    b.extend(bytes![it.name.len() as u16, extra.len() as u16]);
    b.extend(bytes![0u16, 0u16, 0u16, 0o100_644u32 << 16, cut(offset)]);
    b.extend(it.name.as_bytes());
    b.extend(extra);
    b
}

fn end(count: u64, size: u64, offset: u64) -> Vec<u8> {
    let mut b = Vec::new();
    if count >= 0xffff || size >= BIG || offset >= BIG {
        b.extend(bytes![0x0606_4b50u32, 44u64, 45u16, 45u16, 0u32, 0u32]);
        b.extend(bytes![count, count, size, offset]);
        b.extend(bytes![0x0706_4b50u32, 0u32, offset + size, 1u32]);
    }
    let n = count.min(0xffff) as u16;
    b.extend(bytes![0x0605_4b50u32, 0u16, 0u16, n, n]);
    b.extend(bytes![size.min(BIG) as u32, offset.min(BIG) as u32, 0u16]);
    b
}

/// Extended timestamp: the exact time in UTC, which the DOS fields cannot express.
fn stamp(it: &Item) -> Vec<u8> {
    let t = it.mtime.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
    bytes![0x5455u16, 5u16, 1u8, t]
}

/// Time (low half) and date (high half) in DOS form, for unpackers that ignore `stamp`.
fn dos(secs: i64) -> u32 {
    let secs = secs.clamp(315_532_800, 4_354_819_199); // 1980 to 2107
    let (day, s) = (secs / 86_400, secs % 86_400);
    // civil date from days (Howard Hinnant's algorithm)
    let z = day + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let y = yoe + era * 400 + i64::from(m <= 2);
    let date = (y - 1980) << 9 | m << 5 | d;
    let time = (s / 3600) << 11 | (s / 60 % 60) << 5 | ((s % 60) / 2);
    (date << 16 | time) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dos_time() {
        assert_eq!(dos(0), (1 << 5 | 1) << 16); // before 1980
        let want = (46 << 9 | 12 << 5 | 24) << 16 | (7 << 11 | 38 << 5 | 29);
        assert_eq!(dos(1_798_097_938), want); // 2026-12-24 07:38:58
    }

    #[test]
    fn large_sizes_use_zip64() {
        let item = |size| Item {
            path: PathBuf::new(),
            name: "a".into(),
            size,
            mtime: 0,
        };
        let small = Zip::new(vec![item(9)]).1;
        assert_eq!(small, 30 + 1 + 9 + 9 + (46 + 1 + 9) + 22);
        // local and central extras, and the ZIP64 end records
        assert_eq!(
            Zip::new(vec![item(BIG)]).1 - BIG,
            small - 9 + 20 + 28 + 56 + 20
        );
        // the second file is small but starts beyond 4 GB
        let two = Zip::new(vec![item(BIG), item(9)]).1;
        assert_eq!(
            two - Zip::new(vec![item(BIG)]).1,
            30 + 1 + 9 + 9 + 46 + 1 + 9 + 28
        );
    }
}
