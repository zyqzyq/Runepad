// Runepad | Module: buildSessionSnapshot | Depends on: editorInstances, stores

import { getT } from "@/i18n";
import { getDocumentText } from "@/lib/editorInstances";
import { useExplorerStore } from "@/stores/explorerStore";
import { useTabStore } from "@/stores/tabStore";
import { useUiStore } from "@/stores/uiStore";
import type {
  SessionSnapshot,
  SessionTab,
  SessionWindowState,
} from "@/types/session";
import type { Tab } from "@/types/tab";

const SESSION_VERSION = 2;

interface BuildSessionSnapshotOptions {
  windowState?: SessionWindowState | null;
}

function tabNeedsContent(tab: Tab): boolean {
  return tab.isDirty || tab.isNew || tab.filepath === null;
}

function tabToSessionTab(tab: Tab): SessionTab {
  const needsContent = tabNeedsContent(tab);
  let content = needsContent ? getDocumentText(tab.id) : undefined;
  if (needsContent && content === undefined) {
    // A pristine untitled tab may never have mounted. A missing draft is
    // different from an intentionally emptied document and must block the write.
    if (!tab.isNew || tab.isDirty) {
      throw new Error(getT()("toast.sessionMissingDraft", { filename: tab.filename }));
    }
    content = "";
  }

  return {
    filepath: tab.filepath,
    filename: tab.filename,
    isNew: tab.isNew,
    encoding: tab.encoding,
    lineEnding: tab.lineEnding,
    language: tab.language,
    content,
    isDirty: tab.isDirty,
    diskModifiedMs: tab.diskModifiedMs,
    diskFingerprint: tab.diskFingerprint,
    byteLength: tab.byteLength,
  };
}

export function buildSessionSnapshot(
  options: BuildSessionSnapshotOptions = {},
): SessionSnapshot {
  const { tabs, activeId } = useTabStore.getState();
  const { rootPath, expandedPaths } = useExplorerStore.getState();
  const { theme, sidebarCollapsed, sidebarWidth } = useUiStore.getState();

  const activeIndex = Math.max(
    0,
    activeId ? tabs.findIndex((t) => t.id === activeId) : 0,
  );

  return {
    version: SESSION_VERSION,
    activeIndex,
    tabs: tabs.map(tabToSessionTab),
    explorerRoot: rootPath,
    expandedPaths: Object.keys(expandedPaths),
    theme,
    sidebarCollapsed,
    sidebarWidth,
    windowState: options.windowState ?? null,
  };
}
