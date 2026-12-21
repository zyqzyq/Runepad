//! Windows handoff. Never load a user profile, watcher or inbox with elevated rights.
//! The parent keeps its own draft. Only a deliberate Save in the child writes to disk.
use super::*;
use rfd::{MessageButtons, MessageDialog, MessageDialogResult};
use std::{
    fs,
    io::{Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{
            CreateEventW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForMultipleObjects,
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HSTRING, PCWSTR, w},
};

const FLAG: &str = "--runepad-elevated-edit";
const MAX_HANDOFF_BYTES: u64 = 64 * 1024 * 1024;
const LIFETIME: Duration = Duration::from_secs(60);
const READY_TIMEOUT: Duration = Duration::from_secs(15);
#[derive(serde::Serialize, serde::Deserialize)]
struct Draft {
    doc: Document,
    text: String,
}

// The child can only signal a pre-existing, per-request kernel event. Never
// write a status file to a directory controlled by a less privileged process.
// A receipt is informational only: it cannot authorize a save or drop a draft.
struct Receipt {
    ready: OwnedHandle,
    error: OwnedHandle,
}

impl Receipt {
    fn connect(args: &str, create: bool) -> Result<Self, String> {
        let id = blake3::hash(args.as_bytes());
        let event = |status: &str| -> Result<OwnedHandle, String> {
            let name = HSTRING::from(format!(r"Local\Runepad-{id}-{status}"));
            // SAFETY: the name lives through both calls. The parent creates
            // non-inheritable, initially unset events using its default DACL.
            // The child only asks to signal them. Each successful call returns
            // one new, owning handle, transferred exactly once to OwnedHandle.
            unsafe {
                if create {
                    let raw = CreateEventW(None, true, false, &name).map_err(|e| e.to_string())?;
                    let exists = GetLastError() == ERROR_ALREADY_EXISTS;
                    let owned = OwnedHandle::from_raw_handle(raw.0);
                    if exists {
                        return Err("Handoff receipt already exists.".into());
                    }
                    Ok(owned)
                } else {
                    let raw =
                        OpenEventW(EVENT_MODIFY_STATE, false, &name).map_err(|e| e.to_string())?;
                    Ok(OwnedHandle::from_raw_handle(raw.0))
                }
            }
        };
        Ok(Self {
            ready: event("ready")?,
            error: event("error")?,
        })
    }

    fn signal(&self, ready: bool) -> Result<(), String> {
        let handle = if ready { &self.ready } else { &self.error };
        // SAFETY: the event's owning handle is borrowed for the entire call.
        unsafe { SetEvent(HANDLE(handle.as_raw_handle())) }.map_err(|e| e.to_string())
    }

    fn poll(&self) -> Option<Result<(), String>> {
        let handles = [
            HANDLE(self.error.as_raw_handle()),
            HANDLE(self.ready.as_raw_handle()),
        ];
        // SAFETY: both handles are live during this zero-timeout wait.
        let result = unsafe { WaitForMultipleObjects(&handles, false, 0) };
        if result == WAIT_TIMEOUT {
            None
        } else if result == WAIT_OBJECT_0 {
            Some(Err(
                "管理员窗口未能接收草稿。Administrator editor rejected the draft.".into(),
            ))
        } else if result.0 == WAIT_OBJECT_0.0 + 1 {
            Some(Ok(()))
        } else {
            Some(Err(
                "无法读取回执。Could not read the handoff receipt.".into()
            ))
        }
    }
}

pub fn is_request() -> bool {
    std::env::args_os().nth(1).is_some_and(|a| a == FLAG)
}

impl Workspace {
    pub(super) fn offer_elevated(
        &mut self,
        index: usize,
        doc: Document,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(path) = doc.path.as_deref() else {
            return;
        };
        let consent = MessageDialog::new()
            .set_parent(w)
            .set_title("Runepad")
            .set_description(format!("{}\n{}", self.tr(
                "权限不足。将副本交给只能写入以下目标的管理员窗口？本窗口会保留原稿。",
                "Access denied. Open a copy in an administrator window limited to this destination? Your original will stay here.",
            ), path.display()))
            .set_buttons(MessageButtons::YesNo)
            .show();
        if !matches!(consent, MessageDialogResult::Yes) {
            return;
        }
        let tab = &mut self.tabs[index];
        let (id, revision) = (tab.id, tab.revision);
        let text = tab.editor.read(cx).text().clone();
        self.pending_save = doc.path.clone();
        tab.saving = true;
        self.watch.cancel_read(id);
        let work = cx.background_spawn(async move {
            prepare(
                &home()?,
                Draft {
                    doc,
                    text: text.to_string(),
                },
            )
        });
        cx.spawn_in(w, async move |weak, cx| {
            let launch = work.await;
            let valid = weak.update_in(cx, |this, _, cx| {
                this.tabs.iter().any(|tab| {
                    tab.id == id && tab.saving && tab.revision == revision
                }) && !this.composing(cx)
            }).unwrap_or(false);
            let result = if !valid {
                Err("草稿已更改，请确认输入后重试保存。Draft changed. Finish editing and retry the save.".into())
            } else {
                match launch.and_then(|(file, args)| spawn(&args).map(|receipt| (file, receipt))) {
                    Err(error) => Err(error),
                    Ok((file, receipt)) => {
                        let started = Instant::now();
                        let result = loop {
                            if let Some(result) = receipt.poll() {
                                break result;
                            }
                            if started.elapsed() >= READY_TIMEOUT {
                                break Err("未收到管理员窗口的回执。Administrator editor did not confirm receipt in time.".into());
                            }
                            cx.background_executor().timer(Duration::from_millis(60)).await;
                        };
                        drop(file);
                        result
                    }
                }
            };
            let _ = weak.update_in(cx, |this, w, cx| {
                let Some(index) = this.tabs.iter().position(|t| t.id == id && t.saving) else {
                    return;
                };
                this.pending_save = None;
                this.tabs[index].saving = false;
                if this.watch.take_recheck(id) {
                    this.read_again(index, false, None, w, cx);
                }
                let message = match result {
                    Err(e) => format!("{} · {e}", this.tr("管理员移交未确认，原稿已保留", "Handoff unconfirmed. Original kept")),
                    Ok(()) if this.tabs[index].revision != revision || this.composing(cx) => this.tr(
                        "管理员窗口已接收先前版本。后续修改仍在此窗口。",
                        "Administrator editor received the earlier version. Later edits remain here.",
                    ).into(),
                    Ok(()) => this.tr(
                        "管理员窗口已接收副本，请在那里确认保存。此窗口保留原稿。",
                        "Copy received. Confirm Save in the administrator window. The original stays here.",
                    ).into(),
                };
                this.warn(message, cx);
            });
        })
        .detach();
    }
}

fn home() -> Result<PathBuf, String> {
    std::env::var_os("RUNEPAD_HOME")
        .or_else(|| std::env::var_os("RUNEPAD_GPUI_HOME"))
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|b| b.data_local_dir().join("Runepad")))
        .ok_or("Cannot locate Runepad data")?
        .canonicalize()
        .map_err(|e| e.to_string())
}

fn directory(home: &Path) -> Result<PathBuf, String> {
    let dir = home.join("handoff");
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) || storage::canonical(&dir)? != dir {
        return Err("Invalid handoff directory".into());
    }
    Ok(dir)
}

fn prepare(home: &Path, draft: Draft) -> Result<(tempfile::TempPath, String), String> {
    let dir = home.join("handoff");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut file = tempfile::Builder::new()
        .prefix("draft-")
        .rand_bytes(20)
        .suffix(".json")
        .tempfile_in(directory(home)?)
        .map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec(&draft).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_HANDOFF_BYTES {
        return Err("The handoff draft exceeds the transfer limit.".into());
    }
    file.write_all(&bytes)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    let name = file
        .path()
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Invalid temporary path")?;
    let args = format!("{FLAG} {name} {}", blake3::hash(&bytes));
    // Close the writing handle before the other process checks the timestamp.
    Ok((file.into_temp_path(), args))
}

fn spawn(args: &str) -> Result<Receipt, String> {
    let receipt = Receipt::connect(args, true)?;
    let args = HSTRING::from(args);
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
    Ok(receipt)
}

fn receive() -> Result<(Draft, Receipt), String> {
    let mut args = std::env::args_os().skip(2);
    let name = args
        .next()
        .and_then(|s| s.into_string().ok())
        .ok_or("Invalid request")?;
    let hash = args
        .next()
        .and_then(|s| s.into_string().ok())
        .ok_or("Missing digest")?;
    if args.next().is_some() {
        return Err("Invalid handoff arguments".into());
    }
    let receipt = Receipt::connect(&format!("{FLAG} {name} {hash}"), false)?;
    match home().and_then(|root| read_request(&root, &name, &hash)) {
        Ok(draft) => Ok((draft, receipt)),
        Err(e) => {
            let _ = receipt.signal(false);
            Err(e)
        }
    }
}

fn read_request(home: &Path, name: &str, hash: &str) -> Result<Draft, String> {
    if !name.starts_with("draft-")
        || !name.ends_with(".json")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        || hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Invalid handoff arguments".into());
    }
    let path = directory(home)?.join(name);
    let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
    if !meta.is_file()
        || storage::canonical(&path)? != path
        || meta.len() > MAX_HANDOFF_BYTES
        || meta
            .modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_none_or(|age| age > LIFETIME)
    {
        return Err("Handoff expired".into());
    }
    let mut bytes = vec![];
    fs::File::open(path)
        .and_then(|f| f.take(MAX_HANDOFF_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_HANDOFF_BYTES || blake3::hash(&bytes).to_hex().as_str() != hash {
        return Err("Invalid handoff contents".into());
    }
    let mut draft: Draft = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    target(home, &draft.doc)?;
    draft.doc.large_on_disk = storage::encoded_document(&draft.doc, &draft.text)?.len() >= LARGE;
    Ok(draft)
}

fn target(home: &Path, doc: &Document) -> Result<storage::Target, String> {
    let path = doc.path.as_deref().ok_or("Missing target")?;
    if !path.is_absolute() || session::is_internal_for_handoff(home, path) {
        return Err("Invalid target".into());
    }
    storage::Target::from_handoff(doc)
}

// This capability is never derived from editor state or a selection. Only
// successful writes may advance its expected fingerprint.
pub(super) struct Destination(Document);

impl Workspace {
    fn restricted(draft: Draft, w: &mut Window, cx: &mut Cx) -> Self {
        let mut this = Self::empty(
            Access::Restricted(Destination(draft.doc.clone())),
            Layout::default(),
            w,
            cx,
        );
        this.append(draft.doc, draft.text, true, None, w, cx);
        this.loading = false;
        this.tabs[0].editor.focus_handle(cx).focus(w, cx);
        this.sync_title(w);
        let weak = cx.weak_entity();
        w.on_window_should_close(cx, move |w, cx| {
            weak.update(cx, |s, cx| s.can_close_restricted(w, cx))
                .unwrap_or(false)
        });
        this
    }

    pub(super) fn restricted_title(&self, w: &mut Window) {
        if let Access::Restricted(Destination(doc)) = &self.access
            && let Some(path) = &doc.path
        {
            w.set_window_title(&format!(
                "{}管理员窗口 · Administrator — {}",
                if self.tabs.iter().any(|t| t.dirty) {
                    "• "
                } else {
                    ""
                },
                path.display()
            ));
        }
    }

    fn can_close_restricted(&self, w: &Window, cx: &App) -> bool {
        !self.tabs.iter().any(|t| t.saving)
            && !self.composing(cx)
            && (!self.tabs.iter().any(|t| t.dirty)
                || MessageDialog::new()
                    .set_parent(w)
                    .set_title("Runepad")
                    .set_description(self.tr("放弃此窗口的修改？", "Discard edits in this window?"))
                    .set_buttons(MessageButtons::YesNo)
                    .show()
                    == MessageDialogResult::Yes)
    }

    pub(super) fn close_restricted(&self, w: &mut Window, cx: &App) {
        if self.can_close_restricted(w, cx) {
            w.remove_window();
        }
    }

    pub(super) fn save_restricted(&mut self, w: &mut Window, cx: &mut Cx) {
        let (Access::Restricted(Destination(doc)), [tab]) = (&self.access, self.tabs.as_slice())
        else {
            return;
        };
        let Some(path) = doc.path.as_deref() else {
            return;
        };
        if tab.doc.path != doc.path || !tab.dirty || tab.saving || self.composing(cx) {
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
        let (id, revision) = (tab.id, tab.revision);
        let doc = doc.clone();
        let text = tab.editor.read(cx).text().clone();
        self.tabs[0].saving = true;
        cx.notify();
        let work = cx.background_spawn(async move {
            let home = home()?;
            let destination = target(&home, &doc)?;
            storage::write_checked(&doc, destination, &text.to_string(), |path| {
                session::is_internal_for_handoff(&home, path)
            })
            .map(|written| (written, text))
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = work.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                let (Access::Restricted(destination), [tab]) =
                    (&mut this.access, this.tabs.as_mut_slice())
                else {
                    return;
                };
                if tab.id != id || !tab.saving {
                    return;
                }
                tab.saving = false;
                match result {
                    Ok((doc, text)) => {
                        destination.0 = doc.clone();
                        this.complete_write(0, doc, text, revision, w, cx);
                        this.sync_title(w);
                    }
                    Err(storage::SaveError::Failed(e)) => alert(&e),
                    Err(storage::SaveError::PermissionDenied(_)) => alert(
                        "管理员窗口仍无写入权限。\nAccess denied even with administrator rights.",
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
pub fn run_request() -> Result<(), String> {
    let (draft, receipt) = receive()?;
    gpui_kit::application()
        .with_assets(assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            component::set_locale(&Layout::default().locale);
            ui::bind(cx);
            search::bind(cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let window = gpui_kit::open_window(WindowOptions::default(), cx, move |w, cx| {
                cx.new(|cx| Workspace::restricted(draft, w, cx))
            });
            cx.spawn(async move |cx| match window.await {
                Ok(_) => {
                    if let Err(e) = receipt.signal(true) {
                        alert(&format!(
                            "无法确认已收到副本。Could not acknowledge the copy.\n{e}"
                        ));
                    }
                }
                Err(e) => {
                    let _ = receipt.signal(false);
                    alert(&e.to_string());
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[cfg(feature = "ui-tests")]
    #[gpui_kit::test]
    fn restricted_workspace_shares_editing_without_profile_or_open_actions(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::{base::Root, test::TestWindowExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("one.txt");
        fs::write(&path, "disk").unwrap();
        let doc = storage::read(&path).unwrap().0;
        let mut view = None;
        cx.update(|cx| {
            gpui_kit::init(cx);
            ui::bind(cx);
            search::bind(cx);
        });
        let window = cx.add_window(|w, cx| {
            let workspace = cx.new(|cx| {
                Workspace::restricted(
                    Draft {
                        doc,
                        text: "draft".into(),
                    },
                    w,
                    cx,
                )
            });
            view = Some(workspace.clone());
            Root::new(workspace, w, cx)
        });
        let view = view.unwrap();
        cx.run_until_parked();
        let render = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, w, cx| w.render_frame(cx))
                .unwrap();
        };
        render(cx);
        for key in ["ctrl-n", "ctrl-b", "ctrl-=", "ctrl-alt-f"] {
            cx.simulate_keystrokes(window.into(), key);
            render(cx);
        }
        cx.update_window(window.into(), |_, w, cx| {
            view.update(cx, |s, cx| {
                assert!(s.store().is_none());
                assert_eq!(s.layout.font_size, Layout::default().font_size + 1);
                assert_eq!(s.layout.collapsed, Layout::default().collapsed);
                assert!(
                    s.tabs[0]
                        .search
                        .as_ref()
                        .is_some_and(search::Panel::visible)
                );
                s.open(vec![path.clone()], w, cx);
                s.schedule(cx);
                assert!(!s.flush(cx));
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let s = view.read(cx);
            assert!(s.debounce.is_none());
            assert_eq!(s.tabs.len(), 1);
            assert!(s.tabs[0].dirty);
            assert_eq!(s.tabs[0].editor.read(cx).text().to_string(), "draft");
        });
        assert_eq!(fs::read(&path).unwrap(), b"disk");
    }

    #[test]
    fn handoff_receipts_are_per_request_and_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let request = dir.path().to_string_lossy();
        assert!(Receipt::connect(&request, false).is_err());
        let parent = Receipt::connect(&request, true).unwrap();
        assert!(Receipt::connect(&request, true).is_err());
        assert!(Receipt::connect(&format!("{request}-other"), false).is_err());
        assert_eq!(parent.poll(), None);
        let child = Receipt::connect(&request, false).unwrap();
        child.signal(true).unwrap();
        assert_eq!(parent.poll(), Some(Ok(())));
        child.signal(false).unwrap();
        assert!(parent.poll().unwrap().is_err());
        drop(child);
        drop(parent);
        assert!(Receipt::connect(&request, false).is_err());
    }

    #[test]
    fn handoff_requires_known_content_and_an_unchanged_destination() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let path = home.join("原文 test.txt");
        fs::write(&path, b"original").unwrap();
        let draft = Draft {
            doc: storage::read(&path).unwrap().0,
            text: "未保存".into(),
        };
        let (file, args) = prepare(&home, draft).unwrap();
        let parts: Vec<_> = args.split_ascii_whitespace().collect();
        assert_eq!(parts.len(), 3);
        let (name, digest) = (parts[1], parts[2]);
        assert!(read_request(&home, "../draft-bad.json", digest).is_err());
        assert!(read_request(&home, name, "bad-digest").is_err());
        assert!(read_request(&home, name, &"0".repeat(64)).is_err());
        let received = read_request(&home, name, digest).unwrap();
        assert_eq!(received.text, "未保存");
        assert_eq!(fs::read(&path).unwrap(), b"original");
        fs::write(&path, b"external").unwrap();
        assert!(read_request(&home, name, digest).is_err());
        assert!(target(&home, &received.doc).is_err());
        drop(file);
        assert!(!home.join("handoff").join(name).exists());
    }

    #[test]
    fn handoff_without_hash_is_create_only_and_excludes_recovery_data() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let path = home.join("new.txt");
        let doc = Document {
            path: Some(path.clone()),
            ..Document::default()
        };
        let reservation = target(&home, &doc).unwrap();
        fs::write(&path, b"other").unwrap();
        assert!(storage::write(&doc, reservation, "mine").is_err());
        assert!(target(&home, &doc).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"other");
        let reserved = home.join("session.json");
        fs::write(&reserved, b"reserved").unwrap();
        assert!(target(&home, &storage::read(&reserved).unwrap().0).is_err());
    }
}
