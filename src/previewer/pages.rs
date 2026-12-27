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
    #[cfg(windows)]
    identity: u64,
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
        #[cfg(any(unix, windows))]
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

fn regular(meta: fs::Metadata) -> io::Result<fs::Metadata> {
    if !meta.is_file() {
        return Err(io::Error::other("仅支持普通文件 / Expected a regular file"));
    }
    Ok(meta)
}

#[cfg(not(windows))]
fn stamp(meta: &fs::Metadata) -> Stamp {
    Stamp {
        len: meta.len(),
        modified: meta.modified().ok(),
        #[cfg(unix)]
        identity: {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino())
        },
    }
}

#[cfg(windows)]
fn stamp(handle: &same_file::Handle) -> io::Result<Stamp> {
    use std::hash::{DefaultHasher, Hash, Hasher};

    // A rotated log can have the same length and timestamp. Cache a hint
    // from the volume and file index without keeping the old file open.
    let meta = regular(handle.as_file().metadata()?)?;
    let mut hasher = DefaultHasher::new();
    handle.hash(&mut hasher);
    Ok(Stamp {
        len: meta.len(),
        modified: meta.modified().ok(),
        identity: hasher.finish(),
    })
}

pub(super) fn open(path: &Path) -> io::Result<(same_file::Handle, Stamp)> {
    regular(fs::symlink_metadata(path)?)?;
    let handle = same_file::Handle::from_file(File::open(path)?)?;
    #[cfg(not(windows))]
    let stamp = stamp(&regular(handle.as_file().metadata()?)?);
    #[cfg(windows)]
    let stamp = stamp(&handle)?;
    Ok((handle, stamp))
}

pub(super) fn current_stamp(path: &Path) -> io::Result<Stamp> {
    #[cfg(not(windows))]
    {
        Ok(stamp(&regular(fs::symlink_metadata(path)?)?))
    }
    #[cfg(windows)]
    Ok(open(path)?.1)
}

// Incomplete scalars can be held for the next search block or log poll.
pub(super) fn decode(raw: &[u8], allow_partial: bool) -> io::Result<&str> {
    let text = match std::str::from_utf8(raw) {
        Ok(s) => s,
        Err(error) if error.error_len().is_none() && allow_partial => {
            std::str::from_utf8(&raw[..error.valid_up_to()]).map_err(io::Error::other)?
        }
        _ => return Err(io::Error::other("仅支持 UTF-8 文本 / Expected UTF-8 text")),
    };
    if text.bytes().any(|b| matches!(b, 0..=6 | 14..=26 | 28..=31)) {
        return Err(io::Error::other("检测到二进制数据 / Binary data detected"));
    }
    Ok(text)
}

// Read-only pages count physical lines at LF. Remove only the actual
// terminator, keeping earlier CR bytes and any bare CR at end of file.
pub(super) fn line_body(line: &str) -> &str {
    line.strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .unwrap_or(line)
}

// The LF between extracted rows was inserted after removing the original
// terminator. A CR immediately before it is part of the preceding row.
pub(super) fn draft_text(joined: String) -> String {
    if joined.contains('\r') {
        joined.replace('\r', "\n")
    } else {
        joined
    }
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
    #[cfg(not(windows))]
    if let Some(previous) = previous
        && previous.modified.is_some()
        && current_stamp(path)? == previous
    {
        return Ok(None);
    }
    let (handle, stamp) = open(path)?;
    #[cfg(windows)]
    if Some(stamp) == previous && stamp.modified.is_some() {
        return Ok(None);
    }
    let mut file = handle.as_file();
    let mut nominal = match location {
        Location::Offset(offset) => offset.min(stamp.len.saturating_sub(1)) / BLOCK * BLOCK,
        Location::End => stamp.len.saturating_sub(BLOCK),
    };
    let mut bytes = Vec::new();
    let (base, start) = loop {
        let base = nominal.saturating_sub(1);
        file.seek(SeekFrom::Start(base))?;
        let limit = (nominal - base + BLOCK + 4).min(stamp.len - base);
        bytes.clear();
        bytes.reserve(limit as usize);
        file.by_ref().take(limit).read_to_end(&mut bytes)?;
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
        if start.saturating_sub((nominal - base) as usize) > 3 {
            return Err(io::Error::other("仅支持 UTF-8 文本 / Expected UTF-8 text"));
        }
        // A direct seek can land inside the last UTF-8 scalar or CRLF.
        // In that case the preceding block already owns the entire tail.
        if nominal >= BLOCK && start == bytes.len() {
            nominal -= BLOCK;
            continue;
        }
        break (base, start);
    };
    let end = boundary(&bytes, ((nominal - base + BLOCK) as usize).min(bytes.len()));
    if end.saturating_sub(start) > BLOCK as usize + 3 {
        return Err(io::Error::other("仅支持 UTF-8 文本 / Expected UTF-8 text"));
    }
    let text = decode(&bytes[start..end], matches!(location, Location::End))?;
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
        let end = cursor + line_body(line).len();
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

    #[test]
    fn last_page_matches_sequential_navigation_across_split_endings() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("log.txt");
        for suffix in ["\r\n", "中", "🙂"] {
            for before in 1..suffix.len() {
                let contents = "a".repeat(2 * BLOCK as usize - before) + suffix;
                fs::write(&file, &contents).unwrap();
                let last = contents.len() as u64 - 1;
                let page = read(&file, Location::Offset(last), None).unwrap().unwrap();
                assert_eq!(page.nominal, BLOCK);
                assert_eq!(page.previous(), 0);
                assert_eq!(page.end, last + 1);
                assert_eq!(page.text, &contents[BLOCK as usize..]);

                // A real byte following the split still owns a separate page.
                fs::write(&file, contents + "x").unwrap();
                let next = read(&file, Location::Offset(last + 1), None)
                    .unwrap()
                    .unwrap();
                assert_eq!(next.nominal, 2 * BLOCK);
                assert_eq!(next.text, "x");
            }
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn follow_detects_rotation_with_preserved_length_and_timestamp() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("log.txt");
        fs::write(&file, "old\n").unwrap();
        let previous = read(&file, Location::End, None).unwrap().unwrap();
        fs::rename(&file, home.path().join("log.old")).unwrap();
        fs::write(&file, "new\n").unwrap();
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(previous.stamp.modified.unwrap())
            .unwrap();
        let page = read(&file, Location::End, Some(previous.stamp))
            .unwrap()
            .unwrap();
        assert_eq!(page.stamp.modified, previous.stamp.modified);
        assert_eq!(page.text, "new\n");
        assert!(
            read(&file, Location::End, Some(page.stamp))
                .unwrap()
                .is_none()
        );

        // A larger replacement starting with identical text isn't an append.
        fs::rename(&file, home.path().join("log.older")).unwrap();
        fs::write(&file, "new\nmore\n").unwrap();
        let rotated = read(&file, Location::End, Some(page.stamp))
            .unwrap()
            .unwrap();
        assert_eq!(rotated.additions(&page), None);
    }
}
