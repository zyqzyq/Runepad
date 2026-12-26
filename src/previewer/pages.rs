//! A page is a snapshot. Neither the file handle nor an unbounded string is
//! held across polls. Reopening the selected name also follows log rotation.
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    ops::Range,
    path::Path,
    time::SystemTime,
};

pub(super) const BLOCK: u64 = 128 * 1024;
const ROW_BYTES: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    pub len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64),
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Location {
    Offset(u64),
    // Unlike the last regular page, even a one-byte append retains context.
    End,
}

#[derive(Debug)]
pub(super) struct Page {
    pub stamp: Stamp,
    pub nominal: u64,
    pub start: u64,
    pub end: u64,
    pub text: String,
    pub rows: Vec<Range<usize>>,
}

impl Page {
    /// Count lines appended since the visible page. Report a lower bound if a
    /// writer appended more than a page, or an unknown count on replacement.
    pub fn additions(&self, previous: &Self) -> Option<(usize, bool)> {
        if self.stamp.len <= previous.stamp.len {
            return None;
        }
        #[cfg(unix)]
        if self.stamp.identity != previous.stamp.identity {
            return None;
        }
        let delta = self.stamp.len - previous.stamp.len;
        let index = previous.end.saturating_sub(self.start) as usize;
        if previous.end >= self.start && !previous.text.ends_with(self.text.get(..index)?) {
            return None;
        }
        let suffix = self.text.get(index..)?;
        let lines = suffix.bytes().filter(|b| *b == b'\n').count();
        Some((lines, delta > BLOCK || previous.end < self.start))
    }

    pub fn previous(&self) -> u64 {
        self.nominal.saturating_sub(1) / BLOCK * BLOCK
    }

    pub fn next(&self) -> u64 {
        (self.nominal / BLOCK + 1) * BLOCK
    }
}

fn stamp(meta: &fs::Metadata) -> io::Result<Stamp> {
    if !meta.is_file() {
        return Err(io::Error::other("仅支持普通文件 / Expected a regular file"));
    }
    Ok(Stamp {
        len: meta.len(),
        modified: meta.modified().ok(),
        #[cfg(unix)]
        identity: {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino())
        },
    })
}

// Both sides of a page boundary round forward together. Keep CRLF on the
// same page, and take the entire UTF-8 scalar that straddles the boundary.
fn boundary(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && bytes[index] & 0xc0 == 0x80 {
        index += 1;
    }
    if index > 0 && bytes.get(index) == Some(&b'\n') && bytes[index - 1] == b'\r' {
        index += 1;
    }
    index
}

pub(super) fn read(
    path: &Path,
    location: Location,
    previous: Option<Stamp>,
) -> io::Result<Option<Page>> {
    let meta = stamp(&fs::symlink_metadata(path)?)?;
    if Some(meta) == previous && meta.modified.is_some() {
        return Ok(None);
    }
    let mut file = File::open(path)?;
    let stamp = stamp(&file.metadata()?)?;
    let nominal = match location {
        Location::Offset(offset) => offset.min(stamp.len.saturating_sub(1)) / BLOCK * BLOCK,
        Location::End => stamp.len.saturating_sub(BLOCK),
    };
    let base = nominal.saturating_sub(1);
    file.seek(SeekFrom::Start(base))?;
    let limit = (nominal - base + BLOCK + 4).min(stamp.len - base);
    let mut bytes = Vec::with_capacity(limit as usize);
    file.take(limit).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != limit {
        return Err(io::Error::other(
            "读取时文件发生变化 / File changed during read",
        ));
    }
    let start = if nominal == 0 {
        0
    } else {
        boundary(&bytes, (nominal - base) as usize)
    };
    let end = boundary(&bytes, ((nominal - base + BLOCK) as usize).min(bytes.len()));
    if start.saturating_sub((nominal - base) as usize) > 3
        || end.saturating_sub(start) > BLOCK as usize + 3
    {
        return Err(io::Error::other("仅支持 UTF-8 文本 / Expected UTF-8 text"));
    }
    let raw = &bytes[start..end];
    let text = match std::str::from_utf8(raw) {
        Ok(s) => s,
        Err(error) if error.error_len().is_none() && matches!(location, Location::End) => {
            // A log writer may still be completing the final scalar.
            std::str::from_utf8(&raw[..error.valid_up_to()]).map_err(io::Error::other)?
        }
        _ => return Err(io::Error::other("仅支持 UTF-8 文本 / Expected UTF-8 text")),
    };
    if text.bytes().any(|b| matches!(b, 0..=6 | 14..=26 | 28..=31)) {
        return Err(io::Error::other("检测到二进制数据 / Binary data detected"));
    }
    let end = base + start as u64 + text.len() as u64;
    let mut start = base + start as u64;
    let text = if start == 0 && text.starts_with('\u{feff}') {
        start += 3;
        &text[3..]
    } else {
        text
    };
    let mut rows = Vec::new();
    let mut cursor = 0;
    for line in text.split_inclusive('\n') {
        let after = cursor + line.len();
        let end = cursor + line.trim_end_matches(['\r', '\n']).len();
        // A single 100 MB line must not produce a 100 MB text layout.
        while end - cursor > ROW_BYTES {
            let next = text.floor_char_boundary(cursor + ROW_BYTES);
            rows.push(cursor..next);
            cursor = next;
        }
        rows.push(cursor..end);
        cursor = after;
    }
    Ok(Some(Page {
        stamp,
        nominal,
        start,
        end,
        text: text.to_owned(),
        rows,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn non_ascii_and_crlf_crossing_pages_are_never_lost() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("日志");
        let text = format!(
            "{}🙂{}\r\n尾",
            "a".repeat(BLOCK as usize - 2),
            "x".repeat(BLOCK as usize - 3)
        );
        fs::write(&path, &text).unwrap();
        let mut offset = 0;
        let mut all = String::new();
        for i in 0..3 {
            let page = read(&path, Location::Offset(offset), None)
                .unwrap()
                .unwrap();
            if i > 0 {
                assert_eq!(page.previous(), offset - BLOCK);
            }
            offset = page.next();
            assert!(page.rows.iter().all(|r| r.len() <= ROW_BYTES));
            all.push_str(&page.text);
        }
        assert_eq!(all, text);
    }

    #[test]
    fn follow_counts_appends_and_detects_truncation() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("log.txt");
        fs::write(&path, "hello\n").unwrap();
        let before = read(&path, Location::End, None).unwrap().unwrap();
        assert!(
            read(&path, Location::End, Some(before.stamp))
                .unwrap()
                .is_none()
        );
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all("你好\ntest\n".as_bytes()).unwrap();
        let after = read(&path, Location::End, Some(before.stamp))
            .unwrap()
            .unwrap();
        assert_eq!(after.additions(&before), Some((2, false)));
        fs::write(&path, "x").unwrap();
        let reset = read(&path, Location::End, Some(after.stamp))
            .unwrap()
            .unwrap();
        assert_eq!(reset.additions(&after), None);
        assert_eq!(reset.text, "x");
    }

    #[test]
    fn partial_utf8_write_is_held_until_next_poll() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tail.txt");
        let bytes = "first\n中".as_bytes();
        fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        let a = read(&path, Location::End, None).unwrap().unwrap();
        assert_eq!(a.text, "first\n");
        fs::write(&path, bytes).unwrap();
        let b = read(&path, Location::End, Some(a.stamp)).unwrap().unwrap();
        assert_eq!(b.text, "first\n中");
        assert_eq!(b.end, bytes.len() as u64);
        fs::write(&path, [0, 0xe7]).unwrap();
        assert!(read(&path, Location::End, None).is_err());
    }

    #[test]
    fn huge_file_allocates_only_a_bounded_page() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("huge.log");
        let mut file = File::create(&path).unwrap();
        file.seek(SeekFrom::Start(32 * 1024 * 1024)).unwrap();
        file.write_all(&vec![b'X'; BLOCK as usize]).unwrap();
        let p = read(&path, Location::End, None).unwrap().unwrap();
        assert_eq!(p.start, 32 * 1024 * 1024);
        assert_eq!(p.text.len(), BLOCK as usize);
        assert!(read(&path, Location::Offset(0), None).is_err());
        assert!(read(home.path(), Location::End, None).is_err());
    }
}
