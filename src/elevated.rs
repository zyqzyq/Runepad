//! Windows handoff. Never load a user profile, watcher or inbox with elevated rights.
//! The parent keeps its own draft. Only a deliberate Save in the child writes to disk.
use super::*;
mod profile;
use rfd::{AsyncMessageDialog, MessageButtons, MessageDialogResult, MessageLevel};
use std::{
    fs,
    io::{Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            Threading::{
                CreateEventW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForMultipleObjects,
            },
        },
        UI::{
            Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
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
    root: PathBuf,
    // Only the sender keeps the mapping live, through acknowledgement.
    _profile: Option<OwnedHandle>,
}

impl Receipt {
    fn connect(args: &str, sender: Option<&Path>) -> Result<Self, String> {
        let (root, mapping) = match sender {
            Some(root) => (root.to_owned(), Some(profile::publish(args, root)?)),
            None => (profile::read(args)?, None),
        };
        // Bind the receipts to both the request and the sender's exact path.
        // A substituted mapping cannot redirect a live request to another home.
        let id = blake3::Hasher::new()
            .update(args.as_bytes())
            .update(&[0])
            .update(root.as_os_str().as_encoded_bytes())
            .finalize();
        let event = |status: &str| -> Result<OwnedHandle, String> {
            let name = HSTRING::from(format!(r"Local\Runepad-{id}-{status}"));
            // SAFETY: the name lives through both calls. The parent creates
            // non-inheritable, initially unset events using its default DACL.
            // The child only asks to signal them. Each successful call returns
            // one new, owning handle, transferred exactly once to OwnedHandle.
            unsafe {
                if sender.is_some() {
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
            root,
            _profile: mapping,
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
        let Some(root) = self.store().map(|store| store.handoff_home().to_owned()) else {
            return;
        };
        if self.native_dialog || self.composing(cx) || self.tabs.iter().any(|t| t.saving) {
            self.warn(self.tr(
                "权限不足，原稿已保留。请关闭对话框并完成输入后重试。",
                "Access denied. Original kept. Close dialogs and finish editing before retrying.",
            ).into(), cx);
            return;
        }
        let dialog = AsyncMessageDialog::new()
            .set_parent(w)
            .set_title("Runepad")
            .set_description(format!("{}\n{}", self.tr(
                "权限不足。将副本交给只能写入以下目标的管理员窗口？本窗口会保留原稿。",
                "Access denied. Open a copy in an administrator window limited to this destination? Your original will stay here.",
            ), path.display()))
            .set_buttons(MessageButtons::YesNo);
        // Keep the destination reserved until cancellation or receipt, including
        // while the user is choosing whether to grant permission.
        let tab = &mut self.tabs[index];
        let (id, revision) = (tab.id, tab.revision);
        let text = tab.editor.read(cx).text().clone();
        self.pending_save = doc.path.clone();
        tab.saving = true;
        self.watch.cancel_read(id);
        self.native_dialog = true;
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let consent = dialog.show().await;
            let Ok(true) = weak.update_in(cx, |this, w, cx| {
                if !this.approve_reservation(id, revision, consent, w, cx) {
                    return false;
                }
                // Keep other native dialogs out until the system prompt ends.
                this.native_dialog = true;
                true
            }) else {
                return;
            };
            let prepared = cx.background_spawn(async move {
                prepare(&root, Draft { doc, text: text.to_string() })
            }).await;
            let valid = weak
                .update_in(cx, |this, _, cx| this.reservation_current(id, revision, cx))
                .unwrap_or(false);
            let launch = if !valid {
                Err("草稿已更改，请确认输入后重试保存。Draft changed. Finish editing and retry the save.".into())
            } else {
                launch_prepared(prepared).await
            };
            let _ = weak.update_in(cx, |this, _, _| this.native_dialog = false);
            let result = match launch {
                Err(error) => Err(error),
                Ok((_file, receipt)) => {
                    let started = Instant::now();
                    loop {
                        if let Some(result) = receipt.poll() {
                            break result;
                        }
                        if started.elapsed() >= READY_TIMEOUT {
                            break Err("未收到管理员窗口的回执。Administrator editor did not confirm receipt in time.".into());
                        }
                        cx.background_executor().timer(Duration::from_millis(60)).await;
                    }
                }
            };
            let _ = weak.update_in(cx, |this, w, cx| {
                let Some(index) = this.release_reservation(id, w, cx) else {
                    return;
                };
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

fn verify_profile(root: &Path) -> Result<(), String> {
    use std::path::{Component, Prefix};
    // The original working directory may also be lost. Never resolve an
    // inherited relative override against the elevated process's directory.
    let explicit = std::env::var_os("RUNEPAD_HOME")
        .or_else(|| std::env::var_os("RUNEPAD_GPUI_HOME"))
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    // With no independent override, do not follow a device or UNC address
    // obtained solely from an unprivileged mapping, even for metadata.
    let expected = match explicit {
        Some(path) => path.canonicalize().as_deref().ok() == Some(root),
        None => matches!(root.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::VerbatimDisk(_) | Prefix::Disk(_))),
    };
    if !expected || storage::canonical(root)? != root {
        return Err("移交目录已更改，原稿已保留。Handoff profile changed. Original kept.".into());
    }
    Ok(())
}

fn directory(home: &Path) -> Result<PathBuf, String> {
    let dir = home.join("handoff");
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) || storage::canonical(&dir)? != dir {
        return Err(
            "移交目录不可用，原稿已保留。Handoff directory unavailable. Original kept.".into(),
        );
    }
    Ok(dir)
}

struct Prepared {
    file: tempfile::TempPath,
    args: String,
    receipt: Receipt,
}

fn prepare(home: &Path, draft: Draft) -> Result<Prepared, String> {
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
    Ok(Prepared {
        file: file.into_temp_path(),
        receipt: Receipt::connect(&args, Some(home))?,
        args,
    })
}

type Launch = Result<Receipt, String>;

// Shell execution may block on consent or dispatch COM messages. No window,
// App borrow or editor state crosses onto this single-use STA thread.
fn shell_worker(
    launch: impl FnOnce() -> Launch + Send + 'static,
) -> Result<async_channel::Receiver<Launch>, String> {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("Runepad handoff".into())
        .spawn(move || {
            // SAFETY: a fresh thread initializes its own apartment. Every
            // successful initialization is balanced on the same thread.
            let initialized =
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
            let result = if initialized.is_ok() {
                let result = launch();
                unsafe { CoUninitialize() };
                result
            } else {
                Err(initialized.message())
            };
            let _ = tx.try_send(result);
        })
        .map_err(|e| e.to_string())?;
    Ok(rx)
}

async fn launch_prepared(
    prepared: Result<Prepared, String>,
) -> Result<(tempfile::TempPath, Receipt), String> {
    let Prepared {
        file,
        args,
        receipt,
    } = prepared?;
    let result = shell_worker(move || {
        spawn(&args)?;
        Ok(receipt)
    })?;
    let receipt = result.recv().await.map_err(|e| e.to_string())??;
    Ok((file, receipt))
}

fn spawn(args: &str) -> Result<(), String> {
    let args = HSTRING::from(args);
    let exe = HSTRING::from(
        std::env::current_exe()
            .map_err(|e| e.to_string())?
            .as_os_str(),
    );
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the strings stay alive throughout this synchronous call. The
    // worker has no message loop. Arguments remain a fixed flag, generated
    // basename and digest. No process handle or writable status path requested.
    if unsafe { ShellExecuteExW(&mut request) }.is_err() {
        return Err("Elevation cancelled or unavailable.".into());
    }
    Ok(())
}

fn receive(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<(Draft, Receipt, PathBuf), String> {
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
    let receipt = Receipt::connect(&format!("{FLAG} {name} {hash}"), None)?;
    let root = receipt.root.clone();
    match verify_profile(&root).and_then(|()| read_request(&root, &name, &hash)) {
        Ok(draft) => Ok((draft, receipt, root)),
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
pub(super) struct Destination {
    doc: Document,
    // Keep the root that verified this transfer. Resolving a relative home
    // again after a dialog could select another profile.
    root: PathBuf,
}

impl Workspace {
    fn restricted(draft: Draft, root: PathBuf, w: &mut Window, cx: &mut Cx) -> Self {
        let mut this = Self::empty(
            Access::Restricted(Destination {
                doc: draft.doc.clone(),
                root,
            }),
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
        if let Access::Restricted(Destination { doc, .. }) = &self.access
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

    fn confirm_restricted(
        &mut self,
        dialog: impl Future<Output = MessageDialogResult> + 'static,
        w: &mut Window,
        cx: &mut Cx,
        approved: fn(&mut Self, &mut Window, &mut Cx),
    ) {
        let [tab] = self.tabs.as_slice() else { return };
        let (id, revision) = (tab.id, tab.revision);
        self.show_dialog(w, cx, dialog, move |this, answer, w, cx| {
            if answer == MessageDialogResult::Yes
                && let (Access::Restricted(Destination { doc, .. }), [tab]) =
                    (&this.access, this.tabs.as_slice())
                && tab.id == id
                && tab.revision == revision
                && tab.doc.path == doc.path
                && tab.dirty
                && !tab.saving
            {
                approved(this, w, cx);
            }
        });
    }

    fn can_close_restricted(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        self.close_restricted_with(w, cx, |this, w, lost_copy| {
            let question = if lost_copy {
                this.tr(
                    "磁盘文件已丢失、无法访问或已被清空。此窗口没有恢复草稿。确定放弃窗口中的内容？",
                    "The saved file is missing, unavailable or empty. This window has no recovery draft. Discard its contents?",
                )
            } else {
                this.tr("放弃此窗口的修改？", "Discard edits in this window?")
            };
            let dialog = AsyncMessageDialog::new()
                .set_parent(w)
                .set_title("Runepad")
                .set_description(question)
                .set_buttons(MessageButtons::YesNo);
            async move { dialog.show().await }
        })
    }

    fn close_restricted_with<F: Future<Output = MessageDialogResult> + 'static>(
        &mut self,
        w: &mut Window,
        cx: &mut Cx,
        prompt: impl FnOnce(&Self, &mut Window, bool) -> F,
    ) -> bool {
        if self.native_dialog || self.tabs.iter().any(|t| t.saving) || self.composing(cx) {
            return false;
        }
        let [tab] = self.tabs.as_mut_slice() else {
            return false;
        };
        // The normal window has the original handoff, not later changes
        // saved here. This window has neither a watcher nor a checkpoint.
        let was_clean = !tab.dirty;
        tab.protect_missing(cx);
        if !tab.dirty {
            return true;
        }
        if was_clean {
            self.sync_title(w);
            self.warn(self.tr(
                "磁盘文件已丢失、无法访问或已被清空。请先复制需要保留的内容。",
                "The saved file is missing, unavailable or empty. Copy any text you want to keep first.",
            ).into(), cx);
        }
        self.confirm_restricted(prompt(self, w, was_clean), w, cx, |_, w, _| {
            w.remove_window()
        });
        // Reject the initial close event while confirmation is pending.
        false
    }

    pub(super) fn close_restricted(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.can_close_restricted(w, cx) {
            w.remove_window();
        }
    }

    pub(super) fn save_restricted(&mut self, w: &mut Window, cx: &mut Cx) {
        let (Access::Restricted(Destination { doc, .. }), [tab]) =
            (&self.access, self.tabs.as_slice())
        else {
            return;
        };
        let Some(path) = doc.path.as_deref() else {
            return;
        };
        if self.native_dialog
            || tab.doc.path != doc.path
            || !tab.dirty
            || tab.saving
            || self.composing(cx)
        {
            return;
        }
        let dialog = AsyncMessageDialog::new()
            .set_parent(w)
            .set_title("Runepad · Administrator")
            .set_description(format!(
                "确认以管理员权限写入此文件？\nSave this file with administrator rights?\n{}",
                path.display()
            ))
            .set_buttons(MessageButtons::YesNo);
        self.confirm_restricted(
            async move { dialog.show().await },
            w,
            cx,
            Self::write_restricted,
        );
    }

    fn write_restricted(&mut self, w: &mut Window, cx: &mut Cx) {
        let (Access::Restricted(Destination { doc, root }), [tab]) =
            (&self.access, self.tabs.as_slice())
        else {
            return;
        };
        let (id, revision) = (tab.id, tab.revision);
        let doc = doc.clone();
        let home = root.clone();
        let text = tab.editor.read(cx).text().clone();
        self.tabs[0].saving = true;
        cx.notify();
        let work = cx.background_spawn(async move {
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
                        destination.doc = doc.clone();
                        this.complete_write(0, doc, text, revision, w, cx);
                        this.sync_title(w);
                    }
                    Err(error) => {
                        let message = match error {
                            storage::SaveError::Failed(e) => e,
                            storage::SaveError::PermissionDenied(_) =>
                                "管理员窗口仍无写入权限。\nAccess denied even with administrator rights.".into(),
                        };
                        if this.native_dialog || this.composing(cx) {
                            this.warn(message, cx);
                        } else {
                            let dialog = error_dialog(message).set_parent(w);
                            this.show_dialog(w, cx, async move { dialog.show().await }, |_, _, _, _| {});
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn error_dialog(message: String) -> AsyncMessageDialog {
    AsyncMessageDialog::new()
        .set_title("Runepad")
        .set_level(MessageLevel::Error)
        .set_description(message)
}

pub fn run_request() -> Result<(), String> {
    let (draft, receipt, root) = receive(std::env::args_os().skip(2))?;
    gpui_kit::application()
        .with_assets(assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            component::set_locale(&Layout::default().locale);
            ui::bind(cx);
            search::bind(cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let window = gpui_kit::open_window(WindowOptions::default(), cx, move |w, cx| {
                cx.new(|cx| Workspace::restricted(draft, root, w, cx))
            });
            cx.spawn(async move |cx| match window.await {
                Ok(_) => {
                    if let Err(e) = receipt.signal(true) {
                        error_dialog(format!(
                            "无法确认已收到副本。Could not acknowledge the copy.\n{e}"
                        ))
                        .show()
                        .await;
                    }
                }
                Err(e) => {
                    let _ = receipt.signal(false);
                    error_dialog(e.to_string()).show().await;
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
    fn restricted_fixture(cx: &mut TestAppContext) -> crate::ui_tests::Fixture {
        use gpui_kit::base::Root;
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
                    dir.path().canonicalize().unwrap(),
                    w,
                    cx,
                )
            });
            view = Some(workspace.clone());
            Root::new(workspace, w, cx)
        });
        cx.run_until_parked();
        crate::ui_tests::Fixture {
            view: view.unwrap(),
            window,
            _home: dir,
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui_kit::test]
    fn restricted_workspace_shares_editing_without_profile_or_open_actions(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::test::TestWindowExt;
        let app = restricted_fixture(cx);
        let (window, view, path) = (app.window, app.view, app._home.path().join("one.txt"));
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

    #[cfg(feature = "ui-tests")]
    #[gpui_kit::test]
    fn restricted_close_rechecks_disk_after_saving_newer_edits(cx: &mut TestAppContext) {
        for deleted in [true, false] {
            let app = restricted_fixture(cx);
            app.input(cx, "newer-");
            let path = app._home.path().join("one.txt");
            cx.update_window(app.window.into(), |_, w, cx| {
                app.view.update(cx, |s, cx| {
                    let tab = &s.tabs[0];
                    let text = tab.editor.read(cx).text().clone();
                    let target = storage::Target::from_handoff(&tab.doc).unwrap();
                    let written = storage::write(&tab.doc, target, &text.to_string()).unwrap();
                    let Access::Restricted(dest) = &mut s.access else {
                        unreachable!()
                    };
                    dest.doc = written.clone();
                    assert!(s.complete_write(0, written, text, tab.revision, w, cx));
                    assert!(s.can_close_restricted(w, cx));
                    if deleted {
                        fs::remove_file(&path).unwrap();
                    } else {
                        fs::write(&path, b"").unwrap();
                    }
                    assert!(!s.close_restricted_with(w, cx, |_, _, lost_copy| {
                        assert!(lost_copy);
                        std::future::ready(MessageDialogResult::No)
                    }));
                    assert!(s.native_dialog);
                    assert!(s.tabs[0].dirty);
                    assert!(s.tabs[0].baseline.is_none());
                });
            })
            .unwrap();
            cx.run_until_parked();
            cx.update(|cx| {
                let view = app.view.read(cx);
                assert!(!view.native_dialog);
                assert!(view.tabs[0].dirty);
                assert!(view.notice.is_some());
            });
            assert_eq!(app.text(cx), "newer-draft");
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui_kit::test]
    fn confirmed_restricted_write_keeps_later_edits_until_confirmed_again(cx: &mut TestAppContext) {
        let app = restricted_fixture(cx);
        let path = app._home.path().join("one.txt");
        for (first, expected) in [(true, "draft"), (false, "newer-draft")] {
            cx.update_window(app.window.into(), |_, w, cx| {
                app.view.update(cx, |s, cx| {
                    s.confirm_restricted(
                        std::future::ready(MessageDialogResult::Yes),
                        w,
                        cx,
                        if first {
                            |s, w, cx| {
                                s.write_restricted(w, cx);
                                assert!(s.tabs[0].saving);
                                s.tabs[0]
                                    .editor
                                    .update(cx, |ed, cx| ed.replace("newer-", w, cx));
                            }
                        } else {
                            Workspace::write_restricted
                        },
                    );
                });
            })
            .unwrap();
            cx.run_until_parked();
            assert_eq!(fs::read_to_string(&path).unwrap(), expected);
            assert_eq!(app.text(cx), "newer-draft");
            cx.update(|cx| {
                let view = app.view.read(cx);
                assert_eq!(view.tabs[0].dirty, first);
                assert!(!view.tabs[0].saving && !view.native_dialog);
                assert!(view.store().is_none());
            });
        }
        assert!(!app._home.path().join("session.json").exists());
    }

    #[cfg(feature = "ui-tests")]
    #[gpui_kit::test]
    fn restricted_confirmation_accepts_only_the_original_revision(cx: &mut TestAppContext) {
        use MessageDialogResult::{Cancel, No, Yes};
        let app = restricted_fixture(cx);
        for (answer, changed) in [(No, false), (Cancel, false), (Yes, true), (Yes, false)] {
            let expected = answer == Yes && !changed;
            cx.update_window(app.window.into(), |_, w, cx| {
                app.view.update(cx, |s, cx| {
                    s.confirm_restricted(std::future::ready(answer), w, cx, |s, _, _| {
                        s.notice = Some("approved".into());
                    });
                    assert!(s.native_dialog);
                    assert!(!s.can_close_restricted(w, cx));
                    s.save_restricted(w, cx);
                    if changed {
                        s.tabs[0].revision += 1;
                    }
                });
            })
            .unwrap();
            cx.run_until_parked();
            cx.update(|cx| {
                let s = app.view.read(cx);
                assert!(!s.native_dialog);
                assert!(s.tabs[0].dirty && !s.tabs[0].saving);
                assert_eq!(s.notice.as_deref() == Some("approved"), expected);
            });
        }
        assert_eq!(fs::read(app._home.path().join("one.txt")).unwrap(), b"disk");
    }

    #[cfg(feature = "ui-tests")]
    #[gpui_kit::test]
    fn restricted_dialog_does_not_approve_or_close_during_composition(cx: &mut TestAppContext) {
        let app = restricted_fixture(cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.confirm_restricted(
                    std::future::ready(MessageDialogResult::Yes),
                    w,
                    cx,
                    |s, _, _| s.tabs[0].saving = true,
                );
                assert!(s.native_dialog);
                s.tabs[0].editor.update(cx, |state, cx| {
                    state.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
                });
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                assert!(!s.native_dialog && !s.tabs[0].saving);
                assert!(s.composing(cx));
                assert!(!s.can_close_restricted(w, cx));
                s.save_restricted(w, cx);
                assert!(!s.native_dialog);
                s.tabs[0].editor.update(cx, |state, cx| {
                    state.replace_text_in_range(None, "中", w, cx);
                });
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "中draft");
        assert_eq!(fs::read(app._home.path().join("one.txt")).unwrap(), b"disk");
    }

    #[cfg(feature = "ui-tests")]
    #[gpui_kit::test]
    fn cancelled_or_stale_handoff_releases_the_save_reservation(cx: &mut TestAppContext) {
        use MessageDialogResult::{Cancel, No, Yes};
        let app = crate::ui_tests::Fixture::new(cx, "draft");
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let id = s.tabs[0].id;
                for (answer, changed) in [(No, false), (Cancel, false), (Yes, true)] {
                    let rev = s.tabs[0].revision;
                    s.tabs[0].saving = true;
                    s.pending_save = Some(app._home.path().join("target.txt"));
                    s.native_dialog = true;
                    if changed {
                        s.tabs[0].revision += 1;
                    }
                    assert!(!s.approve_reservation(id, rev, answer, w, cx));
                    assert!(!s.native_dialog && s.pending_save.is_none());
                    assert!(s.tabs[0].dirty && !s.tabs[0].saving);
                    assert_eq!(s.tabs[0].editor.read(cx).text().to_string(), "draft");
                }
            });
        })
        .unwrap();
    }

    #[test]
    fn shell_worker_keeps_a_pending_or_cancelled_prompt_off_the_caller() {
        let caller = std::thread::current().id();
        let (release, wait) = std::sync::mpsc::channel();
        let receiver = shell_worker(move || {
            assert_ne!(caller, std::thread::current().id());
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            Err("cancelled".into())
        })
        .unwrap();
        assert!(receiver.try_recv().is_err());
        release.send(()).unwrap();
        assert!(matches!(receiver.recv_blocking().unwrap(), Err(e) if e == "cancelled"));
    }

    // Launch only this test in another ordinary process. No ShellExecute,
    // native dialog, user profile, or administrator token is involved.
    #[test]
    fn handoff_receipt_crosses_processes_and_rejects_another_profile() {
        const CHILD: &str = "RUNEPAD_TEST_HANDOFF";
        if let Some(request) = std::env::var_os(CHILD) {
            let args = request.to_str().unwrap().split_ascii_whitespace();
            if let Ok((draft, receipt, root)) = receive(args.skip(1).map(Into::into)) {
                assert_eq!(draft.text, "合成文本");
                assert_eq!(root, Path::new("../测试 profile").canonicalize().unwrap());
                receipt.signal(true).unwrap();
            }
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("测试 profile");
        let other = dir.path().join("other");
        fs::create_dir(&other).unwrap();
        let store = Store::open(&profile).unwrap();
        let path = dir.path().join("ordinary document.txt");
        fs::write(&path, "original").unwrap();
        for (override_dir, accepted) in [
            (Some(&profile), true),
            (Some(&other), false),
            (None, true), // Simulate runas rebuilding the environment.
        ] {
            let draft = Draft {
                doc: storage::read(&path).unwrap().0,
                text: "合成文本".into(),
            };
            let Prepared {
                file,
                args,
                receipt: parent,
            } = prepare(store.handoff_home(), draft).unwrap();
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args(["--exact", "elevated::tests::handoff_receipt_crosses_processes_and_rejects_another_profile"])
                .env(CHILD, args)
                .env_remove("RUNEPAD_HOME")
                .env_remove("RUNEPAD_GPUI_HOME")
                .env_remove("RUNEPAD_LEGACY_DIR")
                .current_dir(&other);
            if let Some(root) = override_dir {
                command.env("RUNEPAD_HOME", root);
            }
            let child = command.output().unwrap();
            assert!(child.status.success());
            assert_eq!(parent.poll().unwrap().is_ok(), accepted);
            drop(file);
            assert_eq!(fs::read(&path).unwrap(), b"original");
            assert_eq!(fs::read_dir(profile.join("handoff")).unwrap().count(), 0);
        }
    }

    #[test]
    fn handoff_receipts_are_per_request_and_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let request = dir.path().to_string_lossy();
        assert!(Receipt::connect(&request, None).is_err());
        let parent = Receipt::connect(&request, Some(dir.path())).unwrap();
        assert!(Receipt::connect(&request, Some(dir.path())).is_err());
        assert!(Receipt::connect(&format!("{request}-other"), None).is_err());
        assert_eq!(parent.poll(), None);
        let child = Receipt::connect(&request, None).unwrap();
        child.signal(true).unwrap();
        assert_eq!(parent.poll(), Some(Ok(())));
        child.signal(false).unwrap();
        assert!(parent.poll().unwrap().is_err());
        drop(child);
        drop(parent);
        assert!(Receipt::connect(&request, None).is_err());
    }

    #[test]
    fn handoff_does_not_accept_a_substituted_profile_or_a_stale_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let request = root.to_string_lossy();
        let mut parent = Receipt::connect(&request, Some(&root)).unwrap();
        // Model a replacement while the original two receipt handles live.
        drop(parent._profile.take());
        let other = profile::publish(&request, &root.join("other")).unwrap();
        assert!(Receipt::connect(&request, None).is_err());
        assert_eq!(parent.poll(), None);
        drop(other);
        assert!(profile::read(&request).is_err());
        assert!(profile::publish(&request, Path::new("relative")).is_err());
        assert!(profile::publish(&request, &root.join("a".repeat(32768))).is_err());
    }

    #[test]
    fn cancelling_before_launch_removes_the_file_and_profile_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let draft = Draft {
            doc: Document {
                path: Some(root.join("cancelled.txt")),
                ..Document::default()
            },
            text: "未提交".into(),
        };
        let pending = prepare(&root, draft).unwrap();
        let args = pending.args.clone();
        assert_eq!(profile::read(&args).unwrap(), root);
        drop(pending);
        assert!(profile::read(&args).is_err());
        assert_eq!(fs::read_dir(root.join("handoff")).unwrap().count(), 0);
        assert!(!root.join("cancelled.txt").exists());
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
        let Prepared { file, args, .. } = prepare(&home, draft).unwrap();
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
    fn expired_handoff_keeps_the_original_and_rejects_invalid_paths() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let path = home.join("untouched.txt");
        fs::write(&path, b"original").unwrap();
        let doc = storage::read(&path).unwrap().0;
        let Prepared { file, args, .. } = prepare(
            &home,
            Draft {
                doc,
                text: String::new(),
            },
        )
        .unwrap();
        let parts: Vec<_> = args.split_ascii_whitespace().collect();
        let (name, digest) = (parts[1], parts[2]);
        let received = read_request(&home, name, digest).unwrap();
        assert!(received.text.is_empty());
        let expired = std::time::SystemTime::now() - LIFETIME - Duration::from_secs(3);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(expired)
            .unwrap();
        assert!(read_request(&home, name, digest).is_err());
        for path in [
            None,
            Some(PathBuf::from("relative.txt")),
            Some(home.join("handoff").join("reserved.txt")),
            Some(home.join("session.previous.json")),
        ] {
            assert!(
                target(
                    &home,
                    &Document {
                        path,
                        ..Default::default()
                    }
                )
                .is_err()
            );
        }
        drop(file);
        assert!(!home.join("handoff").join(name).exists());
        assert_eq!(fs::read(path).unwrap(), b"original");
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
