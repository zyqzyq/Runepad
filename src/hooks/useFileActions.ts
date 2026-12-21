import { useCallback } from "react";
import { toast } from "sonner";
import { isFilePermissionDenied, openDialog, saveDialog, writeFile } from "@/api/fileApi";
import { launchElevatedEditor } from "@/api/systemApi";
import { useCloseTab } from "@/hooks/useCloseTab";
import { getT, toastErrorMessage } from "@/i18n";
import { getTextFileDialogFilters } from "@/lib/dialogFilters";
import {
  getDocumentRevision,
  getDocumentText,
  isDocumentComposing,
} from "@/lib/editorInstances";
import { basename, languageFromFilename } from "@/lib/languageFromFilename";
import { pathsMatch } from "@/lib/normalizePath";
import { openFileInTab, reserveSavePath } from "@/lib/openFileInTab";
import { beginSave, isSaving } from "@/lib/reloadTabFromDisk";
import { useFileChangeStore } from "@/stores/fileChangeStore";
import { useRecentFilesStore } from "@/stores/recentFilesStore";
import { usePermissionSaveStore } from "@/stores/permissionSaveStore";
import { useRuntimeStore } from "@/stores/runtimeStore";
import { useTabStore } from "@/stores/tabStore";

export { isSaving };

async function saveTabById(tabId: string, saveAs = false): Promise<boolean> {
  const tab = useTabStore.getState().tabs.find((t) => t.id === tabId);
  if (!tab) return false;
  const elevatedTarget = useRuntimeStore.getState().elevatedTargetPath;
  if (elevatedTarget !== null && (saveAs || tab.filepath !== elevatedTarget)) return false;
  if (isSaving(tabId) || isDocumentComposing(tabId)) {
    toast.error(getT()("toast.fileBusy"));
    return false;
  }

  // Missing text in a restored or loading tab is not an intentional deletion.
  const revision = getDocumentRevision(tabId);
  const content = getDocumentText(tabId) ?? (tab.isNew && !tab.isDirty ? "" : undefined);
  if (content === undefined) {
    toast.error(getT()("toast.documentNotReady"));
    return false;
  }

  const finish = beginSave(tabId);
  let releasePath: (() => void) | undefined;
  let path = tab.filepath;
  try {
    // Legacy drafts may have no known disk version. Require a native file
    // chooser unless the target was already selected before UAC handoff.
    const unknownVersion = !tab.diskFingerprint && tab.diskModifiedMs == null;
    if (!path || saveAs || (unknownVersion && elevatedTarget === null)) {
      path = await saveDialog({
        defaultPath: tab.filepath ?? tab.filename,
        filters: getTextFileDialogFilters(),
      });
      if (!path) return false;
      if (
        getDocumentRevision(tabId) !== revision ||
        isDocumentComposing(tabId) ||
        !useTabStore.getState().tabs.some((t) => t.id === tabId && t.filepath === tab.filepath)
      ) {
        toast.error(getT()("toast.fileBusy"));
        return false;
      }
    }

    releasePath = reserveSavePath(path, tabId);
    const original = tab.filepath != null && pathsMatch(path, tab.filepath);
    const disk = await writeFile(path, content, {
      encoding: tab.encoding,
      lineEnding: tab.lineEnding,
      expectedFingerprint: original ? tab.diskFingerprint : undefined,
      expectedModifiedMs: original ? tab.diskModifiedMs : undefined,
    });
    const current = useTabStore.getState().tabs.find((t) => t.id === tabId);
    if (!current || current.filepath !== tab.filepath) return false;

    // A newer buffer stays dirty, but the *next* save must compare against
    // the version just written, even for a newly named background document.
    const changed = getDocumentRevision(tabId) !== revision || isDocumentComposing(tabId);
    const filename = basename(path);
    useTabStore.getState().updateTab(tabId, {
      filepath: path,
      filename,
      isNew: false,
      isDirty: changed,
      language: languageFromFilename(filename),
      diskModifiedMs: disk.modifiedMs,
      diskFingerprint: disk.fingerprint,
      byteLength: disk.byteLength,
    });
    useFileChangeStore.getState().clear(tabId);
    useRecentFilesStore.getState().push(path);
    if (disk.byteLength > 10 * 1024 * 1024) {
      toast.warning(getT()("toast.savedOversize"));
    }
    if (changed) {
      toast.warning(getT()("toast.changedDuringSave"));
      return false;
    }
    return true;
  } catch (e) {
    if (releasePath && path && elevatedTarget === null && isFilePermissionDenied(e)) {
      usePermissionSaveStore.getState().requestElevatedEdit({ tabId, path });
      return false;
    }
    toast.error(toastErrorMessage(e), {
      description: releasePath && elevatedTarget === null ? getT()("toast.saveAsHint") : undefined,
    });
    return false;
  } finally {
    releasePath?.();
    finish();
  }
}

async function reopenTabAsAdministrator(tabId: string, path: string): Promise<boolean> {
  const tab = useTabStore.getState().tabs.find((t) => t.id === tabId);
  if (!tab || useRuntimeStore.getState().elevatedTargetPath !== null) return false;
  if (isSaving(tabId) || isDocumentComposing(tabId)) {
    toast.error(getT()("toast.fileBusy"));
    return false;
  }
  const content = getDocumentText(tabId);
  if (content === undefined) {
    toast.error(getT()("toast.documentNotReady"));
    return false;
  }
  const revision = getDocumentRevision(tabId);
  const original = tab.filepath !== null && pathsMatch(path, tab.filepath);
  const release = reserveSavePath(path, tabId);
  const finish = beginSave(tabId);
  try {
    await launchElevatedEditor({
      path,
      content,
      encoding: tab.encoding,
      lineEnding: tab.lineEnding,
      modifiedMs: original ? tab.diskModifiedMs : undefined,
      fingerprint: original ? tab.diskFingerprint : undefined,
    });
    // Do not let a delayed UAC confirmation discard edits made after handoff.
    if (getDocumentRevision(tabId) !== revision || isDocumentComposing(tabId)) {
      usePermissionSaveStore.getState().clearRequest();
      toast.warning(getT()("toast.changedDuringHandoff"));
      return false;
    }
    return true;
  } finally {
    release();
    finish();
  }
}

async function saveActive(saveAs: boolean): Promise<void> {
  const id = useTabStore.getState().activeId;
  if (!id || !(await saveTabById(id, saveAs))) return;
  const saved = useTabStore.getState().tabs.find((t) => t.id === id);
  if (saved) toast.success(getT()("toast.saved", { filename: saved.filename }));
}

export function useFileActions() {
  const addNewTab = useTabStore((s) => s.addNewTab);
  const { requestCloseTab } = useCloseTab();
  const newFile = useCallback(() => {
    if (useRuntimeStore.getState().elevatedTargetPath === null) addNewTab();
  }, [addNewTab]);

  const openFile = useCallback(async () => {
    if (useRuntimeStore.getState().elevatedTargetPath !== null) return;
    try {
      const selected = await openDialog({ filters: getTextFileDialogFilters() });
      if (!selected || Array.isArray(selected)) return;
      await openFileInTab(selected);
    } catch (e) {
      toast.error(toastErrorMessage(e));
    }
  }, []);

  const saveFile = useCallback(() => saveActive(false), []);
  const saveAsFile = useCallback(() => saveActive(true), []);
  const closeActiveTab = useCallback(() => {
    const { activeId } = useTabStore.getState();
    if (activeId) requestCloseTab(activeId);
  }, [requestCloseTab]);

  return {
    newFile, openFile, saveFile, saveAsFile, saveTabById, reopenTabAsAdministrator, closeActiveTab,
  };
}
