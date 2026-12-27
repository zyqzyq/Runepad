//! Reserve a name immediately, then resolve and inspect the target off the UI thread.
use crate::{
    session::Store,
    storage::{self, Document, SaveDestination, SaveError, Target},
};
use std::path::{Path, PathBuf};

pub(super) enum Reservation {
    Original(PathBuf),
    Selected(Target),
}

#[derive(Debug)]
pub(super) enum Rejection {
    Reserved,
    Open,
    Storage(SaveError),
}

impl From<SaveError> for Rejection {
    fn from(error: SaveError) -> Self {
        Self::Storage(error)
    }
}

impl Reservation {
    // Retries protect the previously resolved name until the picker path
    // has been checked against it again. A first attempt only knows the
    // requested name, so opens must wait until resolution completes.
    pub(super) fn pending(destination: &SaveDestination) -> &Path {
        match destination {
            SaveDestination::SaveAs {
                resolved: Some(path),
                ..
            } => path,
            _ => destination.path(),
        }
    }

    pub(super) fn new(
        destination: &mut SaveDestination,
        doc: &Document,
    ) -> Result<Self, SaveError> {
        match destination {
            // An original already has a fixed path. Validate it on the worker.
            SaveDestination::Original(path) => Ok(Self::Original(path.clone())),
            // Update the original request even when inspection subsequently
            // fails so a retry cannot silently change destinations.
            SaveDestination::SaveAs { .. } => destination.select(doc).map(Self::Selected),
        }
    }

    pub(super) fn path(&self) -> &Path {
        match self {
            Self::Original(path) => path,
            Self::Selected(target) => &target.path,
        }
    }

    pub(super) fn confirm(&self) -> bool {
        matches!(self, Self::Selected(target) if target.confirm)
    }

    // An alias can move while the user considers an overwrite prompt. Use
    // the same comparison as Retry, keeping the already inspected target
    // (and its identity/byte expectations) for the actual atomic write.
    pub(super) fn verify_alias(
        doc: &Document,
        requested: PathBuf,
        target: &Target,
    ) -> Result<(), SaveError> {
        SaveDestination::SaveAs {
            requested,
            resolved: Some(target.path.clone()),
        }
        .select(doc)?;
        Ok(())
    }

    pub(super) fn inspect(
        self,
        doc: &Document,
        store: &Store,
        other_paths: &[PathBuf],
    ) -> Result<Target, Rejection> {
        let target = match self {
            // SaveDestination::select rejects a redirected original, including one
            // pointing to a file whose bytes match the saved fingerprint.
            Self::Original(path) => SaveDestination::Original(path).select(doc)?,
            Self::Selected(target) => target,
        };
        if store.is_internal(&target.path) {
            return Err(Rejection::Reserved);
        }
        let changing_path = doc.path.as_ref() != Some(&target.path);
        if other_paths.iter().any(|path| {
            storage::same_entry(path, &target.path)
                || (changing_path && storage::same_file(path, &target.path))
        }) {
            return Err(Rejection::Open);
        }
        Ok(target.inspect()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn retry_reserves_the_first_resolved_target_even_when_the_requested_name_is_elsewhere() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let selected = dir.join("first.txt");
        let requested = dir.join("other.txt");
        let doc = Document::default();
        let first = storage::select(&doc, &selected).unwrap();
        assert!(Reservation::verify_alias(&doc, requested.clone(), &first).is_err());
        let mut retry = SaveDestination::SaveAs {
            requested,
            resolved: Some(selected.clone()),
        };
        assert_eq!(Reservation::pending(&retry), selected);
        assert!(Reservation::new(&mut retry, &doc).is_err());
        assert_eq!(Reservation::pending(&retry), selected);
    }

    #[test]
    fn original_path_is_reserved_before_checking_an_offline_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("home")).unwrap();
        let folder = tmp.path().join("offline");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("note.txt");
        fs::write(&file, "original").unwrap();
        let doc = storage::read(&file).unwrap().0;
        let path = doc.path.clone().unwrap();
        fs::rename(folder, tmp.path().join("away")).unwrap();
        let mut destination = SaveDestination::Original(path.clone());
        let plan = Reservation::new(&mut destination, &doc).unwrap();
        assert_eq!(plan.path(), path);
        assert!(!plan.confirm());
        assert!(matches!(
            plan.inspect(&doc, &store, &[]),
            Err(Rejection::Storage(_))
        ));
        assert_eq!(
            fs::read(tmp.path().join("away/note.txt")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn original_keeps_hard_links_distinct_but_save_as_checks_other_open_identities() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("home")).unwrap();
        let path = tmp.path().join("note.txt");
        let alias = tmp.path().join("alias.txt");
        fs::write(&path, "original").unwrap();
        fs::hard_link(&path, &alias).unwrap();
        let doc = storage::read(&path).unwrap().0;
        let mut original = SaveDestination::Original(doc.path.clone().unwrap());
        Reservation::new(&mut original, &doc)
            .unwrap()
            .inspect(&doc, &store, std::slice::from_ref(&alias))
            .unwrap();
        let other = Document::default();
        let mut picker = SaveDestination::save_as(alias);
        let plan = Reservation::new(&mut picker, &other).unwrap();
        assert!(plan.confirm());
        assert!(matches!(
            plan.inspect(&other, &store, &[path]),
            Err(Rejection::Open)
        ));
    }
}
