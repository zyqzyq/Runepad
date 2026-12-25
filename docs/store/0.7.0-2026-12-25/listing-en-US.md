# Runepad v0.7.0 · Microsoft Store English listing

Language: en-US | Prepared: 2026-12-25 | Purpose: manual copy and paste after review. Not submitted or published.

**Preparation notes — do not paste:** Copy only the contents of each `text` block, not its heading, code fences, count table or review notes. Enter features and keywords one line at a time. The description already includes the open-source and paid Store explanation; do not append it again. This document does not set a price, trial or purchase term.

## 1. Product name

Select the existing name. Do not reserve a new name or add a Pro suffix.

```text
Runepad
```

## 2. Short description

```text
A lightweight native text editor for everyday writing, config files and code snippets. Work locally with tabs, focus mode, find and replace, and encoding tools.
```

## 3. Description

Paste the whole block into one field, including the open-source and Store explanation at the end.

```text
Write a quick note, update a config file, or tidy up Markdown source and code snippets. Runepad puts everyday text tools in a lightweight native desktop window. Open a file or folder, then edit and save locally.

Keep documents organized with tabs and a file tree. Drag tabs to reorder them, or press Ctrl+P to filter open tabs by name or path. Each tab keeps its own undo history during the current editing session. Press F11 to hide tools and navigation when you want more room to write.

Find and replace supports case-sensitive, whole-word and regular-expression matching. Syntax highlighting, folding and indentation tools help with supported code languages, alongside multi-cursor editing. Markdown is edited as source text, without a rendered preview. Choose a light, dark or system theme, then adjust the font, text size and word wrap to suit your workspace.

Reopen text with a chosen encoding, or select the encoding and line endings for the next save. Supported encodings include UTF-8, UTF-16, GBK, GB18030, Big5, Shift_JIS, EUC-KR and Windows-1252. When external changes conflict with your edits, you can keep the local draft and save it elsewhere.

Scope and recovery
- Open or reload files up to 10 MiB on disk. When the file on disk or its UTF-8 text reaches 1 MiB, plain-text mode disables syntax highlighting, folding and indentation guides. Files that grow beyond the limit can still be saved, but may not reopen after closing; save a copy within the limit if needed.
- Restore tabs and unsaved drafts from locally written checkpoints, subject to separate session recovery limits. Input since the latest checkpoint may be lost after an unexpected exit, and undo history does not survive a restart. Save important work manually and keep separate backups. Drafts and backups are stored as plain text.

Open source and the Store version
Runepad is open source under the MIT license, with installers on GitHub. Core editing features are also available in the open-source release. Buying through Microsoft Store provides convenient installation and updates while supporting ongoing maintenance.
```

## 4. Product features

Eight entries. Enter each line separately; the Store adds its own bullet points.

```text
Tabs and a file tree: open a folder, reorder tabs and organize the documents at hand.
Ctrl+P tab switcher: filter tabs that are already open by file name or path.
F11 focus mode: hide tools and navigation while keeping find, tab-switching and save shortcuts.
Find and replace: case-sensitive, whole-word and regex matching, plus replace all with undo.
Code snippet editing: syntax highlighting and folding for small files in supported languages, plus multi-cursor editing.
Encodings and line endings: reopen or convert text encodings and choose LF, CRLF or CR.
Local session recovery: restore tabs and drafts from written checkpoints; save and back up important work.
Make it yours: light, dark or system theme, with adjustable font, text size and word wrap.
```

## 5. What's new in this version

Paste all six changes and the upgrade reminder together.

```text
v0.7.0
• A new Rust-based native desktop interface, with refreshed light and dark themes, tabs, file tree and status bar.
• Ctrl+P now switches between open tabs by name or path; F11 hides tools and navigation for focused writing.
• A unified find-and-replace panel with whole-word matching, regex capture groups, replace all and undo.
• More encoding choices for reopening and converting files: Big5, Shift_JIS, EUC-KR and Windows-1252.
• Updated local draft checkpoints and migration from the previous version. If the main session is missing or damaged, you can try restoring the previous valid checkpoint.
• Improvements to Chinese text input, external-change handling and save-error prompts. If a file is read-only or not writable, choose Save As, retry or keep editing.

Before upgrading, close the old version, save important drafts to files and back them up. On first launch, Runepad backs up and imports recognizable older sessions, drafts and settings. Check the recovered content; local checkpoints are not a substitute for backups.
```

## 6. Suggested search keywords

Seven entries, one per line. Use the keyword fields available in Partner Center; do not add these to the product name.

```text
text editor
notepad
Markdown
config files
code snippets
find and replace
text encoding
```

## 7. Titles and short descriptions for five screenshots

Five English screenshots from the actual v0.7.0 application are included, in this order: workspace, focus mode, find and replace, encoding, and tab switcher. Each line combines a title before the colon with a short description after it. Paste the full line into the corresponding screenshot caption; every line is under 200 characters. The title is not an extra required Store field. Do not overlay this copy on the app screenshots. Upload images and captions separately for each listing language.

### 1 / Main workspace

```text
Your everyday editing workspace: Organize drafts, config files and code snippets in tabs and a file tree. Check line, word-count and encoding information in the status bar.
```

### 2 / Focus mode

```text
Make room for your writing: Press F11 to hide tools and navigation. Shortcuts for finding text, switching tabs and saving remain available.
```

### 3 / Find and replace

```text
Find and replace in one place: Locate and replace text from one panel, with case-sensitive, whole-word and regular-expression options.
```

### 4 / Encoding menu

```text
Choose the right text encoding: Reopen with a chosen encoding or set the encoding for the next save. Save edits to a separate file before reopening.
```

### 5 / Ctrl+P open-tab switcher

```text
Switch open tabs with Ctrl+P: Filter your open tabs by file name or path. This switcher does not search unopened files.
```

## 8. Character counts and sources — do not paste

Counts use Unicode characters, including spaces, punctuation and internal line breaks (one character per LF). They exclude field headings, code fences and a trailing field newline. Lists of counts follow the order above.

| Field | Characters | Check applied |
|---|---:|---|
| Product name | 7 | Keep the existing name Runepad |
| Short description | 160 | ≤200; stricter than the official maximum |
| Description | 2,108 | ≤10,000 |
| Eight product features | 85 / 76 / 95 / 92 / 120 / 87 / 106 / 90 | ≤200 each |
| What's new, including the upgrade reminder | 1,042 | ≤1,500; six changes |
| Seven keywords | 11 / 7 / 8 / 12 / 13 / 16 / 13 | ≤30 each; no more than seven; conservative task budget |
| Five screenshot captions, including titles | 172 / 139 / 134 / 148 / 119 | ≤200 each |

Official documentation checked on 2026-12-25:

- [Microsoft: MSIX Store listing fields](<https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/add-and-edit-store-listing-info>): Description accepts plain text up to 10,000 characters; What's new allows 1,500; each feature allows 200. Short description has an official maximum of 1,000 with a recommendation to stay below 270; this copy uses a stricter 200-character budget. Microsoft recommends placing URLs in their designated fields, so the paste-ready description contains none.
- [Microsoft: screenshots, images and captions](<https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/screenshots-and-images>): screenshot captions allow up to 200 characters; upload images and captions separately for each listing language.

Sources include the [README](<../../../README.md>), [changelog](<../../../CHANGELOG.md#L14-L83>), [UI guide](<../../UI.md>), [roadmap](<../../ROADMAP.md>), [MSIX manifest](<../../../packaging/windows/Package.appxmanifest>) and [Store update proposal](<../../STORE-UPDATE-2026-12-25.md>). All five corresponding scenes were operated and captured in this task. The screenshot executable matches the program inside the local Store package by hash. These checks do not replace Store installation, upgrade or full functional regression testing.

## 9. Maintainer checks before publication — do not paste

- Match the actual uploaded build to v0.7.0 and check its package identity and version. The current [manifest](<../../../packaging/windows/Package.appxmanifest#L13-L28>) uses 0.7.0.0; the [unreleased note](<../../../CHANGELOG.md#L9-L16>) and [historical packaging note](<../../../CHANGELOG.md#L41-L45>) describe differing script behavior. The template does not establish the version currently installed from the Store.
- The manifest requires Windows.Desktop 10.0.22000.0, starting with Windows 11; do not add Windows 10 compatibility claims. It declares en-US resources, while the UI guide documents Simplified Chinese and English in the app. Check both listing languages and match the actual UI and screenshots to each.
- Five fresh screenshots have been checked for workspace information, F11 layout, find options, encoding choices and the Ctrl+P switcher. Keep each image paired with its caption. Recheck the images if the application is rebuilt or its interface changes before publication.
- Separately validate the upgrade from the previous version, draft recovery, saving and encoding behavior. Verify the dedicated support, privacy and website fields. Project and download information comes from the [README](<../../../README.md#L3-L15>); download attachments and Partner Center settings were not checked online in this task. This copy makes no promises about advertising, telemetry, recovery of every keystroke, update timing or lifetime updates.
