//! Windows handoff. Never load a user profile, watcher or inbox with elevated rights.
//! The parent keeps its own draft. Only a deliberate Save in the child writes to disk.
use super::*;
use rfd::{MessageButtons, MessageDialog, MessageDialogResult};
use std::{
    fs,
    io::{Read, Write},
};
use windows::{
    Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    core::{HSTRING, PCWSTR, w},
};

const FLAG: &str = "--runepad-elevated-edit";
#[derive(serde::Serialize, serde::Deserialize)]
struct Draft {
    doc: Document,
    text: String,
}

pub fn is_request() -> bool {
    std::env::args_os().nth(1).is_some_and(|a| a == FLAG)
}

impl Workspace {
    pub(super) fn offer_elevated(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let tab = &self.tabs[index];
        if tab.doc.path.is_none() || self.composing(cx) {
            return;
        }
        let consent=MessageDialog::new().set_parent(w).set_title("Runepad")
            .set_description(self.tr("权限不足。将草稿复制到仅可保存原文件的管理员窗口？本窗口会保留未保存的草稿。","Access denied. Open a copy in an administrator window limited to this file? This draft will remain here."))
            .set_buttons(MessageButtons::YesNo).show();
        if !matches!(consent, MessageDialogResult::Yes) {
            return;
        }
        let draft = Draft {
            doc: tab.doc.clone(),
            text: tab.editor.read(cx).text().to_string(),
        };
        if let Err(e) = spawn(draft, cx) {
            self.warn(e, cx)
        }
    }
}

fn directory() -> Result<PathBuf, String> {
    let dir = directories::BaseDirs::new()
        .ok_or("Cannot locate local data")?
        .data_local_dir()
        .join("Runepad")
        .join("handoff");
    Ok(dir)
}

fn spawn(draft: Draft, cx: &mut Cx) -> Result<(), String> {
    let dir = directory()?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut file = tempfile::Builder::new()
        .prefix("draft-")
        .suffix(".json")
        .tempfile_in(&dir)
        .map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec(&draft).map_err(|e| e.to_string())?;
    file.write_all(&bytes)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    let name = file
        .path()
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Invalid temporary path")?;
    let args = HSTRING::from(format!("{FLAG} {name} {}", blake3::hash(&bytes)));
    let exe = HSTRING::from(
        std::env::current_exe()
            .map_err(|e| e.to_string())?
            .as_os_str(),
    );
    // SAFETY: both UTF-16 strings live through this synchronous call. The only
    // arguments are a fixed flag, generated basename and hex digest.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            &exe,
            &args,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        return Err("Elevation cancelled or unavailable.".into());
    }
    let delay = cx.background_executor().timer(Duration::from_secs(60));
    cx.spawn(async move |_, _| {
        delay.await;
        drop(file)
    })
    .detach();
    Ok(())
}

fn receive() -> Result<Draft, String> {
    let mut args = std::env::args_os().skip(2);
    let name = args
        .next()
        .and_then(|s| s.into_string().ok())
        .ok_or("Invalid request")?;
    let hash = args
        .next()
        .and_then(|s| s.into_string().ok())
        .ok_or("Missing digest")?;
    if !name.starts_with("draft-")
        || !name.ends_with(".json")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        || args.next().is_some()
    {
        return Err("Invalid handoff name".into());
    }
    let path = directory()?.join(name);
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("Handoff expired".into());
    }
    let mut bytes = vec![];
    fs::File::open(path)
        .and_then(|f| f.take(64 * 1024 * 1024).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if blake3::hash(&bytes).to_hex().as_str() != hash {
        return Err("Invalid handoff contents".into());
    }
    let draft: Draft = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let path = draft.doc.path.as_deref().ok_or("Expected existing file")?;
    if !path.is_absolute()
        || storage::canonical(path)? != path
        || draft.doc.fingerprint.is_none()
        || draft.text.len() > 10 * 1024 * 1024
    {
        return Err("Invalid target".into());
    }
    storage::select(&draft.doc, path)?;
    Ok(draft)
}

struct Restricted {
    editor: Entity<EditorState>,
    doc: Document,
    dirty: bool,
    _changes: Subscription,
}
impl Restricted {
    fn save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.doc.path.as_deref() else {
            return;
        };
        if self.editor.read(cx).is_composing() {
            return;
        }
        if MessageDialog::new()
            .set_parent(w)
            .set_title("Runepad · Administrator")
            .set_description(format!(
                "确认以管理员权限写入此文件？\nSave this file with administrator rights?\n{}",
                path.display()
            ))
            .set_buttons(MessageButtons::YesNo)
            .show()
            != MessageDialogResult::Yes
        {
            return;
        }
        let text = self.editor.read(cx).text().to_string();
        match storage::select(&self.doc, path)
            .and_then(|t| t.inspect())
            .and_then(|t| storage::write(&self.doc, t, &text))
        {
            Ok(doc) => {
                self.doc = doc;
                self.dirty = false;
                cx.notify();
            }
            Err(e) => alert(&e),
        }
    }
}
impl Render for Restricted {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        component::v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .key_context("Runepad")
            .on_action(cx.listener(|s, _: &ui::Save, w, cx| s.save(w, cx)))
            .child(
                component::h_flex()
                    .gap_3()
                    .p_2()
                    .child(
                        ui::tool("save", "save", "保存 · Save  Ctrl+S")
                            .on_click(cx.listener(|s, _, w, cx| s.save(w, cx))),
                    )
                    .child(if self.dirty {
                        "未保存 · Unsaved"
                    } else {
                        "已保存 · Saved"
                    }),
            )
            .child(
                div()
                    .min_h_0()
                    .flex_1()
                    .child(component::input::Editor::new(&self.editor).h_full()),
            )
    }
}
pub fn run_request() -> Result<(), String> {
    let draft = receive()?;
    gpui_kit::application()
        .with_assets(assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            ui::bind(cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let window = gpui_kit::open_window(WindowOptions::default(), cx, move |w, cx| {
                cx.new(|cx: &mut Context<Restricted>| {
                    let editor = cx.new(|cx| {
                        EditorState::new(w, cx)
                            .line_number(true)
                            .default_value(draft.text)
                    });
                    let changes = cx.subscribe(&editor, |s, _, e: &InputEvent, cx| {
                        if matches!(e, InputEvent::Change) {
                            s.dirty = true;
                            cx.notify()
                        }
                    });
                    editor.focus_handle(cx).focus(w, cx);
                    let weak = cx.weak_entity();
                    w.on_window_should_close(cx, move |w, cx| {
                        weak.update(cx, |s, cx| {
                            !s.editor.read(cx).is_composing()
                                && (!s.dirty
                                    || MessageDialog::new()
                                        .set_parent(w)
                                        .set_title("Runepad")
                                        .set_description(
                                            "放弃此窗口的修改？ Discard edits in this window?",
                                        )
                                        .set_buttons(MessageButtons::YesNo)
                                        .show()
                                        == MessageDialogResult::Yes)
                        })
                        .unwrap_or(false)
                    });
                    w.set_window_title(&format!(
                        "管理员窗口 · Administrator — {}",
                        draft.doc.path.as_deref().unwrap_or(Path::new("")).display()
                    ));
                    Restricted {
                        editor,
                        doc: draft.doc,
                        dirty: true,
                        _changes: changes,
                    }
                })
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
