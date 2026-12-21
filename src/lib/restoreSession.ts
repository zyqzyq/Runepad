// Runepad | Module: restoreSession | Depends on: fileApi, editorInstances, stores

import { readDir } from "@/api/dirApi";
import { getFileMetadata } from "@/api/fileApi";
import { getT } from "@/i18n";
import {
  disposeTabEditor,
  getDocumentRevision,
  getDocumentText,
  isDocumentComposing,
} from "@/lib/editorInstances";
import { languageFromFilename } from "@/lib/languageFromFilename";
import { normalizePath } from "@/lib/normalizePath";
import { isSavePathReserved } from "@/lib/openFileInTab";
import { isSaving, loadTabContentFromDisk } from "@/lib/reloadTabFromDisk";
import { setEditorContent } from "@/lib/setEditorContent";
import { startupMark, startupMeasure } from "@/lib/startupPerf";
import { useEditorStore } from "@/stores/editorStore";
import { useExplorerStore } from "@/stores/explorerStore";
import { useFileChangeStore } from "@/stores/fileChangeStore";
import { useTabStore } from "@/stores/tabStore";
import { DEFAULT_SIDEBAR_WIDTH, useUiStore } from "@/stores/uiStore";
import type { SessionSnapshot, SessionTab } from "@/types/session";
import type { Tab } from "@/types/tab";

/** Preview metadata is a hint only. It cannot create editable documents. */
export function restoreLayout(snapshot: SessionSnapshot): void {
  const ui = useUiStore.getState();
  const { theme, sidebarCollapsed, sidebarWidth } = snapshot;
  if (theme === "light" || theme === "dark" || theme === "system") {
    if (theme !== ui.theme) ui.setTheme(theme);
  }
  if (ui.sidebarCollapsed !== !!sidebarCollapsed) {
    ui.setSidebarCollapsed(!!sidebarCollapsed);
  }
  const width = sidebarWidth ?? DEFAULT_SIDEBAR_WIDTH;
  if (ui.sidebarWidth !== width) ui.setSidebarWidth(width);
}

export function isPristineScratch(tab: Tab): boolean {
  return tab.isNew && !tab.filepath && !tab.isDirty &&
    !isSaving(tab.id) && !isDocumentComposing(tab.id) &&
    !getDocumentText(tab.id);
}

function sessionTabToTab(st: SessionTab): Tab {
  if (st.content == null && (st.isDirty || (!st.filepath && !st.isNew))) {
    throw new Error(getT()("toast.sessionMissingDraft", { filename: st.filename }));
  }
  return {
    id: crypto.randomUUID(),
    filename: st.filename,
    filepath: st.filepath,
    isNew: st.isNew,
    // Old snapshots may lack a reliable dirty flag. An explicit file body
    // (even an intentional deletion) must survive the first checkpoint.
    isDirty: st.isDirty || (st.content != null && (!!st.filepath || st.content.length > 0)),
    encoding: st.encoding,
    lineEnding: st.lineEnding === "CRLF" ? "CRLF" : "LF",
    diskModifiedMs: st.diskModifiedMs,
    diskFingerprint: st.diskFingerprint,
    byteLength: st.byteLength,
    language: st.language && st.language !== "plaintext"
      ? st.language
      : languageFromFilename(st.filename),
  };
}

async function checkDirtyFile(tab: Tab): Promise<void> {
  if (!tab.filepath || !tab.isDirty || tab.diskModifiedMs == null) return;
  const revision = getDocumentRevision(tab.id);
  try {
    const metadata = await getFileMetadata(tab.filepath);
    const current = useTabStore.getState().tabs.find((t) => t.id === tab.id);
    if (
      current?.isDirty && current.filepath === tab.filepath &&
      getDocumentRevision(tab.id) === revision &&
      metadata.modifiedMs !== tab.diskModifiedMs
    ) {
      useFileChangeStore.getState().enqueue(tab.id);
    }
  } catch {
    // Keep the draft even if the original file is no longer accessible.
  }
}

async function loadExplorerTree(root: string, expanded: string[]): Promise<void> {
  for (const path of new Set([root, ...expanded])) {
    const store = useExplorerStore.getState();
    if (store.rootPath !== root) return;
    if (!store.isExpanded(path) || store.childrenByPath[path]) continue;
    try {
      if (path === root) startupMark("explorer-root-load-start");
      const entries = await readDir(path);
      const current = useExplorerStore.getState();
      if (current.rootPath !== root) return;
      if (!current.childrenByPath[path]) current.setChildren(path, entries);
      if (path === root) {
        startupMeasure("explorer-root-loaded", "explorer-root-load-start");
      }
    } catch {
      // Unavailable directories do not invalidate the text recovery data.
    }
  }
}

/** Install the complete session once. Anything opened or typed while the
 * snapshot was in flight stays live, including the user's active tab. */
export async function restoreSession(
  snapshot: SessionSnapshot,
  options: { awaitActiveTabLoad?: boolean; awaitExplorerRootLoad?: boolean } = {},
): Promise<void> {
  if (snapshot.version !== 1 && snapshot.version !== 2) {
    throw new Error(getT()("toast.sessionRestoreBlocked"));
  }
  // Validate all drafts before replacing even the first tab.
  const restored = snapshot.tabs.map(sessionTabToTab);
  const store = useTabStore.getState();
  const initial = store.tabs.length === 1 ? store.tabs[0] : undefined;
  const removeInitial = initial && isPristineScratch(initial);
  const live = removeInitial ? [] : store.tabs;
  const paths = new Set(live.flatMap((t) => t.filepath ? [normalizePath(t.filepath)] : []));
  const tabs: Tab[] = [];
  let selected: Tab | undefined;
  for (const [index, tab] of restored.entries()) {
    const content = snapshot.tabs[index]!.content;
    if (tab.filepath) {
      const key = normalizePath(tab.filepath);
      if (paths.has(key) || isSavePathReserved(tab.filepath)) {
        if (!tab.isDirty) continue;
        // Preserve both versions of a concurrently opened file. Recovery must
        // never create two writers targeting the same on-disk path.
        tab.filepath = null;
        tab.isNew = true;
        tab.diskFingerprint = undefined;
        tab.diskModifiedMs = undefined;
      }
      paths.add(key);
    }
    if (tab.isDirty || tab.isNew || !tab.filepath) {
      setEditorContent(tab.id, content ?? "");
    }
    if (index === snapshot.activeIndex) selected = tab;
    tabs.push(tab);
  }
  if (removeInitial) {
    disposeTabEditor(initial.id);
    useEditorStore.getState().removeMeta(initial.id);
  }
  const active = live.find((tab) => tab.id === store.activeId) ?? selected ?? tabs[0];
  restoreLayout(snapshot);
  store.replaceTabs([...tabs, ...live], active?.id ?? null);
  startupMeasure("session-ui-restored", "start");

  // Inactive clean tabs load lazily on activation. EditorArea shares this
  // in-flight read, including when React mounts the view during restoration.
  const activeLoad = active?.filepath && !active.isDirty && !active.isNew
    ? loadTabContentFromDisk(active)
    : undefined;
  const { explorerRoot, expandedPaths } = snapshot;
  let explorer: Promise<void> | undefined;
  if (explorerRoot && !useExplorerStore.getState().rootPath) {
    useExplorerStore.getState().restoreExplorer(explorerRoot, expandedPaths);
    startupMeasure("explorer-state-restored", "start");
    explorer = loadExplorerTree(explorerRoot, expandedPaths);
  }
  for (const tab of tabs) {
    if (tab.isDirty) void checkDirtyFile(tab);
  }
  if (options.awaitActiveTabLoad !== false) await activeLoad;
  if (options.awaitExplorerRootLoad) await explorer;
}
