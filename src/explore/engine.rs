//! On-demand, read-only search. The worker owns only immutable snapshots.
//! Folder searches prefer a live editor (including unsaved edits) over disk.
use super::*;
use regex::{Regex, RegexBuilder};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    ops::Range,
};

const MAX_ROWS: usize = 5000;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
const MAX_MARKS: usize = 16_384;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Literal,
    Regex,
    Keywords,
}

#[derive(Clone, Default)]
pub(super) struct Options {
    pub query: String,
    pub globs: String,
    pub mode: Mode,
    pub sensitive: bool,
    pub context: bool,
}

pub(super) struct Buffer {
    pub id: usize,
    pub revision: u64,
    pub name: String,
    pub doc: Document,
    pub body: Option<Rope>,
}

pub(super) struct Request {
    pub scope: Scope,
    pub options: Options,
    pub roots: Vec<PathBuf>,
    pub buffers: Vec<Buffer>,
    pub store: Arc<Store>,
    pub cancelled: Arc<AtomicBool>,
}

#[derive(Clone)]
pub(super) enum Version {
    Editor(usize, u64),
    Disk(String, String),
    Path,
}

pub(super) struct Source {
    pub title: String,
    pub path: Option<PathBuf>,
    pub version: Version,
}

pub(super) struct Hit {
    pub source: Arc<Source>,
    pub number: usize,
    pub start: usize,
    pub line: String,
    // Ranges are local UTF-8 byte offsets into the original, uncut line.
    pub spans: Vec<(Range<usize>, usize)>,
}

/// Rows from each root stay contiguous. Context lines belong to the same
/// group but do not contribute to its match count.
pub(super) struct Group {
    pub root: PathBuf,
    pub label: String,
    pub rows: Range<usize>,
    pub matches: usize,
    pub skipped: usize,
}

#[derive(Default)]
pub(super) struct Report {
    pub rows: Vec<Hit>,
    pub groups: Vec<Group>,
    pub matches: usize,
    pub skipped: usize,
    pub limited: bool,
    pub marks_limited: bool,
    marks: usize,
    bytes: usize,
}

impl Report {
    fn skip(&mut self) {
        self.skipped += 1;
        if let Some(group) = self.groups.last_mut() {
            group.skipped += 1;
        }
    }

    fn push(&mut self, hit: Hit) -> bool {
        self.bytes += hit.line.len();
        if self.rows.len() >= MAX_ROWS || self.bytes > MAX_BYTES {
            self.limited = true;
            return false;
        }
        let matched = usize::from(!hit.spans.is_empty());
        self.matches += matched;
        if let Some(group) = self.groups.last_mut() {
            group.rows.end += 1;
            group.matches += matched;
        }
        self.rows.push(hit);
        true
    }

    pub fn extract(&self) -> String {
        self.rows
            .iter()
            .filter(|h| !h.spans.is_empty())
            .map(|h| h.line.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Debug)]
pub(super) enum Invalid {
    Query,
    Keywords,
    FileFilter,
}

struct Matcher {
    expression: Regex,
    keywords: bool,
    include: Vec<Regex>,
    exclude: Vec<Regex>,
}

impl Matcher {
    fn new(opt: &Options) -> Result<Self, Invalid> {
        let pattern = match opt.mode {
            Mode::Regex => opt.query.clone(),
            Mode::Literal => regex::escape(&opt.query),
            Mode::Keywords => {
                let words = opt
                    .query
                    .split('|')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>();
                if words.is_empty() || words.len() > 6 {
                    return Err(Invalid::Keywords);
                }
                words
                    .iter()
                    .map(|s| format!("({})", regex::escape(s)))
                    .collect::<Vec<_>>()
                    .join("|")
            }
        };
        let expression = RegexBuilder::new(&pattern)
            .case_insensitive(!opt.sensitive)
            .size_limit(2 * 1024 * 1024)
            .build()
            .map_err(|_| Invalid::Query)?;
        let mut me = Self {
            expression,
            keywords: opt.mode == Mode::Keywords,
            include: vec![],
            exclude: vec![],
        };
        for (i, item) in opt
            .globs
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .enumerate()
        {
            if i >= 32 || item == "!" {
                return Err(Invalid::FileFilter);
            }
            let (list, item) = if let Some(pattern) = item.strip_prefix('!') {
                (&mut me.exclude, pattern)
            } else {
                (&mut me.include, item)
            };
            // Slashless masks match a basename. A trailing slash excludes
            // a directory and all descendants, even under a nested root.
            let item = item.replace('\\', "/");
            let wildcard = if item.contains('/') { ".*" } else { "[^/]*" };
            let pattern = regex::escape(&item)
                .replace("\\*", wildcard)
                .replace("\\?", "[^/]");
            let suffix = if item.ends_with('/') { "" } else { "$" };
            list.push(
                Regex::new(&format!("(?i)(^|/){pattern}{suffix}"))
                    .map_err(|_| Invalid::FileFilter)?,
            );
        }
        Ok(me)
    }

    fn allowed(&self, path: &str, dir: bool) -> bool {
        !self.exclude.iter().any(|re| re.is_match(path))
            && (dir || self.include.is_empty() || self.include.iter().any(|re| re.is_match(path)))
    }

    fn matches(&self, text: &str, report: &mut Report) -> Vec<(Range<usize>, usize)> {
        let mut ranges = vec![];
        let mut record = |range, color| {
            if ranges.len() >= 128 || (report.marks >= MAX_MARKS && !ranges.is_empty()) {
                report.marks_limited = true;
                return false;
            }
            report.marks += 1;
            ranges.push((range, color));
            true
        };
        // Only keyword coloring needs the individual capture groups.
        if self.keywords {
            for hit in self.expression.captures_iter(text) {
                let Some(found) = hit.get(0) else { continue };
                let color = hit.iter().skip(1).position(|m| m.is_some()).unwrap_or(0);
                if !record(found.range(), color) {
                    break;
                }
            }
        } else {
            for found in self.expression.find_iter(text) {
                if !record(found.range(), 0) {
                    break;
                }
            }
        }
        ranges
    }

    fn scan(
        &self,
        text: &str,
        source: Arc<Source>,
        options: &Options,
        stop: &AtomicBool,
        report: &mut Report,
    ) {
        let context = if options.context { 2 } else { 0 };
        // Borrow preceding lines until a nearby hit actually needs them.
        let mut before = VecDeque::<(usize, usize, &str)>::new();
        let mut after = 0;
        let mut start = 0;
        for (i, line) in text.split_terminator('\n').enumerate() {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let spans = self.matches(line, report);
            if !spans.is_empty() || after > 0 {
                let hit = Hit {
                    source: source.clone(),
                    number: i + 1,
                    start,
                    line: line.to_owned(),
                    spans,
                };
                if !hit.spans.is_empty() {
                    while let Some((number, start, line)) = before.pop_front() {
                        if !report.push(Hit {
                            source: source.clone(),
                            number,
                            start,
                            line: line.to_owned(),
                            spans: vec![],
                        }) {
                            return;
                        }
                    }
                    after = context;
                } else {
                    after -= 1;
                }
                if !report.push(hit) {
                    return;
                }
            } else if context != 0 {
                if before.len() == context {
                    before.pop_front();
                }
                before.push_back((i + 1, start, line));
            }
            start += line.len() + 1;
        }
    }
}

fn file_source(path: &Path, version: Version) -> Arc<Source> {
    Arc::new(Source {
        title: menus::display_path(path),
        path: Some(path.to_owned()),
        version,
    })
}

fn read_disk(store: &Store, path: &Path, doc: Option<&Document>) -> Option<(Arc<Source>, String)> {
    if store.is_internal(path) {
        return None;
    }
    let (doc, text) = match doc {
        Some(doc) => storage::restore_clean(doc).ok()?,
        None => storage::read(path).ok()?,
    };
    // Refuse a file moved beneath a link after enumeration.
    if storage::path_key(doc.path.as_deref()?) != storage::path_key(path) {
        return None;
    }
    let source = file_source(path, Version::Disk(doc.fingerprint?, doc.encoding));
    Some((source, text))
}

impl Request {
    pub fn run(self) -> Result<Report, Invalid> {
        let matcher = Matcher::new(&self.options)?;
        let mut report = Report::default();
        let stopped = || self.cancelled.load(Ordering::Relaxed);
        let scan = |buffer: &Buffer, report: &mut Report| {
            let input = if let Some(rope) = &buffer.body {
                if rope.len() > MAX_BYTES {
                    report.skip();
                    return;
                }
                let source = Arc::new(Source {
                    title: buffer.name.clone(),
                    path: buffer.doc.path.clone(),
                    version: Version::Editor(buffer.id, buffer.revision),
                });
                Some((source, rope.to_string()))
            } else {
                buffer
                    .doc
                    .path
                    .as_deref()
                    .and_then(|path| read_disk(&self.store, path, Some(&buffer.doc)))
            };
            if let Some((source, text)) = input {
                matcher.scan(&text, source, &self.options, &self.cancelled, report);
            } else {
                report.skip();
            }
        };
        if matches!(self.scope, Scope::Lines | Scope::Open) {
            for buffer in &self.buffers {
                if stopped() || report.limited {
                    break;
                }
                if matcher.allowed(&buffer.name.replace('\\', "/"), false) {
                    scan(buffer, &mut report);
                }
            }
            return Ok(report);
        }

        let live = self
            .buffers
            .iter()
            .filter_map(|buf| Some((storage::path_key(buf.doc.path.as_deref()?), buf)))
            .collect::<HashMap<_, _>>();
        let mut roots = self.roots.iter();
        let hints = ui::path_hints(self.roots.iter().map(PathBuf::as_path));
        // Restored roots may use directory aliases or trailing separators.
        // Resolve ownership before scanning a parent, but keep the original
        // labels and resolve each root again when it is actually visited.
        let explicit_roots = self
            .roots
            .iter()
            .take_while(|_| self.roots.len() > 1 && !stopped())
            .filter_map(|root| storage::canonical(root).ok())
            .map(|dir| storage::path_key(&dir))
            .collect::<HashSet<_>>();
        let mut pending = Vec::new();
        let mut seen = HashSet::new();
        let mut budget = MAX_ENTRIES;
        while !stopped() && !report.limited {
            let (folder, explicit) = if let Some(path) = pending.pop() {
                (path, false)
            } else {
                let Some(root) = roots.next() else { break };
                if self.roots.len() > 1 {
                    let mut label = root
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| menus::display_path(root));
                    if let Some(hint) = hints.get(root.as_path()) {
                        label = format!("{hint} · {label}");
                    }
                    let start = report.rows.len();
                    report.groups.push(Group {
                        root: root.clone(),
                        label,
                        rows: start..start,
                        matches: 0,
                        skipped: 0,
                    });
                }
                (root.clone(), true)
            };
            let Ok(dir) = storage::canonical(&folder) else {
                report.skip();
                continue;
            };
            // An explicitly selected root may be a link. An enumerated child
            // must still resolve to itself when we reach it in the traversal.
            if !explicit && dir != folder {
                report.skip();
                continue;
            }
            if !seen.insert(dir.clone()) {
                continue;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                report.skip();
                continue;
            };
            let child_start = pending.len();
            let mut files = vec![];
            for entry in entries {
                if stopped() {
                    return Ok(report);
                }
                if budget == 0 {
                    report.limited = true;
                    break;
                }
                budget -= 1;
                let Ok(entry) = entry else {
                    report.skip();
                    continue;
                };
                let Ok(kind) = entry.file_type() else {
                    report.skip();
                    continue;
                };
                if kind.is_symlink() || !(kind.is_file() || kind.is_dir()) {
                    continue;
                }
                #[cfg(windows)]
                if kind.is_dir() {
                    use std::os::windows::fs::MetadataExt;
                    // Directory junctions can be reported as directories, not links.
                    if !entry
                        .metadata()
                        .is_ok_and(|m| m.file_attributes() & 0x400 == 0)
                    {
                        report.skip();
                        continue;
                    }
                }
                let path = entry.path();
                let mut label = menus::display_path(&path).replace('\\', "/");
                if kind.is_dir() {
                    label.push('/');
                }
                if !matcher.allowed(&label, kind.is_dir()) {
                    continue;
                }
                if kind.is_dir() {
                    // Search nested roots in their own turn, irrespective of
                    // the order of the parent and child in the sidebar.
                    if self.roots.len() == 1 || !explicit_roots.contains(&storage::path_key(&path))
                    {
                        pending.push(path);
                    }
                } else {
                    files.push(path);
                }
            }
            pending[child_start..].sort_unstable_by(|a, b| b.cmp(a));
            files.sort_unstable();
            for path in files {
                if stopped() || report.rows.len() >= MAX_ROWS || report.bytes > MAX_BYTES {
                    if !stopped() {
                        report.limited = true;
                    }
                    break;
                }
                if self.scope == Scope::Names {
                    let line = menus::display_path(&path).replace('\\', "/");
                    let offset = if self.options.query.contains('/') {
                        0
                    } else {
                        line.rfind('/').map_or(0, |sep| sep + 1)
                    };
                    let mut spans = matcher.matches(&line[offset..], &mut report);
                    for (span, _) in &mut spans {
                        span.start += offset;
                        span.end += offset;
                    }
                    if spans.is_empty() || self.store.is_internal(&path) {
                        continue;
                    }
                    if !report.push(Hit {
                        source: file_source(&path, Version::Path),
                        number: 0,
                        start: 0,
                        line,
                        spans,
                    }) {
                        break;
                    }
                } else if !live.is_empty()
                    && let Some(buf) = live.get(&storage::path_key(&path))
                {
                    scan(buf, &mut report);
                } else if let Some((source, text)) = read_disk(&self.store, &path, None) {
                    matcher.scan(&text, source, &self.options, &self.cancelled, &mut report);
                } else {
                    report.skip();
                }
            }
        }
        Ok(report)
    }
}
