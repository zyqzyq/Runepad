//! Recovery is opt-in. A broken main file must never look like a fresh
//! profile, and the original bytes must survive any attempted repair.
use super::*;

type RawSnapshot = Snapshot<String, serde_json::Value>;

fn damaged(bytes: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Header {
        version: u32,
    }
    match serde_json::from_slice::<Header>(bytes) {
        // Never downgrade an unsupported version or repair a healthy session
        // whose load failed for another reason (e.g. a failed layout backup).
        Ok(h) => h.version == 1 && serde_json::from_slice::<RawSnapshot>(bytes).is_err(),
        Err(e) => e.is_eof() || e.is_syntax(),
    }
}

impl Store {
    pub(crate) fn load_for_launch(
        &self,
        confirm: impl FnOnce(&Path, usize) -> bool,
    ) -> Result<Option<Snapshot<String>>, String> {
        let error = match self.load() {
            Ok(snapshot) => return Ok(Some(snapshot)),
            Err(error) => error,
        };
        let previous = self.home.join(PREVIOUS);
        let Some(good) = read_optional(&previous, MAX_SESSION_BYTES)? else {
            return Err(error);
        };
        let count = match serde_json::from_slice::<RawSnapshot>(&good) {
            Ok(snapshot) if snapshot.version == 1 => snapshot.tabs.len(),
            _ => {
                return Err(format!(
                    "{error}\nInvalid previous checkpoint. Both files kept."
                ));
            }
        };
        let original = read_optional(&self.file, MAX_SESSION_BYTES)?;
        if original.as_deref().is_some_and(|bytes| !damaged(bytes)) {
            return Err(error);
        }
        if !confirm(&previous, count) {
            return Ok(None);
        }

        let main_hash = original.as_deref().map(blake3::hash);
        let good_hash = blake3::hash(&good);
        let verify = || {
            if checkpoint_digest(&previous)? != Some(good_hash)
                || checkpoint_digest(&self.file)? != main_hash
            {
                return Err("Recovery files changed during confirmation. Try again.".into());
            }
            Ok(())
        };
        verify()?;
        let backup = new_backup(&self.home, "recovery-")?;
        if let Some(data) = original {
            storage::atomic_write(&backup.join(CURRENT), &data)?;
        }
        storage::atomic_write(&backup.join(PREVIOUS), &good)?;
        storage::atomic_write_checked(&self.file, &good, verify)?;
        drop(good);
        let restored = self.load()?;
        let mut state = self.committed.lock().map_err(|_| "Session lock failed")?;
        let mut notice = format!(
            "已恢复上一份检查点，请核对草稿。原始文件备份位置\nPrevious checkpoint restored. Check your drafts. Original files backed up in\n{}",
            backup.display()
        );
        if let Some(extra) = state.notice.take() {
            notice.push('\n');
            notice.push_str(&extra);
        }
        state.notice = Some(notice);
        Ok(Some(restored))
    }
}
