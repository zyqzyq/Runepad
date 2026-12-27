//! Bridge user-selected search hits to normal tab activation and file loading.
use super::*;
use component::input::RopeExt;
use engine::{Hit, Source};
use std::ops::Range;

#[derive(Clone, Copy)]
pub(super) struct Location {
    pub line: usize,
    pub column: usize,
}

pub(super) struct Jump {
    source: Arc<Source>,
    location: Option<Location>,
    range: Range<usize>,
    when: Instant,
}

fn split_pos(s: &str) -> Option<(&str, usize)> {
    let (path, digits) = s.rsplit_once(':')?;
    Some((path, digits.parse::<u32>().ok()?.saturating_sub(1) as usize))
}

pub(super) fn parse(token: &str) -> Option<(PathBuf, Option<Location>)> {
    let value = token
        .trim()
        .trim_matches(['"', '\'', '(', ')', '[', ']', ',', ';'])
        .trim_end_matches(':');
    if value.is_empty()
        || value
            .strip_prefix(['\\', '/'])
            .is_some_and(|p| p.starts_with(['\\', '/']))
        || value.contains("://")
        || value.contains(['\n', '\r', '\0'])
    {
        return None;
    }
    let (path, location) = match split_pos(value) {
        Some((path, last)) => match split_pos(path) {
            Some((path, line)) => (path, Some(Location { line, column: last })),
            None => (
                path,
                Some(Location {
                    line: last,
                    column: 0,
                }),
            ),
        },
        None => (value, None),
    };
    let path = path.trim_matches(['"', '\'']);
    if path.is_empty() {
        return None;
    }
    #[cfg(unix)]
    let path = path.replace('\\', "/");
    let path = PathBuf::from(path);
    // A drive-relative path could otherwise use the process's per-drive
    // current directory instead of one of the explicitly selected roots.
    #[cfg(windows)]
    if !path.is_absolute()
        && (path.has_root()
            || matches!(
                path.components().next(),
                Some(std::path::Component::Prefix(_))
            ))
    {
        return None;
    }
    Some((path, location))
}

fn token_at_cursor(state: &EditorState) -> Option<String> {
    let selected = state.selected_range();
    if !selected.is_empty() {
        return (selected.len() <= 4096).then(|| state.selected_text().to_string());
    }
    let text = state.text();
    let cursor = state.cursor();
    let row = text.offset_to_point(cursor).row;
    let start = text.line_start_offset(row);
    let end = text.line_end_offset(row);
    if end - start > 8192 {
        return None;
    }
    let line = text.slice(start..end).to_string();
    let is_break = |ch: char| {
        ch.is_whitespace() || matches!(ch, '(' | ')' | '[' | ']' | '\'' | '"' | ',' | ';')
    };
    let pos = cursor.saturating_sub(start).min(line.len());
    let left = line[..pos]
        .rfind(is_break)
        .map_or(0, |n| line.ceil_char_boundary(n + 1));
    let right = line[pos..].find(is_break).map_or(line.len(), |n| pos + n);
    Some(line[left..right].to_owned())
}

pub(super) fn candidates(path: PathBuf, bases: Vec<PathBuf>, store: &Store) -> Vec<PathBuf> {
    // Joining to a verbatim Windows base can normalize away ".." before
    // storage::canonical sees it. Apply the same rule to the original input.
    if path
        .components()
        .any(|part| part == std::path::Component::ParentDir)
    {
        return Vec::new();
    }
    let names = if path.is_absolute() {
        vec![path]
    } else {
        bases.into_iter().map(|p| p.join(&path)).collect()
    };
    let mut found = vec![];
    for name in names {
        if let Ok(resolved) = storage::canonical(&name)
            && resolved.is_file()
            && !store.is_internal(&resolved)
            && !found.contains(&resolved)
        {
            found.push(resolved);
        }
    }
    found
}

// Windows recent entries and restored tabs may use ordinary paths, while
// disk reads resolve to verbatim paths. Never probe the disk on activation.
fn matches_path(candidate: Option<&Path>, target: &Path) -> bool {
    candidate.is_some_and(|p| {
        p == target || (cfg!(windows) && storage::path_key(p) == storage::path_key(target))
    })
}

impl Workspace {
    pub(crate) fn cancel_location_request(&mut self) {
        self.explore.location_request += 1;
        self.explore.jump = None;
    }

    pub(crate) fn open_quick_path(
        &mut self,
        path: PathBuf,
        line: Option<(usize, usize)>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.explore.visible() || !self.can_explore(w, cx) {
            return;
        }
        self.cancel_location_request();
        let source = Arc::new(Source {
            title: menus::display_path(&path),
            path: Some(path),
            version: Version::Path,
        });
        let location = line.map(|(line, column)| Location {
            line: line.saturating_sub(1),
            column: column.saturating_sub(1),
        });
        self.open_source(source, location, 0..0, w, cx);
    }

    pub(crate) fn open_path_at_cursor(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.explore.visible() || !self.can_explore(w, cx) {
            return;
        }
        let tab = &self.tabs[self.layout.active];
        let editor = tab.editor.read(cx);
        let (id, rev, range) = (tab.id, tab.revision, editor.selected_range());
        let Some((path, location)) = token_at_cursor(editor).and_then(|s| parse(&s)) else {
            return self.warn(
                self.tr(
                    "请选中文件路径，可附加行号和列号。",
                    "Select a file path, optionally with line and column.",
                )
                .into(),
                cx,
            );
        };
        let mut bases = self.root_paths();
        if let Some(dir) = tab.doc.path.as_deref().and_then(Path::parent) {
            bases.insert(0, dir.to_owned());
        }
        self.cancel_location_request();
        let request = self.explore.location_request;
        let store = self.store.clone();
        let job = cx.background_spawn(async move { candidates(path, bases, &store) });
        cx.spawn_in(w, async move |weak, cx| {
            let choices = job.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if s.explore.location_request != request
                    || !s.can_explore(w, cx)
                    || !s.tabs.get(s.layout.active).is_some_and(|t| {
                        t.id == id
                            && t.revision == rev
                            && t.editor.read(cx).selected_range() == range
                    })
                {
                    return;
                }
                if choices.is_empty() {
                    return s.warn(
                        s.tr(
                            "未找到本地文件。请检查路径或添加所在目录。",
                            "No local file found. Check the path or add its parent folder.",
                        )
                        .into(),
                        cx,
                    );
                }
                if choices.len() == 1 {
                    return s.open_source(
                        Arc::new(Source {
                            title: menus::display_path(&choices[0]),
                            path: Some(choices[0].clone()),
                            version: Version::Path,
                        }),
                        location,
                        0..0,
                        w,
                        cx,
                    );
                }
                s.show_explore(Scope::Names, w, cx);
                let note = s.tr(
                    "多个文件匹配，请选择完整路径。",
                    "Multiple matches. Choose a path.",
                );
                if let Some(p) = &mut s.explore.panel {
                    p.location = location.or(Some(Location { line: 0, column: 0 }));
                    p.note = Some(note);
                    p.report.rows = choices
                        .into_iter()
                        .map(|path| {
                            let line = menus::display_path(&path);
                            Arc::new(Hit {
                                source: Arc::new(Source {
                                    title: line.clone(),
                                    path: Some(path),
                                    version: Version::Path,
                                }),
                                number: 0,
                                start: 0,
                                line,
                                spans: vec![],
                            })
                        })
                        .collect();
                    p.rebuild_rows();
                }
            });
        })
        .detach();
    }

    pub(super) fn choose_result(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        self.open_result_at(index, 0, w, cx);
    }

    pub(super) fn open_result_at(
        &mut self,
        index: usize,
        occurrence: usize,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !self.can_explore(w, cx) {
            return;
        }
        let Some(p) = &mut self.explore.panel else {
            return;
        };
        let Some(&row) = p.rows.get(index) else {
            return;
        };
        let ResultRow::Hit(hit_index) = row else {
            let (collapsed, group) = if let ResultRow::Folder(i) = row {
                (&mut p.collapsed, i)
            } else if let ResultRow::File { first, .. } = row {
                (&mut p.folded_files, first)
            } else {
                return;
            };
            if !collapsed.remove(&group) {
                collapsed.insert(group);
            }
            p.rebuild_rows();
            p.selected = index;
            p.visited = None;
            p.query.focus_handle(cx).focus(w, cx);
            p.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            cx.notify();
            return;
        };
        let Some(hit) = p.report.rows.get(hit_index) else {
            return;
        };
        let source = hit.source.clone();
        let range = hit
            .spans
            .get(occurrence)
            .map_or(hit.start..hit.start, |(m, _)| {
                hit.start + m.start..hit.start + m.end
            });
        let location = p.location;
        p.selected = index;
        p.visited = Some((hit_index, occurrence));
        p.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        self.explore.stash();
        cx.notify();
        self.open_source(source, location, range, w, cx);
    }

    fn open_source(
        &mut self,
        source: Arc<Source>,
        location: Option<Location>,
        range: Range<usize>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.explore.jump = None;
        let index = match source.version {
            Version::Editor(id, rev) => {
                let Some(i) = self
                    .tabs
                    .iter()
                    .position(|t| t.id == id && t.revision == rev)
                else {
                    self.focus_before_open(w, cx);
                    return self.warn(
                        self.tr(
                            "文档已更改，请重新搜索。",
                            "Document changed. Search again.",
                        )
                        .into(),
                        cx,
                    );
                };
                Some(i)
            }
            _ => source.path.as_deref().and_then(|p| {
                self.tabs
                    .iter()
                    .position(|t| matches_path(t.doc.path.as_deref(), p))
            }),
        };
        self.explore.jump = if location.is_some() || !matches!(source.version, Version::Path) {
            Some(Jump {
                source: source.clone(),
                location,
                range,
                when: Instant::now(),
            })
        } else {
            None
        };
        if let Some(i) = index {
            self.activate(i, w, cx);
        } else if let Some(path) = &source.path {
            self.focus_before_open(w, cx);
            self.open_batch(
                vec![path.clone()],
                Vec::new(),
                Some(self.explore.location_request),
                w,
                cx,
            );
        }
    }

    // Applied after activation, or after a deferred tab body has arrived.
    // Never select stale byte offsets in newer text.
    pub(crate) fn finish_explore_jump(&mut self, cx: &mut Cx) {
        let Some(jump) = &self.explore.jump else {
            return;
        };
        let Some(tab) = self.tabs.get(self.layout.active) else {
            return;
        };
        let target = match jump.source.version {
            Version::Editor(id, _) => id == tab.id,
            _ => jump
                .source
                .path
                .as_ref()
                .is_some_and(|p| matches_path(tab.doc.path.as_deref(), p)),
        };
        if !target || jump.when.elapsed() > Duration::from_secs(15) || self.composing(cx) {
            self.explore.jump = None;
            return;
        }
        if tab.awaiting_restore() {
            return;
        }
        let Some(jump) = self.explore.jump.take() else {
            return;
        };
        if tab.placeholder() {
            return;
        }
        let valid = match &jump.source.version {
            Version::Editor(_, rev) => tab.revision == *rev,
            Version::Disk(hash, encoding) => {
                !tab.dirty
                    && tab.doc.fingerprint.as_ref() == Some(hash)
                    && tab.doc.encoding == *encoding
            }
            Version::Path => true,
        };
        if !valid {
            return self.warn(
                self.tr("文件已更改，请重新搜索。", "File changed. Search again.")
                    .into(),
                cx,
            );
        }
        tab.editor.update(cx, |s, cx| {
            let text = s.text();
            let range = if let Some(pos) = jump.location {
                let row = pos.line.min(text.lines_len().saturating_sub(1));
                let col = text
                    .offset_to_offset_utf16(text.line_start_offset(row))
                    .saturating_add(pos.column);
                let at = text.offset_utf16_to_offset(
                    col.min(text.offset_to_offset_utf16(text.line_end_offset(row))),
                );
                at..at
            } else {
                jump.range
            };
            if range.end <= text.len()
                && text.is_char_boundary(range.start)
                && text.is_char_boundary(range.end)
            {
                s.unfold_at(text.offset_to_position(range.start), cx);
                s.set_selected_range(range, cx);
            }
        });
    }
}
