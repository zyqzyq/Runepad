//! Single writer per profile. A second process atomically posts a path list
//! to a private inbox and waits for receipt. No socket or shell invocation.
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    fs::{self, File, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const LIMIT: u64 = 1024 * 1024;

pub struct Instance {
    owner: File,
    watcher: Option<RecommendedWatcher>,
    inbox: PathBuf,
    wake: async_channel::Receiver<()>,
}

impl Drop for Instance {
    fn drop(&mut self) {
        // As for session.lock, do not wait for inherited descriptors to close.
        let _ = self.owner.unlock();
    }
}

impl Instance {
    pub fn acquire(home: &Path, paths: &[PathBuf]) -> Result<Option<Self>, String> {
        Self::start(home, paths).map_err(|e| format!("Runepad · {e}"))
    }

    fn start(home: &Path, paths: &[PathBuf]) -> io::Result<Option<Self>> {
        let inbox = home.join("forward");
        let mut dir = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        dir.recursive(true).create(&inbox)?;
        if !inbox.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("Invalid forwarding directory"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if inbox.metadata()?.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::other("Forwarding directory must be private"));
            }
        }
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(home.join("instance.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                forward(&inbox, paths)?;
                return Ok(None);
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }

        // Coalesce bursts, including atomic renames. Ignore read events so
        // that enumerating the inbox cannot schedule a new enumeration.
        let (tx, wake) = async_channel::bounded(1);
        let _ = tx.try_send(());
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if !matches!(event, Ok(e) if e.kind.is_access()) {
                let _ = tx.try_send(());
            }
        })
        .and_then(|mut watcher| {
            watcher.watch(&inbox, RecursiveMode::NonRecursive)?;
            Ok(watcher)
        })
        .ok();
        Ok(Some(Self {
            owner: lock,
            watcher,
            inbox,
            wake,
        }))
    }

    pub fn listen(self, w: &mut gpui_kit::Window, cx: &mut super::Cx) {
        cx.spawn_in(w, async move |weak, cx| {
            loop {
                if self.watcher.is_some() {
                    if self.wake.recv().await.is_err() {
                        break;
                    }
                } else {
                    // A depleted filesystem watch quota must not prevent startup.
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                }
                let mut attempts = 0;
                loop {
                    match weak.update_in(cx, |this, w, cx| {
                        if this.loading || this.native_dialog || this.composing(cx) {
                            return true;
                        }
                        match self.take() {
                            Ok(Some(paths)) => {
                                attempts = 0;
                                w.activate_window();
                                this.open(paths, w, cx);
                                return true;
                            }
                            // Releasing a Windows sharing lock does not have
                            // to generate a second filesystem notification.
                            Err(e) if attempts < 4 && transient(&e) => {
                                attempts += 1;
                                return true;
                            }
                            Err(e) => this.warn(e.to_string(), cx),
                            Ok(None) => {}
                        }
                        false
                    }) {
                        Ok(true) => {
                            cx.background_executor()
                                .timer(Duration::from_millis(50))
                                .await
                        }
                        Ok(false) => break,
                        Err(_) => return,
                    }
                }
            }
        })
        .detach();
    }

    fn take(&self) -> io::Result<Option<Vec<PathBuf>>> {
        let mut invalid = None;
        for entry in fs::read_dir(&self.inbox)? {
            // Each sender owns one request. A locked or withdrawn request
            // must not prevent a later sender from receiving its receipt.
            match entry.and_then(take_request) {
                Ok(Some(paths)) => return Ok(Some(paths)),
                Ok(None) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => invalid = Some(e),
            }
        }
        invalid.map_or(Ok(None), Err)
    }
}

fn take_request(entry: fs::DirEntry) -> io::Result<Option<Vec<PathBuf>>> {
    let path = entry.path();
    if !entry.file_type()?.is_file()
        || !entry.file_name().to_string_lossy().starts_with("open-")
        || path.extension().is_none_or(|s| s != "request")
    {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    File::open(&path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 <= LIMIT
        && let Ok(paths) = serde_json::from_slice::<Vec<PathBuf>>(&bytes)
        && paths.iter().all(|p| p.is_absolute())
    {
        // Removing the request claims it. If the sender withdrew first,
        // the failed removal prevents a late open.
        fs::remove_file(path)?;
        return Ok(Some(paths));
    }
    Err(io::Error::other(format!(
        "Invalid open request · {}",
        path.display()
    )))
}

fn transient(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
        || (cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)))
}

// A Windows lookup or withdrawal can briefly fail while the other process
// is acknowledging the request. Only retry operations on the same request.
fn retry_transient<T>(check: impl Fn() -> io::Result<T>) -> io::Result<T> {
    #[cfg(windows)]
    for _ in 0..4 {
        match check() {
            Err(e) if transient(&e) => {
                thread::sleep(Duration::from_millis(25));
            }
            result => return result,
        }
    }
    check()
}

fn forward(inbox: &Path, paths: &[PathBuf]) -> io::Result<()> {
    let paths = paths
        .iter()
        .map(std::path::absolute)
        .collect::<io::Result<Vec<_>>>()?;
    let bytes = serde_json::to_vec(&paths)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::Error::other("Too many paths"));
    }
    let mut temp = tempfile::Builder::new()
        .prefix("open-")
        .tempfile_in(inbox)?;
    temp.write_all(&bytes)?;
    let request = temp.path().with_extension("request");
    drop(temp.persist_noclobber(&request)?);
    wait_for_receipt(&request, Duration::from_secs(15), || request.try_exists())
}

fn wait_for_receipt(
    request: &Path,
    timeout: Duration,
    pending: impl Fn() -> io::Result<bool>,
) -> io::Result<()> {
    let start = Instant::now();
    loop {
        match retry_transient(&pending) {
            Ok(false) => return Ok(()),
            Ok(true) if start.elapsed() < timeout => thread::sleep(Duration::from_millis(25)),
            result => {
                // A simultaneous receipt can beat a timeout. Never convert
                // a failed lookup into a positive acknowledgement.
                match retry_transient(|| fs::remove_file(request)) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => return result.map(|_| ()),
                    Err(e) => {
                        return Err(io::Error::new(
                            e.kind(),
                            format!(
                                "无法撤回打开请求，窗口仍可能处理它。\nCould not withdraw the open request. It may still be handled.\n{e}"
                            ),
                        ));
                    }
                    Ok(()) => {}
                }
                result?;
                return Err(io::Error::other(
                    "运行中的编辑器未接收打开请求。\nThe running editor did not accept the open request.",
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_receipt_withdraws_only_this_request() {
        let dir = tempfile::tempdir().unwrap();
        let request = dir.path().join("open-synthetic.request");
        let other = dir.path().join("open-other.request");
        fs::write(&other, b"[]").unwrap();
        for probe_error in [false, true] {
            fs::write(&request, b"[]").unwrap();
            let result = wait_for_receipt(&request, Duration::ZERO, || {
                if probe_error {
                    Err(io::ErrorKind::PermissionDenied.into())
                } else {
                    request.try_exists()
                }
            });
            assert!(result.is_err());
            assert!(!request.exists());
            assert_eq!(fs::read(&other).unwrap(), b"[]");
        }
        // A simultaneous receipt at the timeout boundary wins.
        assert!(wait_for_receipt(&request, Duration::ZERO, || Ok(true)).is_ok());
        assert!(
            wait_for_receipt(&request, Duration::ZERO, || Err(io::Error::other(
                "lookup failed"
            )))
            .is_err()
        );
    }

    #[cfg(windows)]
    #[test]
    fn locked_request_does_not_block_another_sender() {
        use std::os::windows::fs::OpenOptionsExt;
        let home = tempfile::tempdir().unwrap();
        let leader = Instance::acquire(home.path(), &[]).unwrap().unwrap();
        for name in ["open-first.request", "open-second.request"] {
            fs::write(leader.inbox.join(name), b"[]").unwrap();
        }
        let first = fs::read_dir(&leader.inbox)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let held = File::options()
            .read(true)
            .share_mode(0)
            .open(&first)
            .unwrap();
        assert_eq!(leader.take().unwrap(), Some(vec![]));
        assert!(first.exists());
        let failure = wait_for_receipt(&first, Duration::ZERO, || Ok(true)).unwrap_err();
        assert!(failure.to_string().contains("Could not withdraw"));
        drop(held);
        assert_eq!(leader.take().unwrap(), Some(vec![]));
        assert!(leader.take().unwrap().is_none());
    }

    #[cfg(feature = "ui-tests")]
    #[gpui_kit::test]
    fn forwarding_waits_for_a_native_dialog_and_ime(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext, EntityInputHandler};
        let app = crate::ui_tests::Fixture::new(cx, "draft");
        let home = tempfile::tempdir().unwrap();
        let mut leader = Instance::acquire(home.path(), &[]).unwrap().unwrap();
        // Use the polling path, so the test only advances GPUI's virtual clock.
        leader.watcher = None;
        let request = leader.inbox.join("open-synthetic.request");
        fs::write(&request, b"[]").unwrap();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |view, cx| {
                view.native_dialog = true;
                leader.listen(w, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert!(request.exists());
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |view, cx| {
                view.native_dialog = false;
                view.tabs[0].editor.update(cx, |editor, cx| {
                    editor.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
                });
            });
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        assert!(request.exists());
        cx.update_window(app.window.into(), |_, w, cx| {
            let editor = app.view.read(cx).tabs[0].editor.clone();
            editor.update(cx, |editor, cx| {
                editor.replace_text_in_range(None, "中", w, cx)
            });
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        assert!(!request.exists());
        assert_eq!(app.text(cx), "中draft");
    }

    #[cfg(windows)]
    #[test]
    fn transient_denial_while_acknowledging_does_not_repost_or_hide_failure() {
        let attempts = std::cell::Cell::new(0);
        let pending = retry_transient(|| {
            let n = attempts.get();
            attempts.set(n + 1);
            match n {
                0 => Err(io::ErrorKind::PermissionDenied.into()),
                _ => Ok(false),
            }
        })
        .unwrap();
        assert!(!pending);
        assert_eq!(attempts.get(), 2);
        assert_eq!(
            retry_transient::<bool>(|| Err(io::ErrorKind::PermissionDenied.into()))
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied,
        );
    }

    #[test]
    fn transfers_unicode_paths_and_activation_then_releases_lock() {
        let home = tempfile::tempdir().unwrap();
        let leader = Instance::acquire(home.path(), &[]).unwrap().unwrap();
        for paths in [
            vec![PathBuf::from("你好 one.txt"), PathBuf::from("two.txt")],
            vec![],
        ] {
            let sent = paths.clone();
            let profile = home.path().to_owned();
            let sender =
                thread::spawn(move || Instance::acquire(&profile, &sent).unwrap().is_none());
            let start = Instant::now();
            let received = loop {
                if (leader.watcher.is_none() || leader.wake.try_recv().is_ok())
                    && let Some(paths) = leader.take().unwrap()
                {
                    break paths;
                }
                assert!(start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(10));
            };
            assert!(sender.join().unwrap());
            assert_eq!(
                received,
                paths
                    .iter()
                    .map(|p| std::path::absolute(p).unwrap())
                    .collect::<Vec<_>>()
            );
        }
        drop(leader);
        assert!(Instance::acquire(home.path(), &[]).unwrap().is_some());
    }
}
