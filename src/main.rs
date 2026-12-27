#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![deny(unsafe_code)]

mod changes;
mod checkpoint;
mod desk;
mod explore;
mod files;
mod icons;
mod instance;
mod local_history;
#[cfg(feature = "bench")]
mod measure;
mod menus;
mod navigator;
mod preferences;
mod previewer;
mod search;
mod session;
mod settings;
mod sidebar;
mod storage;
mod transform;
mod tree_actions;
mod ui;
#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests;
mod watch;
mod word_count;

use gpui_kit::{
    component::{
        self, ActiveTheme, Theme, ThemeMode, TitleBar,
        input::{EditorState, InputEvent, Position, Rope, RopeExt},
    },
    *,
};
use session::{Layout, Mode, Saved, Snapshot, Store};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use storage::Document;

type Cx<'a> = Context<'a, Workspace>;
const LARGE: usize = 1024 * 1024;

// Keep mixed Chinese/Latin lines on the Windows UI typeface before falling
// back to other system fonts. Prewrap and paint must use the same face.
fn ui_font(family: SharedString) -> Font {
    let face = font(family);
    #[cfg(windows)]
    let face = {
        static FALLBACKS: std::sync::LazyLock<FontFallbacks> = std::sync::LazyLock::new(|| {
            FontFallbacks::from_fonts(vec!["Microsoft YaHei UI".into()])
        });
        Font {
            fallbacks: Some(FALLBACKS.clone()),
            ..face
        }
    };
    face
}

// A clean reference may not have been opened in this process yet. Persist
// its original view with that reference, never the empty editor's offsets.
struct DeferredView {
    position: (u32, u32),
    view: Option<session::ViewState>,
}

struct Tab {
    id: usize,
    header_focus: FocusHandle,
    tools: desk::TabTools,
    changes: changes::Marks,
    transform_request: u64,
    scratch: Option<session::Scratch>,
    search: Option<search::Panel>,
    commands: search::Commands,
    doc: Document,
    editor: Entity<EditorState>,
    pending_restore: Option<DeferredView>,
    dirty: bool,
    baseline: Option<Rope>,
    revision: u64,
    // A discard can revoke queued writes without changing the editor text.
    discard_generation: u64,
    saving: bool,
    pending_close: Option<Task<()>>,
    words: Option<usize>,
    counter: word_count::Counter,
    _events: [Subscription; 3],
    save_point_check: Option<Task<()>>,
}

impl Tab {
    fn awaiting_restore(&self) -> bool {
        self.pending_restore.is_some()
    }

    // A missing clean reference has no body. A recovered draft may also lack
    // a fingerprint, but must stay editable, even when deliberately empty.
    fn placeholder(&self) -> bool {
        self.awaiting_restore()
            || (!self.dirty && self.doc.path.is_some() && self.doc.fingerprint.is_none())
    }

    // A close can beat the debounced file watcher. Keep the open copy if
    // the last known file is gone, unreadable or has just been truncated.
    fn disk_check(&self, cx: &App) -> Option<(&Path, bool)> {
        if !self.dirty
            && !self.awaiting_restore()
            && self.doc.fingerprint.is_some()
            && let Some(path) = self.doc.path.as_deref()
        {
            return Some((path, self.editor.read(cx).text().len() > 0));
        }
        None
    }

    fn keep_missing(&mut self) {
        self.dirty = true;
        self.baseline = None;
        self.revision += 1;
    }

    #[cfg(any(feature = "bench", all(test, feature = "ui-tests")))]
    fn protect_missing(&mut self, cx: &App) {
        if let Some((path, nonempty)) = self.disk_check(cx)
            && !has_disk_copy(path, nonempty)
        {
            self.keep_missing();
        }
    }

    fn name(&self) -> String {
        self.doc
            .path
            .as_ref()
            .map(|p| p.file_name().unwrap_or(p.as_os_str()))
            .map(|n| n.to_string_lossy().into_owned())
            .or_else(|| self.scratch.as_ref().map(|m| m.name.clone()))
            .unwrap_or_default()
    }
    fn display_location(&self) -> String {
        self.doc
            .path
            .as_deref()
            .map(menus::display_path)
            .unwrap_or_else(|| self.name())
    }

    fn saved(&self, cx: &App) -> Saved<Rope> {
        let editor = self.editor.read(cx);
        let position = self.pending_restore.as_ref().map_or_else(
            || {
                // Session columns count Unicode scalars. Avoid scanning long
                // line prefixes in the foreground on every checkpoint.
                use component::input::RopeExt;
                let text = editor.text();
                let cursor = editor.cursor();
                let row = text.offset_to_point(cursor).row;
                let column = text.byte_to_char_idx(cursor)
                    - text.byte_to_char_idx(text.line_start_offset(row));
                (row as u32, column as u32)
            },
            |saved| saved.position,
        );
        Saved {
            doc: self.doc.clone(),
            draft: self.dirty.then(|| editor.text().clone()),
            position,
        }
    }
}

fn has_disk_copy(path: &Path, nonempty: bool) -> bool {
    use std::io::Read;
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file() || (nonempty && meta.len() == 0) {
        return false;
    }
    let tiny = nonempty && matches!(meta.len(), 2 | 3);
    // Metadata on Windows can still succeed while another program has
    // exclusive access, even when the file is no longer readable.
    if !cfg!(windows) && !tiny {
        return true;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    if !tiny {
        return true;
    }
    // A writer can leave just the signature behind between truncation and
    // the watch event. Match the decoder's definition of an empty file.
    let mut bytes = [0; 3];
    let body = &mut bytes[..meta.len() as usize];
    file.read_exact(body).is_ok()
        && encoding_rs::Encoding::for_bom(body).is_none_or(|(_, len)| len != body.len())
}

fn language(path: Option<&Path>) -> &'static str {
    match path
        .and_then(Path::extension)
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "rs" => "rust",
        "sql" | "ddl" | "dml" => "sql",
        "sh" | "bash" | "zsh" => "bash",
        "xml" | "xsd" | "xsl" | "svg" => "xml",
        "ini" | "cfg" => "ini",
        "properties" => "properties",
        "java" => "java",
        "go" => "go",
        "js" | "jsx" | "cjs" | "mjs" => "javascript",
        "ts" | "cts" | "mts" => "typescript",
        "tsx" => "tsx",
        "py" => "python",
        "md" | "markdown" => "markdown",
        "yaml" | "yml" => "yaml",
        "json" | "jsonc" => "json",
        "toml" => "toml",
        "html" | "htm" => "html",
        "css" => "css",
        _ => "text",
    }
}

fn document_language(
    doc: &Document,
    scratch: Option<&session::Scratch>,
    size: usize,
) -> &'static str {
    if doc.large_on_disk || size >= LARGE {
        return "text";
    }
    syntax_language(doc.path.as_deref(), scratch)
}

fn syntax_language(path: Option<&Path>, scratch: Option<&session::Scratch>) -> &'static str {
    let Some(meta) = scratch.filter(|_| path.is_none()) else {
        return language(path);
    };
    let detected = language(Some(Path::new(&meta.name)));
    match meta.language.as_str() {
        "javascript" if matches!(detected, "typescript" | "tsx") => detected,
        "javascript" => "javascript",
        "json" => "json",
        "markdown" => "markdown",
        "python" => "python",
        "yaml" => "yaml",
        _ => detected,
    }
}

struct Workspace {
    layout: Layout,
    editor_font: SharedString,
    tabs: Vec<Tab>,
    word_count: Option<word_count::Job>,
    next_id: usize,
    next_scratch: u64,
    store: Arc<Store>,
    checkpoints: checkpoint::Checkpoints,
    checkpoint_error: Option<String>,
    pending_save: Option<PathBuf>,
    native_dialog: bool,
    tree: sidebar::Tree,
    explore: explore::Explore,
    previewer: previewer::Previewer,
    closed_paths: Vec<PathBuf>,
    history: local_history::History,
    file_action: bool,
    file_epoch: u64,
    building_tabs: Option<async_channel::Receiver<()>>,
    watch: watch::Monitor,
    _bounds: Subscription,
    _visibility: Subscription,
    tab_scroll: ScrollHandle,
    tab_captions: ui::CaptionCache,
    tab_area_width: Pixels,
    tab_keyboard_focus: Option<WeakFocusHandle>,
    tab_arrows: (bool, bool),
    title_menu: Option<ui::TitleMenu>,
    navigator: Option<navigator::Navigator>,
    find_history: search::FindHistory,
    focus_mode: bool,
    notice: Option<String>,
    loading: bool,
    _appearance: Subscription,
}

impl Workspace {
    fn new(
        store: Arc<Store>,
        layout: Layout,
        startup: Task<files::Startup>,
        instance: instance::Instance,
        urls: async_channel::Receiver<Vec<PathBuf>>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Self {
        w.set_window_title("Runepad");
        let weak = cx.weak_entity();
        w.on_window_should_close(cx, move |w, cx| {
            weak.update(cx, |this, cx| this.request_exit(w, cx))
                .unwrap_or(false)
        });
        // Native notify callbacks cannot wake GPUI's deterministic test
        // scheduler. File watching and instance forwarding have real IO tests.
        if !cfg!(test) {
            instance.listen(w, cx);
        }
        cx.spawn_in(w, async move |weak, cx| {
            while let Ok(paths) = urls.recv().await {
                while let Ok(true) = weak.update_in(cx, |this, w, cx| {
                    if this.loading || this.native_dialog || this.composing(cx) {
                        return true;
                    }
                    w.activate_window();
                    this.open(paths.clone(), w, cx);
                    false
                }) {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                }
            }
        })
        .detach();
        let mut this = Self::empty(store, layout, w, cx);
        this.startup(startup, w, cx);
        this
    }

    fn empty(store: Arc<Store>, layout: Layout, w: &mut Window, cx: &mut Cx) -> Self {
        let appearance = cx.observe_window_appearance(w, |this, w, cx| {
            if this.layout.mode == Mode::System {
                this.apply_theme(w, cx);
            }
        });
        let bounds = cx.observe_window_bounds(w, |this, w, cx| this.record_bounds(w, cx));
        let visibility = cx.observe_window_visibility(w, |this, visibility, _, cx| {
            if !visibility.is_visible() {
                this.checkpoint_on_hide(cx);
            }
        });
        // Reserve all existing labels first. Older sessions may mix tabs with
        // and without names, in any order after dragging or closing tabs.
        let next_scratch = layout
            .scratch
            .values()
            .filter_map(|meta| match meta.name.as_str() {
                "未命名" | "Untitled" => Some(0),
                name => name
                    .strip_prefix("未命名-")
                    .or_else(|| name.strip_prefix("Untitled-"))?
                    .parse::<u32>()
                    .ok(),
            })
            .max()
            .map_or(0, |n| u64::from(n) + 1);
        let mut this = Self {
            _bounds: bounds,
            _visibility: visibility,
            watch: Default::default(),
            notice: store.take_notice(),
            store,
            editor_font: Self::resolve_font(&layout, cx),
            layout,
            tabs: vec![],
            word_count: None,
            next_id: 0,
            next_scratch,
            checkpoints: Default::default(),
            checkpoint_error: None,
            pending_save: None,
            native_dialog: false,
            tree: Default::default(),
            explore: Default::default(),
            previewer: Default::default(),
            closed_paths: Vec::new(),
            history: Default::default(),
            file_action: false,
            file_epoch: 0,
            building_tabs: None,
            tab_scroll: ScrollHandle::new(),
            tab_captions: Default::default(),
            tab_area_width: Pixels::ZERO,
            tab_keyboard_focus: None,
            tab_arrows: (false, false),
            title_menu: None,
            navigator: None,
            find_history: Default::default(),
            focus_mode: false,
            loading: true,
            _appearance: appearance,
        };
        this.record_bounds(w, cx);
        this.apply_theme(w, cx);
        this
    }

    fn apply_theme(&self, w: &mut Window, cx: &mut Cx) {
        match self.layout.mode {
            Mode::System => Theme::sync_system_appearance(Some(w), cx),
            Mode::Light => Theme::change(ThemeMode::Light, Some(w), cx),
            Mode::Dark => Theme::change(ThemeMode::Dark, Some(w), cx),
        }
        self.color_syntax(cx);
    }

    fn append(
        &mut self,
        doc: Document,
        text: String,
        dirty: bool,
        restored: Option<(usize, (u32, u32))>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.append_prepared(doc, text.into(), dirty, restored, w, cx);
    }

    fn build_tab(
        &mut self,
        doc: Document,
        text: SharedString,
        dirty: bool,
        restored: Option<(usize, (u32, u32))>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Tab {
        self.next_id += 1;
        let id = self.next_id;
        let pos = restored.map_or((0, 0), |(_, p)| p);
        let scratch = doc.path.is_none().then(|| {
            restored
                .and_then(|(index, _)| self.layout.scratch.remove(&index))
                .filter(session::Scratch::valid)
                .unwrap_or_else(|| {
                    let prefix = self.tr("未命名", "Untitled");
                    let number = self.next_scratch;
                    self.next_scratch += 1;
                    session::Scratch {
                        name: if number == 0 {
                            prefix.into()
                        } else {
                            format!("{prefix}-{number}")
                        },
                        language: String::new(),
                    }
                })
        });
        let tools = desk::TabTools::from_session(
            restored.and_then(|(i, _)| self.layout.tab_tools.remove(&i)),
        );
        let lang = tools.language(&doc, scratch.as_ref(), text.len());
        let editor = cx.new(|cx| {
            let mut state = EditorState::new(w, cx)
                .language(lang)
                .show_whitespaces(self.layout.whitespace)
                .line_number(self.layout.line_numbers.unwrap_or(true))
                .tab_size(self.tab_size())
                .soft_wrap(self.layout.wrap)
                .indent_guides(desk::has_syntax(lang))
                .folding(desk::has_syntax(lang))
                .searchable(false)
                .undo_group_interval(Duration::from_millis(500))
                .replaceable(true)
                .default_value(text);
            search::Commands::install_fold_marker(&mut state, cx);
            state
        });
        tools.attach(&editor, cx);
        if pos != (0, 0) {
            // Restoring an offscreen caret must not focus each editor or
            // start its blink timer. Only activate() picks the final focus.
            editor.update(cx, |s, cx| {
                let at = s.text().position_to_offset(&Position::new(pos.0, pos.1));
                s.set_selected_range(at..at, cx);
            });
        }
        let edits = cx.subscribe(
            &editor,
            move |this, _, evt: &component::input::InputEditsEvent, _| {
                if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id) {
                    tab.tools.track(evt, tab.counter.committed());
                    tab.counter.record(evt, tab.words);
                }
            },
        );
        let change = cx.subscribe_in(&editor, w, move |this, _, evt: &InputEvent, w, cx| {
            if !matches!(evt, InputEvent::Change) {
                return;
            }
            if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id) {
                let title_changed = !tab.dirty;
                tab.dirty = true;
                tab.revision += 1;
                tab.commands.cancel_occurrences();
                tab.commands.cancel_comments();
                tab.commands.clear_markdown();
                let editor = tab.editor.read(cx);
                let lang = tab
                    .tools
                    .language(&tab.doc, tab.scratch.as_ref(), editor.text().len());
                if editor.language_name().as_ref() != lang && !editor.is_composing() {
                    tab.editor
                        .update(cx, |s, cx| desk::apply_language(s, lang, w, cx));
                }
                this.notice = None;
                this.refresh_text_stats(id, w, cx);
                // Kit can notify observers before emitting Change. Re-index
                // after advancing the revision, including replace-all/undo.
                if this
                    .tabs
                    .get(this.layout.active)
                    .is_some_and(|t| t.id == id)
                {
                    this.refresh_preview(cx);
                    this.prepare_markdown(cx);
                }
                this.schedule(cx);
                if title_changed {
                    this.sync_title(w);
                }
                cx.notify();
            }
        });
        // Scroll and caret blink repaints belong to Editor. Do not rebuild
        // every tab and the file tree on those invalidations.
        let mut last = None;
        let mut preediting = false;
        let observe = cx.observe_in(&editor, w, move |this, editor, w, cx| {
            if let Some(tab) = this.tabs.get_mut(this.layout.active).filter(|t| t.id == id) {
                let composing = editor.read(cx).is_composing();
                if composing && !preediting {
                    tab.tools.preedit(&editor, w, cx);
                }
                if std::mem::replace(&mut preediting, composing) && !composing {
                    // An empty preedit can remove a selection without emitting
                    // Change. Kit reports that edit on unmark and does nothing
                    // if the composition already committed or changed no text.
                    editor.update(cx, |s, cx| s.unmark_text(w, cx));
                    // Cancellation without a text change emits no edit batch.
                    cx.defer_in(w, move |s, _, cx| {
                        if let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id)
                            && !tab.editor.read(cx).is_composing()
                        {
                            tab.tools.end_preedit();
                        }
                    });
                }
                let state = editor.read(cx);
                tab.commands.observe(tab.revision, state);
                // Opposite selections around a caret can span the same
                // number of bytes but a different number of characters.
                let range = state.selected_range();
                let next = (state.cursor(), range.start, range.end);
                let moved = last.replace(next) != Some(next);
                if moved {
                    cx.notify();
                }
                if tab
                    .search
                    .as_ref()
                    .is_some_and(search::Panel::needs_refresh)
                {
                    this.refresh_preview(cx);
                }
                if moved {
                    this.prepare_markdown(cx);
                }
            }
        });
        // Bookmark tracking needs the initial snapshot even if this tab
        // never becomes active and no word count is requested.
        let body = editor.read(cx).text().clone();
        let baseline = (!dirty).then(|| body.clone());
        Tab {
            tools,
            changes: Default::default(),
            transform_request: 0,
            scratch,
            header_focus: cx.focus_handle().tab_stop(true),
            search: None,
            commands: search::Commands::new(editor.read(cx)),
            baseline,
            id,
            doc,
            editor,
            pending_restore: None,
            dirty,
            revision: 0,
            discard_generation: 0,
            saving: false,
            pending_close: None,
            words: (body.len() == 0).then_some(0),
            counter: word_count::Counter::new(body),
            _events: [change, observe, edits],
            save_point_check: None,
        }
    }

    fn refresh_text_stats(&mut self, id: usize, w: &mut Window, cx: &mut Cx) {
        let Some((index, tab)) = self.tabs.iter_mut().enumerate().find(|(_, t)| t.id == id) else {
            return;
        };
        tab.words = tab.counter.take(tab.editor.read(cx).text());
        self.schedule_revision_checks(index, w, cx);
    }

    fn schedule_revision_checks(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let tab = &mut self.tabs[index];
        let id = tab.id;
        let rev = tab.revision;
        let rope = tab.counter.committed();
        let baseline = tab
            .baseline
            .as_ref()
            .filter(|b| tab.dirty && b.len() == rope.len())
            .cloned();
        // Undo may return a background tab to its save point. This check
        // belongs to the tab and must survive a switch of the status bar.
        tab.save_point_check = baseline.map(|baseline| {
            let rope = rope.clone();
            let delay = cx.background_executor().timer(Duration::from_millis(320));
            cx.spawn_in(w, async move |weak, cx| {
                delay.await;
                let at_save_point = cx.background_spawn(async move { baseline == rope }).await;
                let _ = weak.update_in(cx, |this, w, cx| {
                    if let Some(t) = this
                        .tabs
                        .iter_mut()
                        .find(|t| t.id == id && t.revision == rev)
                    {
                        t.save_point_check = None;
                        if at_save_point && t.dirty && !t.saving && t.baseline.is_some() {
                            t.dirty = false;
                            this.sync_title(w);
                            this.schedule(cx);
                            cx.notify();
                        }
                    }
                });
            })
        });
        if self.layout.active == index {
            self.count_active_words(cx);
        }
    }

    fn sync_title(&self, w: &mut Window) {
        if let Some(t) = self.tabs.get(self.layout.active) {
            w.set_window_title(&format!(
                "{}{} — Runepad",
                if t.dirty { "• " } else { "" },
                t.name()
            ));
        }
    }

    fn prewrap_active(&self, w: &Window, cx: &mut Cx) {
        let tab = &self.tabs[self.layout.active];
        // Use the final font before the first key to avoid re-indexing large
        // files twice. Soft wrapping still needs the actual viewport layout.
        if !self.layout.wrap && tab.editor.read(cx).text().len() >= LARGE {
            let face = ui_font(self.editor_font.clone());
            let size = px(self.layout.font_size as f32);
            tab.editor.update(cx, |s, cx| {
                s.prewrap(face, size, w.viewport_size().width, cx);
            });
        }
    }

    fn activate(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        if index >= self.tabs.len() {
            return;
        }
        if self.composing(cx) {
            // Reselecting the same tab would focus its editor and detach
            // the IME from a composing find, replace or go-to-line field.
            if self.layout.active == index {
                return;
            }
            self.warn(
                self.tr("请先完成输入法组合。", "Finish composing text first.")
                    .into(),
                cx,
            );
            return;
        }
        if self.layout.active != index
            && let Some(tab) = self.tabs.get_mut(self.layout.active)
        {
            tab.commands.cancel_occurrences();
            tab.commands.cancel_comments();
            tab.commands.clear_markdown();
            if let Some(search) = &mut tab.search {
                search.deactivate(cx);
            }
        }
        self.title_menu = None;
        self.layout.active = index;
        self.count_active_words(cx);
        let tab = &self.tabs[index];
        self.reveal_tab(index);
        self.prewrap_active(w, cx);
        if let Some(nav) = &mut self.navigator {
            nav.activated_in_background(&self.tabs, w, cx);
        } else if self.explore.visible() {
            self.explore.refocus(w, cx);
        } else {
            tab.editor.focus_handle(cx).focus(w, cx);
        }
        let id = tab.id;
        // Activation supersedes any outstanding path read, even a quick
        // open with no line number. Keep the jump for this tab's restore.
        self.explore.location_request += 1;
        self.finish_explore_jump(cx);
        self.refresh_preview(cx);
        self.prepare_markdown(cx);
        self.sync_title(w);
        // Removing a tab can activate several others during a batch close.
        // Let the close prompt start first and only check the final active tab.
        cx.defer_in(w, move |this, w, cx| {
            if let Some(tab) = this.tabs.get(this.layout.active).filter(|t| t.id == id) {
                if tab.awaiting_restore() && !this.watch.reading(id) {
                    this.read_again(this.layout.active, false, None, w, cx);
                } else {
                    this.check_conflict(w, cx);
                }
            }
        });
        self.schedule(cx);
        cx.notify();
    }

    fn new_tab(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) || self.loading {
            return;
        }
        self.append(Document::default(), String::new(), false, None, w, cx);
        self.activate(self.tabs.len() - 1, w, cx);
    }

    fn composing(&self, cx: &App) -> bool {
        self.navigator.as_ref().is_some_and(|n| n.composing(cx))
            || self.explore.composing(cx)
            || self.previewer.composing(cx)
            || self.tabs_composing(cx)
    }

    fn tabs_composing(&self, cx: &App) -> bool {
        self.tabs.iter().any(|t| {
            t.editor.read(cx).is_composing() || t.search.as_ref().is_some_and(|p| p.composing(cx))
        })
    }

    fn warn(&mut self, s: String, cx: &mut Cx) {
        self.notice = Some(s);
        cx.notify();
    }
}

fn alert(message: &str) {
    rfd::MessageDialog::new()
        .set_title("Runepad")
        .set_description(message)
        .set_level(rfd::MessageLevel::Error)
        .show();
}

// Explorer and command-line input may include folders, flags, the editor
// itself or paths relative to the sender's cwd. Resolve before forwarding.
// Only the resolved regular file proceeds through the normal read checks.
fn launch_files(
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> Result<Vec<PathBuf>, String> {
    let mut args = args.into_iter().peekable();
    // Reject private requests from older Windows builds before opening a
    // profile or treating any of the remaining arguments as document paths.
    if cfg!(windows)
        && args.peek().is_some_and(|arg| {
            arg.as_encoded_bytes().starts_with(b"--runepad-") && !Path::new(arg).is_file()
        })
    {
        return Err(
            "不支持此内部启动请求。请直接打开文件。\nUnsupported internal request. Open the file directly."
                .into(),
        );
    }
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    Ok(args
        .filter(|p| p != "--open-with-runepad" && !p.is_empty())
        .filter_map(|p| PathBuf::from(p).canonicalize().ok())
        .filter(|p| Some(p) != exe.as_ref() && p.is_file())
        .collect())
}

#[cfg(test)]
#[core::prelude::v1::test]
fn launch_resolves_files_in_the_sender_and_ignores_non_documents() {
    let home = tempfile::tempdir().unwrap();
    let child = home.path().join("子目录");
    let file = home.path().join("a 空格.txt");
    std::fs::create_dir(&child).unwrap();
    std::fs::write(&file, "fixture").unwrap();
    assert_eq!(
        launch_files([
            "--open-with-runepad".into(),
            std::env::current_exe().unwrap().into_os_string(),
            child.join("..").join("a 空格.txt").into_os_string(),
            child.join("missing").into_os_string(),
            child.into_os_string(),
        ])
        .unwrap(),
        vec![file.canonicalize().unwrap()]
    );
}

#[cfg(all(test, windows))]
#[core::prelude::v1::test]
fn launch_rejects_private_requests_but_accepts_explicit_paths() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("--runepad-example.txt");
    std::fs::write(&file, "fixture").unwrap();
    let path = file.clone().into_os_string();
    assert!(launch_files(["--runepad-obsolete".into(), path.clone()]).is_err());
    assert_eq!(
        launch_files([path]).unwrap(),
        vec![file.canonicalize().unwrap()]
    );
}

fn launch() -> Result<(), String> {
    let paths = launch_files(std::env::args_os().skip(1))?;
    let home = std::env::var_os("RUNEPAD_HOME")
        .or_else(|| std::env::var_os("RUNEPAD_GPUI_HOME"))
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|b| b.data_local_dir().join("Runepad")))
        .ok_or("无法确定会话目录")?;
    let Some(instance) = instance::Instance::acquire(&home, &paths)? else {
        return Ok(());
    };
    let store = Arc::new(Store::open(&home)?);
    let Some(saved) = store
        .load_for_launch(|previous, count| {
            // Before GPUI starts, no window or native event loop is borrowed.
            rfd::MessageDialog::new()
                .set_title("Runepad")
                .set_level(rfd::MessageLevel::Warning)
                .set_buttons(rfd::MessageButtons::YesNo)
                .set_description(format!(
                    "主会话缺失或损坏。先备份原件，再用上一份检查点恢复 {count} 个标签？最近的输入可能不在其中。选择“否”将退出并保留原件。\n\nThe session is missing or damaged. Back up the originals and restore {count} tabs from the previous checkpoint? Recent edits may be missing. Choose No to exit without changes.\n\n{}",
                    previous.display()
                ))
                .show() == rfd::MessageDialogResult::Yes
        })
        .map_err(|e| format!("会话读取失败，已保留原文件。\nSession could not be loaded. Original files kept.\n{}\n{e}", home.display()))?
    else {
        return Ok(());
    };
    let (tx, urls) = async_channel::unbounded();
    let app = gpui_kit::application().with_assets(icons::RunepadAssets);
    let startup = files::Startup::prepare(
        &store,
        saved.tabs,
        saved.layout.active,
        paths,
        &app.background_executor(),
    );
    app.on_open_urls(move |urls| {
        let paths = urls
            .into_iter()
            .filter_map(|u| url::Url::parse(&u).ok()?.to_file_path().ok())
            .collect();
        let _ = tx.try_send(paths);
    });
    app.run(move |cx| {
        gpui_kit::init(cx);
        component::set_locale(&saved.layout.locale);
        menus::native(&saved.layout, cx);
        ui::bind(cx);
        search::bind(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let size = if cfg!(feature = "bench") {
            size(px(800.), px(600.))
        } else {
            size(px(1100.), px(740.))
        };
        let (window_bounds, display_id) = preferences::window_bounds(&saved.layout, size, cx);
        let options = WindowOptions {
            #[cfg(target_os = "linux")]
            app_id: Some("com.zyqzyq.runepad".to_string()),
            window_bounds: Some(if cfg!(windows) && display_id.is_some() {
                WindowBounds::Windowed(window_bounds.get_bounds())
            } else {
                window_bounds
            }),
            display_id,
            window_min_size: Some(gpui_kit::size(px(400.), px(300.))),
            ..TitleBar::window_options()
        };
        let window = gpui_kit::open_window(options, cx, move |w, cx| {
            #[cfg(windows)]
            if let Some(id) = display_id {
                preferences::restore_client(window_bounds, id, w, cx);
            }
            cx.new(|cx| Workspace::new(store, saved.layout, startup, instance, urls, w, cx))
        });
        cx.spawn(async move |cx| {
            if let Err(e) = window.await {
                alert(&e.to_string());
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}
fn main() {
    if let Err(e) = launch() {
        alert(&e);
    }
}
