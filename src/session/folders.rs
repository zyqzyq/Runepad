//! Optional version 1 layout extension. Keep the original first-root fields
//! readable by older clients and never probe the filesystem during decoding.
use super::{Layout, preferences};
use crate::storage::path_key;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderRoot {
    pub path: PathBuf,
    pub expanded: Vec<PathBuf>,
    pub collapsed: bool,
}

impl Layout {
    pub fn root_paths(&self) -> impl Iterator<Item = &Path> {
        self.roots
            .iter()
            .map(|root| root.path.as_path())
            .chain(self.root.as_deref().filter(|_| self.roots.is_empty()))
    }

    pub fn folder_roots(&self) -> Vec<FolderRoot> {
        if !self.roots.is_empty() {
            return self.roots.clone();
        }
        self.root
            .iter()
            .map(|path| FolderRoot {
                path: path.clone(),
                expanded: self.expanded.clone(),
                collapsed: false,
            })
            .collect()
    }

    pub fn set_folder_roots(&mut self, roots: Vec<FolderRoot>) {
        self.roots = roots;
        if let Some(first) = self.roots.first() {
            self.root = Some(first.path.clone());
            self.expanded.clone_from(&first.expanded);
        } else {
            self.root = None;
            self.expanded.clear();
        }
    }

    // Repair each folder independently. A bad entry or collapse flag must
    // not discard the rest of the list, including temporarily offline roots.
    pub(super) fn decode(mut value: Value) -> (Self, bool) {
        let roots = value.as_object_mut().and_then(|obj| obj.remove("roots"));
        let (mut layout, mut damaged) = preferences::<Self>(value);
        if let Some(roots) = roots {
            let Value::Array(items) = roots else {
                return (layout, true);
            };
            for item in items {
                let (root, bad) = preferences::<FolderRoot>(item);
                damaged |= bad;
                layout.roots.push(root);
            }
        }
        (layout, damaged)
    }

    pub(super) fn sanitize_folders(&mut self) -> bool {
        fn valid(path: &Path) -> bool {
            path.is_absolute()
                && !path.to_string_lossy().contains('\0')
                && !path.components().any(|c| c == Component::ParentDir)
        }

        // Descend only through real children in the tree loader. A saved
        // expansion may use a different prefix until the root is resolved.
        let mut roots = std::mem::take(&mut self.roots);
        let mut repaired = false;
        let mut seen = HashSet::new();
        roots.retain_mut(|root| {
            if !valid(&root.path) || !seen.insert(path_key(&root.path)) {
                repaired = true;
                return false;
            }
            let count = root.expanded.len();
            root.expanded.retain(|path| valid(path));
            repaired |= count != root.expanded.len();
            true
        });
        if !roots.is_empty() {
            self.set_folder_roots(roots);
        } else if self.root.as_deref().is_some_and(|path| !valid(path)) {
            self.root = None;
            self.expanded.clear();
            repaired = true;
        } else {
            let count = self.expanded.len();
            self.expanded.retain(|path| valid(path));
            repaired |= count != self.expanded.len();
        }
        repaired
    }
}
