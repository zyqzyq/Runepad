import { useCallback } from "react";
import { toast } from "sonner";
import { finishWindowClose } from "@/api/windowApi";
import { getT, toastErrorMessage } from "@/i18n";
import { disposeTabEditor, isDocumentComposing } from "@/lib/editorInstances";
import { isSaving } from "@/lib/reloadTabFromDisk";
import { useCloseTabStore } from "@/stores/closeTabStore";
import { useEditorStore } from "@/stores/editorStore";
import { useFileChangeStore } from "@/stores/fileChangeStore";
import { useRuntimeStore } from "@/stores/runtimeStore";
import { useTabStore } from "@/stores/tabStore";

function busy(id: string): boolean {
  if (!isSaving(id) && !isDocumentComposing(id)) return false;
  toast.error(getT()("toast.fileBusy"));
  return true;
}

export function useCloseTab(): {
  requestCloseTab: (id: string) => void;
  requestCloseTabs: (ids: string[]) => void;
  forceCloseTab: (id: string, onlyIfClean?: boolean) => void;
  closeTransferredTab: (id: string) => void;
  cancelCloseTabs: () => void;
} {
  const setPendingTabId = useCloseTabStore((s) => s.setPendingTabId);
  const setPendingTabIds = useCloseTabStore((s) => s.setPendingTabIds);
  const clearPendingTabs = useCloseTabStore((s) => s.clearPendingTabs);
  const closeTab = useTabStore((s) => s.closeTab);
  const removeMeta = useEditorStore((s) => s.removeMeta);

  const closeTabNow = useCallback(
    (id: string) => {
      if (useRuntimeStore.getState().elevatedTargetPath !== null) {
        // This is the only tab. Keep its document intact if closing fails.
        void finishWindowClose().catch((e: unknown) => toast.error(toastErrorMessage(e)));
        return;
      }
      disposeTabEditor(id);
      removeMeta(id);
      useFileChangeStore.getState().clear(id);
      closeTab(id);
    },
    [closeTab, removeMeta],
  );

  const requestCloseTabs = useCallback(
    (ids: string[]) => {
      const queue = [...new Set(ids)];

      while (queue.length > 0) {
        const id = queue.shift();
        if (!id) continue;

        const tab = useTabStore.getState().tabs.find((t) => t.id === id);
        if (!tab) continue;
        if (busy(id)) return;

        if (tab.isDirty) {
          setPendingTabId(id);
          setPendingTabIds(queue);
          return;
        }

        closeTabNow(id);
      }

      clearPendingTabs();
    },
    [clearPendingTabs, closeTabNow, setPendingTabId, setPendingTabIds],
  );

  const forceCloseTab = useCallback(
    (id: string, onlyIfClean = false) => {
      const closeState = useCloseTabStore.getState();
      // An old save callback can arrive after Cancel, or after another
      // confirmation has opened. Never apply it to a replacement tab.
      if (closeState.pendingTabId !== id || busy(id)) return;
      const tab = useTabStore.getState().tabs.find((t) => t.id === id);
      if (!tab) {
        clearPendingTabs();
        return;
      }
      if (onlyIfClean && tab.isDirty) return;
      const queuedIds = closeState.pendingTabIds;

      closeTabNow(id);
      clearPendingTabs();

      if (queuedIds.length > 0) {
        requestCloseTabs(queuedIds);
      }
    },
    [clearPendingTabs, closeTabNow, requestCloseTabs],
  );

  const requestCloseTab = useCallback(
    (id: string) => {
      requestCloseTabs([id]);
    },
    [requestCloseTabs],
  );

  const closeTransferredTab = useCallback(
    (id: string) => {
      // A handoff can start from Ctrl+S or from Save in a bulk close dialog.
      if (useCloseTabStore.getState().pendingTabId === id) forceCloseTab(id);
      else if (!busy(id)) closeTabNow(id);
    },
    [closeTabNow, forceCloseTab],
  );

  return {
    requestCloseTab,
    requestCloseTabs,
    forceCloseTab,
    closeTransferredTab,
    cancelCloseTabs: clearPendingTabs,
  };
}
