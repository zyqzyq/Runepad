//! Literal UTF-8 search over one file snapshot. The working set is bounded
//! even when the entire file is a single line or every byte is a match.
use super::pages::{self, BLOCK, Location, Page, Stamp};
use regex::RegexBuilder;
use std::{
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    ops::Range,
    path::Path,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

pub(super) const MAX_HITS: usize = 5000;
pub(super) const MAX_QUERY: usize = 8192;
const MAX_EXTRACT: usize = 16 * 1024 * 1024;
const BEFORE: usize = 48;
const AFTER: usize = 144;
const CHANGED: &str = "文件已更改，请重新查找 / File changed. Search again.";
const CANCELLED: &str = "已停止查找 / Search stopped";
const TOO_LONG: &str = "提取的匹配行超过 16 MiB / Matching lines exceed 16 MiB";

#[derive(Clone, Copy, Debug)]
struct Line {
    number: u64,
    start: u64,
}

impl Line {
    fn advance(&mut self, text: &str, base: u64) {
        if let Some(last) = text.rfind('\n') {
            self.number += text.bytes().filter(|&b| b == b'\n').count() as u64;
            self.start = base + last as u64 + 1;
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Cursor {
    // The first match not returned in the previous batch.
    offset: u64,
    line: Line,
    prefix: usize,
}

#[derive(Debug)]
pub(super) struct Report {
    pub hits: Vec<Hit>,
    pub next: Option<Cursor>,
}

#[derive(Clone, Debug)]
pub(super) struct Hit {
    pub bytes: Range<u64>,
    pub line: u64,
    pub preview: String,
    pub highlight: Range<usize>,
    line_start: u64,
    digest: blake3::Hash,
}

impl Hit {
    fn new(text: &str, base: u64, line: Line, range: Range<usize>) -> Self {
        let first = if base == 0 && text.starts_with('\u{feff}') {
            3
        } else {
            0
        };
        let left = text.ceil_char_boundary(range.start.saturating_sub(BEFORE).max(first));
        let right = text.floor_char_boundary((range.start + AFTER).min(text.len()));
        let start = text[left..range.start]
            .rfind(['\n', '\r'])
            .map_or(left, |at| left + at + 1);
        let end = text[range.start..right]
            .find(['\n', '\r'])
            .map_or(right, |at| range.start + at);
        let mut preview = String::new();
        if start > first && !text[..start].ends_with(['\n', '\r']) {
            preview.push('…');
        }
        let highlight =
            preview.len() + range.start - start..preview.len() + range.end.min(end) - start;
        preview.push_str(&text[start..end]);
        if end < text.len() && !text[end..].starts_with(['\n', '\r']) {
            preview.push('…');
        }
        Self {
            bytes: base + range.start as u64..base + range.end as u64,
            line: line.number,
            line_start: line.start,
            preview,
            highlight,
            digest: blake3::hash(&text.as_bytes()[range]),
        }
    }
}

fn check_stamp(path: &Path, expected: Stamp) -> Result<(), String> {
    if pages::current_stamp(path).map_err(|e| e.to_string())? != expected {
        return Err(CHANGED.into());
    }
    Ok(())
}

fn open_snapshot(path: &Path, stamp: Stamp) -> Result<same_file::Handle, String> {
    let (handle, current) = pages::open(path).map_err(|e| e.to_string())?;
    if current != stamp {
        return Err(CHANGED.into());
    }
    Ok(handle)
}

pub(super) fn scan(
    path: &Path,
    query: &str,
    sensitive: bool,
    stamp: Stamp,
    from: Option<Cursor>,
    cancel: &AtomicBool,
    progress: &AtomicU64,
) -> Result<Report, String> {
    if query.is_empty() || query.len() > MAX_QUERY || query.contains(['\r', '\n']) {
        return Err(
            "请输入不超过 8192 字节的单行关键词 / Enter a single line of 1–8192 bytes".into(),
        );
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    let pattern = RegexBuilder::new(&regex::escape(query))
        .case_insensitive(!sensitive)
        .size_limit(2 << 20)
        .build()
        .map_err(|_| "查找词过长 / Search term too long")?;
    // Unicode simple case folding preserves scalar count but not byte length.
    // Defer starts near the end until both the match and its preview fit.
    let lookahead = AFTER.max(4 * query.chars().count());
    let mut handle = open_snapshot(path, stamp)?;
    let file = handle.as_file_mut();
    let Cursor {
        offset,
        mut line,
        prefix,
    } = from.unwrap_or(Cursor {
        offset: 0,
        line: Line {
            number: 1,
            start: 0,
        },
        prefix: 0,
    });
    let mut read = offset - prefix as u64;
    file.seek(SeekFrom::Start(read))
        .map_err(|e| e.to_string())?;
    progress.store(offset, Ordering::Relaxed);
    let mut window = Vec::with_capacity(BLOCK as usize + lookahead + BEFORE + 16);
    let mut cursor = prefix;
    let mut hits = Vec::new();
    let mut next = None;
    let mut checked = read;
    'scan: while read < stamp.len {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        if read - checked >= 64 * 1024 * 1024 {
            check_stamp(path, stamp)?;
            checked = read;
        }
        let old = window.len();
        let base = read - old as u64;
        let count = BLOCK.min(stamp.len - read) as usize;
        window.resize(old + count, 0);
        file.read_exact(&mut window[old..])
            .map_err(|e| e.to_string())?;
        read += count as u64;
        let more = read < stamp.len;
        let text = pages::decode(&window, more).map_err(|e| e.to_string())?;
        if base == 0 && text.starts_with('\u{feff}') {
            cursor = cursor.max(3);
        }
        let limit = if more {
            text.floor_char_boundary(text.len().saturating_sub(lookahead))
        } else {
            text.len()
        };
        let mut counted = cursor;
        for m in pattern.find_iter(text.get(cursor..).ok_or(CHANGED)?) {
            let start = cursor + m.start();
            if start >= limit {
                break;
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
            line.advance(&text[counted..start], base + counted as u64);
            if hits.len() == MAX_HITS {
                let offset = base + start as u64;
                next = Some(Cursor {
                    offset,
                    line,
                    prefix: start - text.floor_char_boundary(start.saturating_sub(BEFORE + 1)),
                });
                progress.store(offset, Ordering::Relaxed);
                break 'scan;
            }
            counted = cursor + m.end();
            hits.push(Hit::new(text, base, line, start..counted));
        }
        // A match may extend beyond the limit. Skip its whole span so a
        // repeated sequence cannot yield overlapping hits on the next pass.
        let consumed = counted.max(limit);
        line.advance(&text[counted..consumed], base + counted as u64);
        let retain = text.floor_char_boundary(consumed.saturating_sub(BEFORE + 1));
        cursor = consumed - retain;
        // Keep the incomplete UTF-8 suffix, too. No whole line is buffered.
        window.drain(..retain);
        progress.store(base + consumed as u64, Ordering::Relaxed);
    }
    check_stamp(path, stamp)?;
    Ok(Report { hits, next })
}

pub(super) fn load_page(path: &Path, stamp: Stamp, offset: u64) -> Result<Page, String> {
    pages::read(path, Location::Offset(offset), None)
        .map_err(|e| e.to_string())?
        .filter(|page| page.stamp == stamp)
        .ok_or_else(|| CHANGED.to_owned())
}

/// Recheck the actual matched bytes, even when a writer preserves metadata.
/// A single keyword can span at most two pages.
pub(super) fn jump(path: &Path, stamp: Stamp, hit: &Hit) -> Result<(Page, usize), String> {
    let page = load_page(path, stamp, hit.bytes.start)?;
    let start = hit.bytes.start.checked_sub(page.start).ok_or(CHANGED)? as usize;
    let row = page.rows.partition_point(|r| r.end <= start);
    if !page.rows.get(row).is_some_and(|r| r.contains(&start)) {
        return Err(CHANGED.into());
    }
    let mut hash = blake3::Hasher::new();
    let end = (hit.bytes.end.min(page.end) - page.start) as usize;
    hash.update(page.text.as_bytes().get(start..end).ok_or(CHANGED)?);
    if hit.bytes.end > page.end {
        let suffix = load_page(path, stamp, page.end)?;
        if suffix.start != page.end {
            return Err(CHANGED.into());
        }
        let end = (hit.bytes.end - page.end) as usize;
        hash.update(suffix.text.as_bytes().get(..end).ok_or(CHANGED)?);
    }
    if hash.finalize() != hit.digest {
        return Err(CHANGED.into());
    }
    check_stamp(path, stamp)?;
    Ok((page, row))
}

/// Read complete original lines once, in disk order. Adjacent results share
/// the same buffer. Distant unmatched spans are skipped without reading them.
pub(super) fn extract(
    path: &Path,
    stamp: Stamp,
    hits: &[Hit],
    cancel: &AtomicBool,
) -> Result<String, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    let handle = open_snapshot(path, stamp)?;
    // Sparse matches often need just a short line after each seek. Avoid
    // prefetching an entire 128 KiB search block for each such line.
    let mut reader = BufReader::with_capacity(8 * 1024, handle.as_file());
    let mut output = Vec::new();
    let mut position = 0;
    for group in hits.chunk_by(|a, b| a.line == b.line) {
        let start = group[0].line_start;
        let gap = start.checked_sub(position).ok_or(CHANGED)?;
        if gap > 0 {
            // Check the preceding delimiter in case a same-size rewrite
            // changed the line boundary while preserving the timestamp.
            if gap <= reader.buffer().len() as u64 {
                reader.consume(gap as usize - 1);
            } else {
                reader
                    .seek(SeekFrom::Start(start - 1))
                    .map_err(|e| e.to_string())?;
            }
            if reader.fill_buf().map_err(|e| e.to_string())?.first() != Some(&b'\n') {
                return Err(CHANGED.into());
            }
            reader.consume(1);
            position = start;
        }
        if !output.is_empty() {
            output.push(b'\n');
        }
        let index = output.len();
        while position < stamp.len {
            if cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
            // Allow at most a leading BOM, a trailing CRLF and one extra
            // byte to tell an exact fit from an oversized unterminated line.
            let room = MAX_EXTRACT + 6 - output.len();
            if room == 0 {
                return Err(TOO_LONG.into());
            }
            let n = reader
                .by_ref()
                .take(BLOCK.min(room as u64))
                .read_until(b'\n', &mut output)
                .map_err(|e| e.to_string())?;
            if n == 0 || n as u64 > stamp.len - position {
                return Err(CHANGED.into());
            }
            position += n as u64;
            if output.last() == Some(&b'\n') {
                break;
            }
        }
        let raw = pages::decode(&output[index..], false).map_err(|e| e.to_string())?;
        let line = pages::line_body(raw);
        for hit in group {
            let a = hit.bytes.start.checked_sub(start).ok_or(CHANGED)? as usize;
            let b = hit.bytes.end.checked_sub(start).ok_or(CHANGED)? as usize;
            let value = line.get(a..b).ok_or(CHANGED)?;
            if blake3::hash(value.as_bytes()) != hit.digest {
                return Err(CHANGED.into());
            }
        }
        let bom = start == 0 && line.starts_with('\u{feff}');
        output.truncate(index + line.len());
        if bom {
            output.drain(..3);
        }
        if output.len() > MAX_EXTRACT {
            return Err(TOO_LONG.into());
        }
    }
    check_stamp(path, stamp)?;
    String::from_utf8(output).map_err(|_| CHANGED.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, File},
        io::Write,
    };

    fn find(path: &Path, query: &str, sensitive: bool) -> Result<Report, String> {
        let stamp = pages::current_stamp(path).unwrap();
        let progress = AtomicU64::new(0);
        let report = scan(
            path,
            query,
            sensitive,
            stamp,
            None,
            &AtomicBool::new(false),
            &progress,
        )?;
        if report.next.is_none() {
            assert_eq!(progress.load(Ordering::Relaxed), stamp.len);
        }
        Ok(report)
    }

    #[test]
    fn matches_split_utf8_bom_and_literal_unicode_case_with_original_offsets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("日志.txt");
        let mut body = String::from("\u{feff}开头\r\n");
        body.push_str(&"x".repeat(BLOCK as usize - 1 - body.len()));
        body.push_str("中🙂K[1]\r\n中🙂k[1] 中🙂k1");
        fs::write(&path, &body).unwrap();
        let stamp = pages::current_stamp(&path).unwrap();
        assert!(find(&path, "\u{feff}", false).unwrap().hits.is_empty());
        let initial = find(&path, "开头", true).unwrap().hits.remove(0);
        assert_eq!(initial.preview, "开头");
        assert_eq!(initial.bytes.start, 3);
        assert_eq!(jump(&path, stamp, &initial).unwrap().1, 0);
        let hits = find(&path, "中🙂k[1]", false).unwrap().hits;
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].line, 2);
        assert_eq!(hits[0].bytes.start, BLOCK - 1);
        assert_eq!(&hits[0].preview[hits[0].highlight.clone()], "中🙂K[1]");
        assert_eq!(hits[1].line, 3);
        assert_eq!(hits[1].preview, "中🙂k[1] 中🙂k1");
        for hit in &hits {
            let (page, row) = jump(&path, stamp, hit).unwrap();
            assert!(page.rows[row].contains(&((hit.bytes.start - page.start) as usize)));
        }
        let sensitive = find(&path, "中🙂k[1]", true).unwrap();
        assert_eq!(sensitive.hits.len(), 1);
        assert_eq!(sensitive.hits[0].bytes, hits[1].bytes);
        assert_eq!(fs::read_to_string(path).unwrap(), body);
    }

    #[test]
    fn over_editor_limit_without_a_newline_uses_short_previews() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.log");
        let mut file = File::create(&path).unwrap();
        let block = vec![b'-'; BLOCK as usize];
        for _ in 0..crate::storage::OPEN_LIMIT / BLOCK {
            file.write_all(&block).unwrap();
        }
        file.write_all(b"find-me").unwrap();
        drop(file);
        let hits = find(&path, "find-me", true).unwrap().hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].bytes.start, crate::storage::OPEN_LIMIT);
        assert_eq!(hits[0].line, 1);
        assert!(hits[0].preview.len() < 200);
    }

    #[test]
    fn repeated_matches_straddling_the_scan_limit_do_not_overlap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repeat.log");
        let prefix = BLOCK as usize - AFTER - 1;
        let body = "x".repeat(prefix) + "aaaaaaaaa" + &"y".repeat(AFTER) + "\r\naaa";
        fs::write(&path, &body).unwrap();
        let hits = find(&path, "aaa", true).unwrap().hits;
        let offsets: Vec<_> = hits.iter().map(|h| h.bytes.start as usize).collect();
        assert_eq!(
            offsets,
            vec![prefix, prefix + 3, prefix + 6, body.len() - 3]
        );
        assert_eq!(hits[3].line, 2);
    }

    #[test]
    fn long_query_spans_blocks_and_highlight_is_clipped_on_utf8_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long-query.log");
        let term = "记录🙂".repeat(500);
        let text =
            "-".repeat(BLOCK as usize - 1) + "\r\n" + &"-".repeat(BLOCK as usize - 701) + &term;
        fs::write(&path, &text).unwrap();
        let hit = find(&path, &term, true).unwrap().hits.remove(0);
        assert_eq!(hit.line, 2);
        assert_eq!(hit.bytes.start, 2 * BLOCK - 700);
        assert_eq!(hit.bytes.end, text.len() as u64);
        assert!(term.starts_with(&hit.preview[hit.highlight.clone()]));
        assert!(hit.preview.len() <= BEFORE + AFTER + 6);
        jump(&path, pages::current_stamp(&path).unwrap(), &hit).unwrap();
    }

    #[test]
    fn batches_resume_at_first_unreported_hit_with_line_and_context() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("many.log");
        let row = "请求 42 完成\r\n";
        fs::write(&path, row.repeat(MAX_HITS * 2)).unwrap();
        let first = find(&path, "42", true).unwrap();
        assert_eq!(first.hits.len(), MAX_HITS);
        let stamp = pages::current_stamp(&path).unwrap();
        let progress = AtomicU64::new(0);
        let second = scan(
            &path,
            "42",
            true,
            stamp,
            Some(first.next.unwrap()),
            &AtomicBool::new(false),
            &progress,
        )
        .unwrap();
        assert!(second.next.is_none());
        assert_eq!(second.hits.len(), MAX_HITS);
        assert_eq!(progress.load(Ordering::Relaxed), stamp.len);
        let last = first.hits.last().unwrap();
        let next = &second.hits[0];
        assert_eq!(last.line, MAX_HITS as u64);
        assert_eq!(next.line, last.line + 1);
        assert_eq!(next.bytes.start, last.bytes.start + row.len() as u64);
        assert_eq!(next.preview, "请求 42 完成");
        let subset = extract(&path, stamp, &second.hits[..2], &AtomicBool::new(false)).unwrap();
        assert_eq!(subset, "请求 42 完成\n请求 42 完成");
    }

    #[test]
    fn extract_reads_complete_matching_lines_once_and_skips_unmatched_spans() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("extract.log");
        let prefix = "前".repeat(BLOCK as usize);
        let suffix = "后".repeat(BLOCK as usize);
        let long = format!("{prefix}匹配 匹配{suffix}");
        let body = format!("\u{feff}匹配头\r\n{long}\r\n{prefix}\n忽略\n末尾匹配");
        fs::write(&path, &body).unwrap();
        let stamp = pages::current_stamp(&path).unwrap();
        let hits = find(&path, "匹配", true).unwrap().hits;
        assert_eq!(hits.len(), 4);
        let out = extract(&path, stamp, &hits, &AtomicBool::new(false)).unwrap();
        assert!(out == format!("匹配头\n{long}\n末尾匹配"));
        assert_eq!(
            extract(&path, stamp, &hits, &AtomicBool::new(true)).unwrap_err(),
            CANCELLED
        );
    }

    #[test]
    fn first_batch_counts_a_final_bare_cr_but_excludes_the_crlf_terminator() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("oversize.log");
        let mut file = File::create(&path).unwrap();
        let block = vec![b'x'; BLOCK as usize];
        for _ in 0..MAX_EXTRACT / block.len() {
            file.write_all(&block).unwrap();
        }
        file.write_all(b"\r").unwrap();
        drop(file);
        let stamp = pages::current_stamp(&path).unwrap();
        let report = find(&path, "x", true).unwrap();
        assert!(report.next.is_some());
        let result = extract(&path, stamp, &report.hits, &AtomicBool::new(false));
        assert!(matches!(result, Err(e) if e == TOO_LONG));

        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"\n")
            .unwrap();
        let stamp = pages::current_stamp(&path).unwrap();
        let hits = find(&path, "x", true).unwrap().hits;
        let text = extract(&path, stamp, &hits, &AtomicBool::new(false)).unwrap();
        assert_eq!(text.len(), MAX_EXTRACT);
        assert!(text.ends_with('x'));
    }

    #[test]
    fn cancellation_invalid_input_and_malformed_tail_never_report_success() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.txt");
        fs::write(&path, b"").unwrap();
        assert!(find(&path, "x", true).unwrap().hits.is_empty());
        for query in ["", "x\ny", &"x".repeat(MAX_QUERY + 1)] {
            assert!(find(&path, query, true).is_err());
        }
        let stamp = pages::current_stamp(&path).unwrap();
        let result = scan(
            &path,
            "x",
            true,
            stamp,
            None,
            &AtomicBool::new(true),
            &AtomicU64::new(0),
        );
        assert_eq!(result.unwrap_err(), CANCELLED);
        for bad in [0, 0xe7, 0xff] {
            let mut bytes = vec![b'-'; BLOCK as usize];
            bytes[0] = b'x';
            bytes.push(bad);
            fs::write(&path, bytes).unwrap();
            assert!(find(&path, "x", true).is_err());
        }
    }

    #[test]
    fn crossing_hit_is_rechecked_after_in_place_rewrite_and_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("changes.log");
        let body = "-".repeat(BLOCK as usize - 2) + "old";
        fs::write(&path, &body).unwrap();
        let stamp = pages::current_stamp(&path).unwrap();
        let time = fs::metadata(&path).unwrap().modified().unwrap();
        let hit = find(&path, "old", true).unwrap().hits.remove(0);
        let restore_time = || {
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(time)
                .unwrap()
        };
        // Only the byte in the second page changes.
        fs::write(&path, body.replace("old", "olx")).unwrap();
        restore_time();
        assert_eq!(pages::current_stamp(&path).unwrap(), stamp);
        assert!(jump(&path, stamp, &hit).is_err());
        let stale = extract(
            &path,
            stamp,
            std::slice::from_ref(&hit),
            &AtomicBool::new(false),
        );
        assert_eq!(stale.unwrap_err(), CHANGED);
        fs::rename(&path, dir.path().join("rotated.log")).unwrap();
        fs::write(&path, body).unwrap();
        restore_time();
        #[cfg(any(unix, windows))]
        assert!(jump(&path, stamp, &hit).is_err());
        fs::write(&path, b"short").unwrap();
        assert!(
            scan(
                &path,
                "old",
                true,
                stamp,
                None,
                &AtomicBool::new(false),
                &AtomicU64::new(0)
            )
            .is_err()
        );
    }
}
