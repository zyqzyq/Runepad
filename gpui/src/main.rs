#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod files;
#[cfg(feature = "bench")]
mod measure;
mod session;
mod sidebar;
mod storage;
mod ui;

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
    revision: u64,
    saving: bool,
    words: Option<usize>,
    _events: [Subscription; 2],
    count: Option<Task<()>>,
}

impl Tab {
    fn name(&self) -> String {
        self.doc
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("未命名 {}", self.id))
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
        "ts" => "typescript",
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
                Theme::sync_system_appearance(Some(w), cx);
            }
        });
        let mut this = Self {
            store,
            layout: saved.layout,
            tabs: vec![],
            next_id: 0,
            generation: 0,
            checkpoint_due: None,
            pending_save: None,
            debounce: None,
            tree: Default::default(),
            tab_scroll: ScrollHandle::new(),
            notice: None,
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
                .line_number(true)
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
        let change = cx.subscribe_in(&editor, w, move |this, _, evt: &InputEvent, w, cx| {
            if !matches!(evt, InputEvent::Change) {
                return;
            }
            if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id) {
                tab.dirty = true;
                tab.revision += 1;
                this.notice = None;
                this.count_words(id, cx);
                this.schedule(cx);
                this.sync_title(w);
                cx.notify();
            }
        });
        let observe = cx.observe(&editor, move |this, _, cx| {
            if this
                .tabs
                .get(this.layout.active)
                .is_some_and(|t| t.id == id)
            {
                cx.notify();
            }
        });
        self.tabs.push(Tab {
            id,
            doc,
            editor,
            dirty,
            revision: 0,
            saving: false,
            words: None,
            _events: [change, observe],
            count: None,
        });
        self.count_words(id, cx);
    }

    fn count_words(&mut self, id: usize, cx: &mut Cx) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let rev = tab.revision;
        let rope = tab.editor.read(cx).text().clone();
        let delay = cx.background_executor().timer(Duration::from_millis(320));
        tab.count = Some(cx.spawn(async move |weak, cx| {
            delay.await;
            let count = cx
                .background_spawn(async move {
                    let mut space = true;
                    let mut words = 0;
                    for ch in rope.chars() {
                        let next = ch.is_whitespace();
                        if space && !next {
                            words += 1;
                        }
                        space = next;
                    }
                    words
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Some(t) = this
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == id && t.revision == rev)
                {
                    t.words = Some(count);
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
        self.layout.active = index;
        self.tab_scroll.scroll_to_item(index);
        tab.editor.focus_handle(cx).focus(w, cx);
        self.sync_title(w);
        self.schedule(cx);
        cx.notify();
    }

    fn new_tab(&mut self, w: &mut Window, cx: &mut Cx) {
        self.append(Document::default(), String::new(), false, (0, 0), w, cx);
        self.activate(self.tabs.len() - 1, w, cx);
    }

    fn snapshot(&self, cx: &App) -> Snapshot<Rope> {
        Snapshot {
            version: 1,
            layout: self.layout.clone(),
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
            self.warn("请等待保存完成或确认输入法候选，再关闭窗口。".into(), cx);
            return false;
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
    let home = std::env::var_os("RUNEPAD_GPUI_HOME")
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|b| b.data_local_dir().join("Runepad-GPUI")))
        .ok_or("无法确定会话目录")?;
    let store = Arc::new(Store::open(&home)?);
    let saved = store
        .load()
        .map_err(|e| format!("会话读取失败，已保留原文件。\n{}\n{e}", home.display()))?;
    let paths = std::env::args_os()
        .skip(1)
        .filter(|p| p != "--open-with-runepad")
        .map(PathBuf::from)
        .collect();
    gpui_kit::application()
        .with_assets(assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            component::set_locale("zh-CN");
            ui::bind(cx);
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
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
                window_min_size: Some(gpui_kit::size(px(660.), px(400.))),
                ..TitleBar::window_options()
            };
            let window = gpui_kit::open_window(options, cx, move |w, cx| {
                cx.new(|cx| Workspace::new(store, saved, paths, w, cx))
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
