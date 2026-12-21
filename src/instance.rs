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
                loop {
                    match weak.update_in(cx, |this, w, cx| {
                        if this.loading || this.composing(cx) {
                            return true;
                        }
                        match self.take() {
                            Ok(Some(paths)) => {
                                w.activate_window();
                                this.open(paths, w, cx);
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
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file()
                || !entry.file_name().to_string_lossy().starts_with("open-")
                || path.extension().is_none_or(|s| s != "request")
            {
                continue;
            }
            let mut bytes = Vec::new();
            File::open(&path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 <= LIMIT
                && let Ok(paths) = serde_json::from_slice::<Vec<PathBuf>>(&bytes)
                && paths.iter().all(|p| p.is_absolute())
            {
                fs::remove_file(path)?;
                return Ok(Some(paths));
            }
            invalid = Some(io::Error::other(format!(
                "Invalid open request · {}",
                path.display()
            )));
        }
        invalid.map_or(Ok(None), Err)
    }
}

// A Windows lookup can briefly fail with ACCESS_DENIED while the other
// process is deleting the request to acknowledge it. Recheck only the
// existing request. Never repost it or count an error as a receipt.
fn request_pending(check: impl Fn() -> io::Result<bool>) -> io::Result<bool> {
    #[cfg(windows)]
    for _ in 0..4 {
        match check() {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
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
    let start = Instant::now();
    while request_pending(|| request.try_exists())? {
        if start.elapsed() >= Duration::from_secs(15) {
            match fs::remove_file(request) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                result => result?,
            }
            return Err(io::Error::other(
                "The running editor did not accept the open request",
            ));
        }
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn transient_denial_while_acknowledging_does_not_repost_or_hide_failure() {
        let attempts = std::cell::Cell::new(0);
        let pending = request_pending(|| {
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
            request_pending(|| Err(io::ErrorKind::PermissionDenied.into()))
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
