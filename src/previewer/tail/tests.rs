use super::{Index, Page, Rule, Selection, pages, valid};
use std::{fs, io::Write, path::Path, sync::Arc};

fn tail(path: &Path) -> Arc<Page> {
    Arc::new(
        pages::read(path, pages::Location::End, None)
            .unwrap()
            .unwrap(),
    )
}

fn sample() -> Rule {
    Rule {
        include: "ERROR | 超时 | warn[0]".into(),
        exclude: "keepalive | 心跳".into(),
        ..Default::default()
    }
}

#[test]
fn filter_matches_literal_terms_across_display_chunks_and_never_exports_excluded_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("服务.log");
    let long = format!("{}eRRoR 超时", "a".repeat(2046));
    fs::write(
        &path,
        format!("\u{feff}ERROR 心跳\r\n{long}\ninfo\nWarn[0]\r\nwarn0\nERROR keepalive"),
    )
    .unwrap();
    let page = tail(&path);
    let rule = sample();
    let hits = Index::build(page.clone(), &rule, None).unwrap();
    assert_eq!(hits.hits.len(), 2);
    assert_eq!(hits.visible, [1, 2, 4]);
    assert_eq!(
        hits.marks.iter().map(|m| m.color).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    let mut selected = Selection::default();
    selected.toggle(&page, Some(&hits), 1, false);
    assert_eq!(selected.extract(&page), long);
    selected.toggle(&page, Some(&hits), 2, true);
    assert_eq!(selected.extract(&page), format!("{long}\nWarn[0]"));
    assert_eq!(selected.extract(&page), hits.visible_text());
    selected.toggle(&page, Some(&hits), 0, false);
    assert_eq!(selected.extract(&page), "Warn[0]");
    let ctx = Index::build(
        page.clone(),
        &Rule {
            context: true,
            ..rule.clone()
        },
        Some(&hits),
    )
    .unwrap();
    assert_eq!(ctx.visible_text(), format!("{long}\ninfo\nWarn[0]\nwarn0"));
    let sensitive = Index::build(
        page,
        &Rule {
            sensitive: true,
            ..rule
        },
        Some(&ctx),
    )
    .unwrap();
    assert_eq!(sensitive.visible_text(), long);
    assert_eq!(sensitive.marks.len(), 1);
}

#[test]
fn incremental_tail_has_the_same_rows_and_highlights_as_a_fresh_filter() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rolling.log");
    let chunk = "ERROR 超时\r\n\nheart\nwarn[0]\nERROR 心跳\n";
    fs::write(
        &path,
        chunk.repeat(pages::BLOCK as usize / chunk.len() + 1) + "ER",
    )
    .unwrap();
    let rule = sample();
    let mut view = Index::build(tail(&path), &rule, None).unwrap();
    for (append, expected) in [
        ("ROR", 1),
        (" ok\n", 0),
        ("info\n超时\nERROR keepalive\nWARN[0]", 2),
    ] {
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(append.as_bytes())
            .unwrap();
        let page = tail(&path);
        let next = Index::build(page.clone(), &rule, Some(&view)).unwrap();
        assert!(next.overlap(&view).is_some());
        let all = Index::build(page, &rule, None).unwrap();
        assert_eq!(next.added_since(&view), expected);
        assert_eq!(next.hits, all.hits);
        assert_eq!(next.visible, all.visible);
        assert_eq!(next.marks, all.marks);
        view = next;
    }
    fs::write(&path, "info\n").unwrap();
    let short = Index::build(tail(&path), &rule, Some(&view)).unwrap();
    assert!(short.visible.is_empty() && short.marks.is_empty() && short.hits.is_empty());
    fs::rename(&path, dir.path().join("archive.log")).unwrap();
    fs::write(&path, "info\nERROR new").unwrap();
    let rotated = Index::build(tail(&path), &rule, Some(&short)).unwrap();
    assert!(rotated.overlap(&short).is_none());
    assert_eq!(rotated.visible_text(), "ERROR new");
    // A single unmatched gap can be larger than a poll. Do not count the
    // clipped continuation of an existing long match as a newly added line.
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(("ERROR".repeat(pages::BLOCK as usize / 5 + 5) + "\nERROR next").as_bytes())
        .unwrap();
    let long = Index::build(tail(&path), &rule, Some(&rotated)).unwrap();
    assert_eq!(long.added_since(&rotated), 1);
    assert!(long.overlap(&rotated).is_none());
}

#[test]
fn clipped_unfinished_line_uses_both_snapshots_to_count_new_matches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("long-line.log");
    let rule = sample();
    for (prefix, end, append, expected) in [
        ("", "", "ERROR\n", 1),
        ("", "ER", "ROR\r\n超时\n", 2),
        ("ERROR", "", "ERROR again\n", 0),
        ("keepalive", "", "ERROR hidden\n", 0),
        ("", "ERROR", " keepalive\n", 0),
    ] {
        let fill = "a".repeat(pages::BLOCK as usize - prefix.len() - end.len());
        fs::write(&path, format!("{prefix}{fill}{end}")).unwrap();
        let old = Index::build(tail(&path), &rule, None).unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(append.as_bytes())
            .unwrap();
        let next = Index::build(tail(&path), &rule, Some(&old)).unwrap();
        assert!(next.page.start > old.page.start && next.page.start < old.page.end);
        assert!(next.page.additions(&old.page).is_some());
        assert_eq!(next.added_since(&old), expected, "{prefix} {end} {append}");
    }
}

#[test]
fn filters_limit_term_count_skip_empty_terms_and_preserve_blank_lines() {
    assert!(valid("one|two|three|four|five|six"));
    assert!(!valid("one|two|three|four|five|six|seven"));
    assert!(!valid("x\ny") && !valid(&"x".repeat(513)));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("blank.log");
    fs::write(&path, "\n\r\n中\n").unwrap();
    let page = tail(&path);
    let all = Index::build(
        page.clone(),
        &Rule {
            include: " |  || ".into(),
            ..Rule::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(all.visible, [0, 1, 2]);
    assert_eq!(all.visible_text(), "\n\n中");
    assert!(all.marks.is_empty());
    let mut selection = Selection::default();
    selection.toggle(&page, None, 2, false);
    selection.toggle(&page, None, 0, true);
    assert_eq!(selection.extract(&page), all.visible_text());
}

#[test]
fn include_and_exclude_preserve_literal_tabs_at_both_edges() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fields.log");
    fs::write(&path, "AB\nA\tB\n").unwrap();
    for term in ["\tB", "absent | A\t ", " \t ", " A\tB "] {
        let rule = Rule {
            include: term.to_owned(),
            ..Default::default()
        };
        let matches = Index::build(tail(&path), &rule, None).unwrap();
        assert_eq!(matches.visible_text(), "A\tB", "{term:?}");
        let exclude = Rule {
            exclude: term.to_owned(),
            ..Default::default()
        };
        let matches = Index::build(tail(&path), &exclude, None).unwrap();
        assert_eq!(matches.visible_text(), "AB", "{term:?}");
    }
}
