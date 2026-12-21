#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![deny(unsafe_code)]

#[cfg(windows)]
#[allow(unsafe_code)]
mod elevated;
mod files;
mod instance;
#[cfg(feature = "bench")]
mod measure;
mod menus;
mod preferences;
mod search;
mod session;
mod sidebar;
mod storage;
mod ui;
#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests;
mod watch;
mod word_count;

use gpui_kit::{
    component::{
        self, ActiveTheme, Theme, ThemeMode, TitleBar,
        input::{EditorState, InputEvent, Position, Rope},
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

struct Tab {
    id: usize,
    doc: Document,
    editor: Entity<EditorState>,
    dirty: bool,
    baseline: Option<Rope>,
    revision: u64,
    saving: bool,
    words: Option<usize>,
    counter: word_count::Counter,
    _events: [Subscription; 3],
    count: Option<Task<()>>,
}

impl Tab {
    // A close can beat the debounced file watcher. Keep the open copy if
    // the last known file is gone, unreadable or has just been truncated.
    fn protect_missing(&mut self, cx: &App) {
        if !self.dirty
            && self.doc.fingerprint.is_some()
            && let Some(path) = self.doc.path.as_deref()
            && !has_disk_copy(path, self.editor.read(cx).text().len() > 0)
        {
            self.dirty = true;
            self.baseline = None;
            self.revision += 1;
        }
    }

    fn name(&self) -> String {
        self.doc
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                format!(
                    "{} {}",
                    if &*component::locale() == "en-US" {
                        "Untitled"
                    } else {
                        "未命名"
                    },
                    self.id
                )
            })
    }
    fn saved(&self, cx: &App) -> Saved<Rope> {
        let editor = self.editor.read(cx);
        let pos = editor.cursor_position();
        Saved {
            doc: self.doc.clone(),
            draft: self.dirty.then(|| editor.text().clone()),
            position: (pos.line, pos.character),
        }
    }
}

fn has_disk_copy(path: &Path, nonempty: bool) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && (!nonempty || meta.len() != 0))
}

fn language(path: Option<&Path>, size: usize) -> &'static str {
    if size >= LARGE {
        return "text";
    }
    match path
        .and_then(Path::extension)
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "rs" => "rust",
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

struct Workspace {
    layout: Layout,
    tabs: Vec<Tab>,
    next_id: usize,
    store: Arc<Store>,
    generation: u64,
    checkpoint_due: Option<Instant>,
    pending_save: Option<PathBuf>,
    debounce: Option<Task<()>>,
    tree: sidebar::Tree,
    regex: Option<search::Panel>,
    watch: watch::Monitor,
    _bounds: Subscription,
    tab_scroll: ScrollHandle,
    notice: Option<String>,
    loading: bool,
    _appearance: Subscription,
}

impl Workspace {
    fn new(
        store: Arc<Store>,
        saved: Snapshot<String>,
        paths: Vec<PathBuf>,
        instance: instance::Instance,
        urls: async_channel::Receiver<Vec<PathBuf>>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Self {
        w.set_window_title("Runepad");
        let weak = cx.weak_entity();
        w.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |this, cx| this.flush(cx)).unwrap_or(false)
        });
        let appearance = cx.observe_window_appearance(w, |this, w, cx| {
            if this.layout.mode == Mode::System {
                this.apply_theme(w, cx);
            }
        });
        let bounds = cx.observe_window_bounds(w, |this, w, _| this.record_bounds(w));
        // Native notify callbacks cannot wake GPUI's deterministic test
        // scheduler. File watching and instance forwarding have real IO tests.
        if !cfg!(test) {
            instance.listen(w, cx);
        }
        cx.spawn_in(w, async move |weak, cx| {
            while let Ok(paths) = urls.recv().await {
                while let Ok(true) = weak.update_in(cx, |this, w, cx| {
                    if this.loading || this.composing(cx) {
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
        let mut this = Self {
            _bounds: bounds,
            watch: Default::default(),
            notice: store.take_notice(),
            store,
            layout: saved.layout,
            tabs: vec![],
            next_id: 0,
            generation: 0,
            checkpoint_due: None,
            pending_save: None,
            debounce: None,
            tree: Default::default(),
            regex: None,
            tab_scroll: ScrollHandle::new(),

            loading: true,
            _appearance: appearance,
        };
        this.apply_theme(w, cx);
        this.startup(saved.tabs, paths, w, cx);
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
        pos: (u32, u32),
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.next_id += 1;
        let id = self.next_id;
        let lang = language(doc.path.as_deref(), text.len());
        let editor = cx.new(|cx| {
            EditorState::new(w, cx)
                .language(lang)
                .line_number(self.layout.line_numbers.unwrap_or(true))
                .tab_size(self.tab_size())
                .soft_wrap(self.layout.wrap)
                .indent_guides(lang != "text")
                .folding(lang != "text")
                .searchable(true)
                .replaceable(true)
                .default_value(text)
        });
        if pos != (0, 0) {
            editor.update(cx, |s, cx| {
                s.set_cursor_position(Position::new(pos.0, pos.1), w, cx)
            });
        }
        let edits = cx.subscribe(
            &editor,
            move |this, _, evt: &component::input::InputEditsEvent, _| {
                if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id) {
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
                let editor = tab.editor.read(cx);
                let lang = language(tab.doc.path.as_deref(), editor.text().len());
                if editor.language_name().as_ref() != lang && !editor.is_composing() {
                    tab.editor.update(cx, |s, cx| {
                        s.set_highlighter(lang, cx);
                        s.set_folding(lang != "text", w, cx);
                        s.set_indent_guides(lang != "text", w, cx);
                    });
                }
                this.notice = None;
                this.count_words(id, w, cx);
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
        let observe = cx.observe(&editor, move |this, editor, cx| {
            if this
                .tabs
                .get(this.layout.active)
                .is_some_and(|t| t.id == id)
            {
                let state = editor.read(cx);
                let next = (
                    state.cursor(),
                    state.search_session().open,
                    state.search_session().replace_mode,
                );
                if last.replace(next) != Some(next) {
                    cx.notify();
                }
            }
        });
        let baseline = (!dirty).then(|| editor.read(cx).text().clone());
        self.tabs.push(Tab {
            baseline,
            id,
            doc,
            editor,
            dirty,
            revision: 0,
            saving: false,
            words: None,
            counter: Default::default(),
            _events: [change, observe, edits],
            count: None,
        });
        self.count_words(id, w, cx);
    }

    fn count_words(&mut self, id: usize, w: &mut Window, cx: &mut Cx) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let rev = tab.revision;
        let rope = tab.editor.read(cx).text().clone();
        let incremental = tab.counter.take(&rope);
        tab.words = incremental;
        let baseline = tab.dirty.then(|| tab.baseline.clone()).flatten();
        if incremental.is_some() && baseline.as_ref().is_none_or(|b| b.len() != rope.len()) {
            tab.count = None;
            return;
        }
        let delay = cx.background_executor().timer(Duration::from_millis(320));
        tab.count = Some(cx.spawn_in(w, async move |weak, cx| {
            delay.await;
            let (count, at_save_point) = cx
                .background_spawn(async move {
                    let words = incremental.unwrap_or_else(|| word_count::full(&rope));
                    (words, baseline.as_ref() == Some(&rope))
                })
                .await;
            let _ = weak.update_in(cx, |this, w, cx| {
                if let Some(t) = this
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == id && t.revision == rev)
                {
                    t.words = Some(count);
                    if at_save_point && !t.saving && t.baseline.is_some() {
                        t.dirty = false;
                        this.sync_title(w);
                        this.schedule(cx);
                    }
                    cx.notify();
                }
            });
        }));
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

    fn activate(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if self.layout.active != index && self.composing(cx) {
            self.warn(
                self.tr("请先完成输入法组合。", "Finish composing text first.")
                    .into(),
                cx,
            );
            return;
        }
        self.layout.active = index;
        self.tab_scroll.scroll_to_item(index);
        // Build the line index with the final font before the first key. Kit
        // otherwise builds it on first paint, and an edit preceding that
        // paint can also make the font change re-index the entire document.
        // Wrapped text needs the actual viewport and gutter from layout.
        if !self.layout.wrap && tab.editor.read(cx).text().len() >= LARGE {
            let mut face = w.text_style().font();
            face.family = self.layout.font_family.clone().into();
            let size = px(self.layout.font_size as f32);
            tab.editor.update(cx, |s, cx| {
                s.prewrap(face, size, w.viewport_size().width, cx);
            });
        }
        tab.editor.focus_handle(cx).focus(w, cx);
        self.sync_title(w);
        self.check_conflict(w, cx);
        self.schedule(cx);
        cx.notify();
    }

    fn new_tab(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) || self.loading {
            return;
        }
        self.append(Document::default(), String::new(), false, (0, 0), w, cx);
        self.activate(self.tabs.len() - 1, w, cx);
    }

    fn snapshot(&self, cx: &App) -> Snapshot<Rope> {
        let mut layout = self.layout.clone();
        layout.views = self
            .tabs
            .iter()
            .map(|t| {
                let e = t.editor.read(cx);
                session::ViewState {
                    selections: e.selections(),
                    scroll: (f32::from(e.scroll_offset().x), e.scroll_y_f64()),
                }
            })
            .collect();
        Snapshot {
            version: 1,
            layout,
            tabs: self.tabs.iter().map(|t| t.saved(cx)).collect(),
        }
    }

    // Each deferred job can be cancelled. A started writer may still finish, so
    // Store also checks the generation under the write lock.
    fn schedule(&mut self, cx: &mut Cx) {
        if self.loading {
            return;
        }
        self.generation += 1;
        let generation = self.generation;
        let store = self.store.clone();
        // Continuous input should not keep postponing the first snapshot.
        let now = Instant::now();
        let due = *self
            .checkpoint_due
            .get_or_insert(now + Duration::from_secs(5));
        let delay = cx.background_executor().timer(
            due.saturating_duration_since(now)
                .min(Duration::from_millis(650)),
        );
        self.debounce = Some(cx.spawn(async move |weak, cx| {
            delay.await;
            let snapshot = loop {
                match weak.update(cx, |s, cx| {
                    if s.generation != generation {
                        return None;
                    }
                    if s.composing(cx) {
                        return Some(None);
                    }
                    s.checkpoint_due = None;
                    Some(Some(s.snapshot(cx)))
                }) {
                    Ok(Some(Some(snapshot))) => break snapshot,
                    Ok(Some(None)) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(350))
                            .await
                    }
                    _ => return,
                }
            };
            if let Err(e) = cx
                .background_spawn(async move { store.commit(generation, snapshot) })
                .await
            {
                let _ = weak.update(cx, |this, cx| this.warn(format!("会话未写入 · {e}"), cx));
            }
        }));
    }

    fn composing(&self, cx: &App) -> bool {
        self.tabs.iter().any(|t| t.editor.read(cx).is_composing())
    }

    fn flush(&mut self, cx: &mut Cx) -> bool {
        if self.loading {
            return true;
        } // never replace the previous recovery data during startup
        if self.tabs.iter().any(|t| t.saving) || self.composing(cx) {
            self.warn(
                self.tr(
                    "请等待保存完成或确认输入法候选，再关闭窗口。",
                    "Finish saving or composing text before closing.",
                )
                .into(),
                cx,
            );
            return false;
        }
        for tab in &mut self.tabs {
            tab.protect_missing(cx);
        }
        self.debounce = None;
        self.generation += 1;
        match self.store.commit(self.generation, self.snapshot(cx)) {
            Ok(()) => true,
            Err(e) => {
                alert(&format!(
                    "无法写入恢复文件，窗口已保留。请先另存未保存的内容。\n{e}"
                ));
                false
            }
        }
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

fn launch() -> Result<(), String> {
    #[cfg(windows)]
    if elevated::is_request() {
        return elevated::run_request();
    }
    let home = std::env::var_os("RUNEPAD_HOME")
        .or_else(|| std::env::var_os("RUNEPAD_GPUI_HOME"))
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|b| b.data_local_dir().join("Runepad")))
        .ok_or("无法确定会话目录")?;
    let paths = std::env::args_os()
        .skip(1)
        .filter(|p| p != "--open-with-runepad")
        .map(std::path::absolute)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let Some(instance) = instance::Instance::acquire(&home, &paths)? else {
        return Ok(());
    };
    let store = Arc::new(Store::open(&home)?);
    let saved = store
        .load()
        .map_err(|e| format!("会话读取失败，已保留原文件。\n{}\n{e}", home.display()))?;
    let (tx, urls) = async_channel::unbounded();
    let app = gpui_kit::application().with_assets(assets::AllAssets);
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
        let options = WindowOptions {
            #[cfg(target_os = "linux")]
            app_id: Some("com.zyqzyq.runepad".to_string()),
            window_bounds: Some(preferences::window_bounds(&saved.layout, size, cx)),
            window_min_size: Some(gpui_kit::size(px(660.), px(400.))),
            ..TitleBar::window_options()
        };
        let window = gpui_kit::open_window(options, cx, move |w, cx| {
            cx.new(|cx| Workspace::new(store, saved, paths, instance, urls, w, cx))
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
