//! Compiled only for the isolated benchmark binary. No event injection in normal builds.
use super::*;
use serde_json::json;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

struct Trial {
    file: PathBuf,
    report: serde_json::Value,
    index: usize,
    tabs: usize,
    chars: usize,
    edits: usize,
}

pub(super) fn start(workspace: &Workspace, w: &mut Window, cx: &mut Cx) {
    let (Some(file), Some(_)) = (
        std::env::var_os("RUNEPAD_BENCH_RESULT"),
        std::env::var_os("RUNEPAD_GPUI_HOME"),
    ) else {
        return;
    };
    if workspace.tabs.iter().any(|t| t.dirty) {
        return;
    }
    let editor = &workspace.tabs[workspace.layout.active].editor;
    let chars = editor.read(cx).text().len();
    let tabs = workspace.tabs.len();
    if std::env::var_os("RUNEPAD_GPUI_SMOKE").is_some()
        && tabs == 1
        && chars == 0
        && workspace.tabs[0].doc.path.is_none()
    {
        cx.on_next_frame(w, move |s, w, cx| {
            exercise(s, w, cx, file.into(), 0, json!({}))
        });
        return;
    }
    let edits = std::env::var("RUNEPAD_BENCH_EDITS")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|n| (20..=1200).contains(n))
        .unwrap_or(20);
    let mut trial = Trial {
        file: file.into(),
        index: 0,
        tabs,
        chars,
        edits,
        report: json!({"readyEpochMs":now(),"tabs":tabs,"chars":chars,
            "edits":edits,"editWindowActive":[],"switchesNeedingExtraFrames":0,
            "focused":editor.focus_handle(cx).is_focused(w),
            "editMs":[],"editFrameMs":[],"cursorMs":[],"cursorFrameMs":[],
            "scrollMs":[],"scrollFrameMs":[],"switchMs":[],"switchFrameMs":[]}),
    };
    if tabs == 1 {
        let t = Instant::now();
        editor.update(cx, |s, cx| s.insert("x", w, cx));
        trial.report["firstMs"] = json!(t.elapsed().as_secs_f64() * 1000.);
        trial.report["firstEndEpochMs"] = json!(now());
    }
    cx.on_next_frame(w, move |s, w, cx| {
        trial.report["startFrameEpochMs"] = json!(now());
        trial.step(s, w, cx)
    });
}

impl Trial {
    fn step(mut self, s: &mut Workspace, w: &mut Window, cx: &mut Cx) {
        let editor = &s.tabs[s.layout.active].editor;
        let i = self.index;
        let edits = self.edits;
        let moves = i.saturating_sub(edits).min(20);
        if self.tabs == 1 && i == edits {
            self.report["checkpointDuringEdits"] =
                json!(s.store().map(|store| store.checkpoint_committed()));
        }
        if self.tabs == 1
            && (editor.read(cx).text().len() != self.chars + 1 + i.min(edits)
                || editor.read(cx).cursor() != 1 + i.min(edits) - moves)
        {
            self.report["error"] = json!("Unexpected edit or cursor");
            return self.finish();
        }
        if self.tabs > 1 && i == 20
            || self.tabs == 1 && (i == edits + 40 || i == edits + 20 && self.chars == 0)
        {
            self.report["scrollEnd"] = json!(-editor.read(cx).scroll_y_f64());
            return self.finish();
        }
        let active = w.is_window_active();
        let started = Instant::now();
        let expected = (s.layout.active + 1) % self.tabs;
        let kind = if self.tabs > 1 {
            s.step(true, w, cx);
            "switch"
        } else if i < edits {
            editor.update(cx, |state, cx| state.insert("x", w, cx));
            "edit"
        } else if i < edits + 20 {
            editor.update(cx, |state, cx| {
                state.set_cursor_position(Position::new(0, (edits - moves) as u32), w, cx)
            });
            "cursor"
        } else {
            let page = f32::from(w.viewport_size().height) - 106.;
            editor.update(cx, |state, cx| state.scroll_by_y_f64(-f64::from(page), cx));
            "scroll"
        };
        let elapsed = started.elapsed().as_secs_f64() * 1000.;
        self.report[format!("{kind}Ms")]
            .as_array_mut()
            .expect("measurement array")
            .push(json!(elapsed));
        self.index += 1;
        cx.on_next_frame(w, move |s, w, cx| {
            if kind == "switch" {
                return self.switch_ready(s, w, cx, (expected, started), false);
            }
            let delta = started.elapsed().as_secs_f64() * 1000.;
            if kind == "edit" {
                self.report["editWindowActive"]
                    .as_array_mut()
                    .expect("measurement array")
                    .push(json!(active && w.is_window_active()));
            }
            self.report[format!("{kind}FrameMs")]
                .as_array_mut()
                .expect("measurement array")
                .push(json!(delta));
            self.step(s, w, cx);
        });
    }

    // All files in the tabs32 fixture have the same nonzero length. Do not
    // count painting a read-only placeholder as a completed switch.
    fn switch_ready(
        mut self,
        s: &mut Workspace,
        w: &mut Window,
        cx: &mut Cx,
        target: (usize, Instant),
        retried: bool,
    ) {
        let (expected, started) = target;
        let tab = &s.tabs[s.layout.active];
        if s.layout.active != expected || started.elapsed() > Duration::from_secs(5) {
            self.report["error"] = json!("Tab switch missed its target or timed out");
            return self.finish();
        }
        if tab.awaiting_restore() {
            if !retried {
                let count = self.report["switchesNeedingExtraFrames"]
                    .as_u64()
                    .unwrap_or(0);
                self.report["switchesNeedingExtraFrames"] = json!(count + 1);
            }
            cx.on_next_frame(w, move |s, w, cx| self.switch_ready(s, w, cx, target, true));
            w.request_animation_frame();
            return;
        }
        if tab.placeholder() || tab.editor.read(cx).text().len() != self.chars {
            self.report["error"] = json!("Tab body unavailable or incomplete");
            return self.finish();
        }
        self.report["switchFrameMs"]
            .as_array_mut()
            .expect("measurement array")
            .push(json!(started.elapsed().as_secs_f64() * 1000.));
        self.step(s, w, cx);
    }

    fn finish(self) {
        if let Ok(data) = serde_json::to_vec(&self.report) {
            let _ = storage::atomic_write(&self.file, &data);
        }
    }
}

// Run only in a dedicated temporary profile on an initially empty document.
// This drives GPUI's UTF-16 composition API, not the platform candidate window.
fn exercise(
    s: &mut Workspace,
    w: &mut Window,
    cx: &mut Cx,
    file: PathBuf,
    step: usize,
    mut result: serde_json::Value,
) {
    use component::input::{Redo, Undo};
    let editor = s.tabs[0].editor.clone();
    match step {
        0 => {
            editor.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
                result["preedit"] = json!(state.is_composing());
            });
            result["blockedClose"] = json!(!s.flush(cx));
            s.new_tab(w, cx);
            result["blockedNewTab"] = json!(s.tabs.len() == 1);
            editor.update(cx, |state, cx| {
                state.replace_text_in_range(None, "中文📝", w, cx);
            });
        }
        1 => {
            result["commit"] =
                json!(s.tabs[0].dirty && editor.read(cx).value().as_str() == "中文📝");
            s.new_tab(w, cx);
        }
        2 => {
            result["backgroundDraft"] =
                json!(s.snapshot(cx).materialize().tabs[0].draft.as_deref() == Some("中文📝"));
            s.tabs[1]
                .editor
                .update(cx, |state, cx| state.insert("second", w, cx));
            s.activate(0, w, cx);
        }
        3 => {
            result["switch"] = json!(editor.read(cx).value().as_str() == "中文📝");
            w.dispatch_action(Box::new(Undo), cx);
        }
        4 => {
            result["undo"] = json!(editor.read(cx).text().len() == 0);
            w.dispatch_action(Box::new(Redo), cx);
        }
        5 => {
            result["redo"] = json!(editor.read(cx).value().as_str() == "中文📝");
            editor.update(cx, |state, cx| {
                state.set_search_query("中文", false, cx);
                let count = state.replace_all_search_matches("草稿", w, cx);
                result["replace"] = json!(count == 1 && state.value().as_str() == "草稿📝");
                state.close_search(cx);
            });
        }
        6 => {
            result["twoDirty"] = json!(s.tabs.iter().all(|t| t.dirty));
            result["flush"] = json!(s.flush(cx));
            let loaded = s.store().and_then(|store| store.load().ok());
            result["snapshot"] = json!(loaded.is_some_and(|v| v.tabs.len() == 2
                && v.tabs[0].draft.as_deref() == Some("草稿📝")
                && v.tabs[1].draft.as_deref() == Some("second")));
            editor.update(cx, |state, cx| {
                state.set_highlighter("rust", cx);
                state.set_folding(true, w, cx);
                state.set_value(
                    "fn main() {\n    let name = 1;\n    println!(\"{name}\");\n}\n",
                    w,
                    cx,
                );
            });
        }
        7..=65 => {
            if editor.read(cx).fold_candidates().is_empty() && step < 65 {
                cx.notify();
            } else {
                result["fold"] =
                    json!(editor.update(cx, |state, cx| state.set_folded(0, true, cx)));
                let _ = storage::atomic_write(&file, result.to_string().as_bytes());
                return;
            }
        }
        _ => return,
    }
    cx.on_next_frame(w, move |s, w, cx| {
        exercise(s, w, cx, file, step + 1, result)
    });
}
