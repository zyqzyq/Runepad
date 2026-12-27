//! Reserve exactly one path before yielding to another workspace action.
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
    pub(super) fn new(
        destination: &mut SaveDestination,
        doc: &Document,
    ) -> Result<Self, SaveError> {
        match destination {
            // An original already has a fixed path. Validate it on the worker.
            SaveDestination::Original(path) => Ok(Self::Original(path.clone())),
            // Pin the resolved picker path now. Opens during preflight must
            // see the same reservation, even if the picker alias moves later.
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
