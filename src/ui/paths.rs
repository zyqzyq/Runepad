use crate::menus::display_path;
use std::{
    collections::{HashMap, hash_map::Entry},
    path::{Component, Path},
};

/// Shortest distinguishing parent suffix, only for repeated basenames.
/// Compare path components in memory, including for offline roots and tabs.
pub(crate) fn path_hints<'a>(
    paths: impl IntoIterator<Item = &'a Path>,
) -> HashMap<&'a Path, String> {
    let mut first = HashMap::new();
    let mut duplicates = Vec::new();
    for path in paths {
        let Some(name) = path.file_name() else {
            continue;
        };
        match first.entry(name) {
            Entry::Vacant(entry) => {
                entry.insert(Some(path));
            }
            Entry::Occupied(mut entry) => {
                duplicates.extend(entry.get_mut().take());
                duplicates.push(path);
            }
        }
    }

    // After sorting by suffix, the longest match for each path is one of
    // its two neighbours. Only duplicates pay for component comparisons.
    duplicates.sort_unstable_by(|a, b| a.components().rev().cmp(b.components().rev()));
    let mut depths = vec![0; duplicates.len()];
    for (i, pair) in duplicates.windows(2).enumerate() {
        // The common suffix includes the basename. This gives exactly
        // one more directory than the number of shared parent components.
        let shared = pair[0]
            .components()
            .rev()
            .zip(pair[1].components().rev())
            .take_while(|(a, b)| a == b)
            .count();
        depths[i] = depths[i].max(shared);
        depths[i + 1] = shared;
    }
    duplicates
        .into_iter()
        .zip(depths)
        .filter_map(|(path, depth)| Some((path, suffix(path.parent()?, depth))))
        .collect()
}

fn suffix(parent: &Path, depth: usize) -> String {
    if parent.as_os_str().is_empty() {
        return ".".to_owned();
    }
    let mut parts = parent.components();
    for _ in 0..depth {
        if !matches!(parts.next_back(), Some(Component::Normal(_))) {
            // Include the volume when only the drive or share differs.
            return display_path(parent);
        }
    }
    display_path(parent.strip_prefix(parts.as_path()).unwrap_or(parent))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_are_minimal_per_file_and_independent_of_order() {
        let paths = [
            "notes/daily/Readme.md",
            "archive/北/src/Readme.md",
            "archive/南/src/Readme.md",
            "archive/draft.txt",
            "notes/北/src/Readme.md",
            "archive/北/src/other.md",
            "notes/draft.txt",
        ]
        .map(Path::new);
        let hints = path_hints(paths);
        assert_eq!(hints, path_hints(paths.into_iter().rev()));
        assert_eq!(hints.len(), 6);
        assert_eq!(hints[paths[0]], "daily");
        assert_eq!(hints[paths[1]], "archive/北/src");
        assert_eq!(hints[paths[2]], "南/src");
        assert_eq!(hints[paths[3]], "archive");
        assert_eq!(hints[paths[4]], "notes/北/src");
        assert_eq!(hints[paths[6]], "notes");
        assert!(path_hints([paths[0], paths[3]]).is_empty());
    }

    #[test]
    fn roots_and_paths_at_volume_boundaries_remain_distinct() {
        let paths = ["a/src", "b/src", "src"].map(Path::new);
        let hints = path_hints(paths);
        assert_eq!(hints[paths[0]], "a");
        assert_eq!(hints[paths[1]], "b");
        assert_eq!(hints[paths[2]], ".");

        #[cfg(windows)]
        {
            let paths = [r"\\?\C:\src\a.txt", r"D:\src\a.txt"].map(Path::new);
            let hints = path_hints(paths);
            assert_eq!(hints[paths[0]], r"C:\src");
            assert_eq!(hints[paths[1]], r"D:\src");

            let paths = [
                r"\\?\C:\north\src\a.txt",
                r"\\?\UNC\files\share\south\src\a.txt",
            ]
            .map(Path::new);
            let hints = path_hints(paths);
            assert_eq!(hints[paths[0]], r"north\src");
            assert_eq!(hints[paths[1]], r"south\src");
        }
        #[cfg(unix)]
        {
            let paths = ["/a.txt", "/src/a.txt"].map(Path::new);
            let hints = path_hints(paths);
            assert_eq!(hints[paths[0]], "/");
            assert_eq!(hints[paths[1]], "src");
        }
    }
}
