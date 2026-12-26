//! Keep Kit's component icons and embed only the extra glyphs Runepad draws.
use gpui_kit::{
    AssetSource, Result, SharedString,
    assets::{Assets, icon_assets},
};
use std::borrow::Cow;

icon_assets!(
    ExtraIcons,
    [
        ArrowDownToLine,
        Bookmark,
        Braces,
        ChevronsDownUp,
        ChevronsLeft,
        ChevronsRight,
        CodeXml,
        Contrast,
        CornerDownLeft,
        FileCode,
        FileCodeCorner,
        FileDiff,
        FolderPlus,
        Hash,
        Image,
        ListChecks,
        Locate,
        Monitor,
        NotebookText,
        PanelsTopLeft,
        PenLine,
        Pin,
        ReplaceAll,
        RotateCcw,
        Save,
        Scan,
        TextWrap,
        Trash,
        X,
    ]
);

pub(super) struct RunepadAssets;

impl AssetSource for RunepadAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        // The selected source returns None for a miss. Kit's default source
        // reports missing nonempty paths as errors, so consult it last.
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort_unstable();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::file_icon;
    use std::path::Path;

    #[test]
    fn kit_icons_and_application_icons_share_one_filtered_list() -> Result<()> {
        let paths = RunepadAssets.list("icons/")?;
        assert!(paths.windows(2).all(|pair| pair[0] < pair[1]));
        for path in Assets.list("icons/")? {
            assert!(paths.contains(&path), "missing Kit icon {path}");
        }
        for path in &paths {
            assert!(
                RunepadAssets.load(path)?.is_some_and(|svg| !svg.is_empty()),
                "{path}"
            );
        }
        let files = RunepadAssets.list("icons/file")?;
        assert_eq!(
            files,
            paths
                .into_iter()
                .filter(|p| p.starts_with("icons/file"))
                .collect::<Vec<_>>()
        );
        assert!(RunepadAssets.list("icons/alarm-clock.svg")?.is_empty());
        Ok(())
    }

    #[test]
    fn dynamic_file_icons_and_extra_ui_paths_are_bundled() -> Result<()> {
        let documents = ["a.txt", "a.md", "a.css", "a.html", "a.py", "a.json", "a.rs"];
        let glyphs = [
            // Tabs, status, settings and toolbar
            "contrast",
            "monitor",
            "panels-top-left",
            "pen-line",
            "pin",
            "rotate-ccw",
            "save",
            "scan",
            "text-wrap",
            "x",
            // File tree, switcher, bookmarks and search
            "chevrons-down-up",
            "folder-plus",
            "locate",
            "corner-down-left",
            "bookmark",
            "hash",
            "list-checks",
            "replace-all",
            "trash",
            "chevron-up",
            "chevron-down",
            "chevron-right",
            "copy",
            "plus",
            // Comparison, log tail, pagination and Markdown image placeholder
            "file-diff",
            "arrow-down-to-line",
            "chevrons-left",
            "chevrons-right",
            "image",
        ];
        let paths = RunepadAssets.list("icons/")?;
        for glyph in glyphs
            .into_iter()
            .chain(documents.map(|doc| file_icon(Path::new(doc))))
        {
            let path = format!("icons/{glyph}.svg");
            assert!(paths.iter().any(|p| p.as_ref() == path), "missing {path}");
        }
        Ok(())
    }
}
