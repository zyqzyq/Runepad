use super::*;
use core::prelude::v1::test;

#[test]
#[cfg(unix)]
fn links_are_listed_without_descending_through_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::os::unix::fs::symlink(root, root.join("back")).unwrap();
    let entries = read(root).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].dir);
}

#[test]
fn only_open_visible_folders_are_watched() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let child = root.join("nested");
    let leaf = child.join("empty");
    fs::create_dir_all(&leaf).unwrap();
    fs::write(root.join("a.txt"), b"abc").unwrap();
    let mut tree = Root::new(
        1,
        FolderRoot {
            path: root.clone(),
            ..Default::default()
        },
    );
    tree.entries.insert(leaf.clone(), vec![]);
    tree.entries.insert(root.clone(), read(&root).unwrap());
    tree.entries.insert(child.clone(), read(&child).unwrap());
    tree.open.insert(child.clone());
    tree.open.insert(leaf.clone());
    tree.rebuild();
    assert_eq!(tree.visible, [root.clone(), child.clone(), leaf]);
    assert!(matches!(tree.rows.last(), Some(Row::Item(e, _)) if e.name == "a.txt"));
    tree.open.remove(&child);
    tree.rebuild();
    assert_eq!(tree.visible, [root]);
}
