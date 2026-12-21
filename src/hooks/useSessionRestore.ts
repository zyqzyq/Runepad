import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef } from "react";
import { toast } from "sonner";
import { formatErrorMessage, getT, toastErrorMessage } from "@/i18n";
import { getElevatedLaunch, getLaunchFiles, listenOpenFiles } from "@/api/systemApi";
import { loadSession, loadSessionPreview } from "@/api/sessionApi";
import { confirmCloseWithoutSession, finishWindowClose } from "@/api/windowApi";
import { useCloseTab } from "@/hooks/useCloseTab";
import { syncFileWatchesNow } from "@/hooks/useDirWatcher";
import {
  disposeTabEditor,
  getDocumentRevision,
  subscribeDocumentChanges,
} from "@/lib/editorInstances";
import { basename, languageFromFilename } from "@/lib/languageFromFilename";
import { openFileInTab } from "@/lib/openFileInTab";
import {
  isSessionBusy,
  persistSessionSnapshot,
  SessionBusyError,
} from "@/lib/persistSession";
import { isPristineScratch, restoreLayout, restoreSession } from "@/lib/restoreSession";
import { startupMark, startupMeasure } from "@/lib/startupPerf";
import { useEditorStore } from "@/stores/editorStore";
import { useExplorerStore } from "@/stores/explorerStore";
import { useRuntimeStore } from "@/stores/runtimeStore";
import { useTabStore } from "@/stores/tabStore";
import { useUiStore } from "@/stores/uiStore";

const SAVE_DEBOUNCE_MS = 2000;
const DIRTY_SAVE_DEBOUNCE_MS = 500;
const MAX_SAVE_WAIT_MS = 5000;
const WINDOW_CLOSING_EVENT = "runepad://window-closing";

async function openLaunchFiles(paths: string[]): Promise<void> {
  const { tabs } = useTabStore.getState();
  const initial = tabs.length === 1 && isPristineScratch(tabs[0]!) ? tabs[0] : null;
  const revision = initial && getDocumentRevision(initial.id);
  let opened = false;
  for (const path of paths) {
    try {
      await openFileInTab(path);
      opened = true;
    } catch (e) {
      toast.error(toastErrorMessage(e));
    }
  }
  if (!opened || !initial) return;

  // The user could have typed, saved, or closed the blank tab during readFile.
  const current = useTabStore.getState().tabs.find((t) => t.id === initial.id);
  if (!current || getDocumentRevision(current.id) !== revision || !isPristineScratch(current)) return;
  disposeTabEditor(initial.id);
  useEditorStore.getState().removeMeta(initial.id);
  useTabStore.getState().closeTab(initial.id);
}

export function useSessionRestore(): void {
  const restoreDone = useRef(false);
  const { requestCloseTab } = useCloseTab();

  useEffect(() => {
    let active = true;
    let elevated = false;
    let blocked = false;
    let closing = false;
    let generation = 0;
    let editedAtStartup = false;
    let saveTimer: ReturnType<typeof setTimeout> | undefined;
    let saveDeadline: ReturnType<typeof setTimeout> | undefined;
    const queuedPaths: string[] = [];

    const cancelTimers = (): void => {
      clearTimeout(saveTimer);
      clearTimeout(saveDeadline);
      saveTimer = undefined;
      saveDeadline = undefined;
    };
    const showSaveError = (error: unknown): void => {
      toast.error(getT()("toast.sessionSaveFailed", { message: formatErrorMessage(error) }));
    };
    const persist = (): void => {
      cancelTimers();
      if (!active || !restoreDone.current || elevated || blocked || closing) return;
      void persistSessionSnapshot().catch((e: unknown) => {
        if (!(e instanceof SessionBusyError)) showSaveError(e);
        else if (active && !closing) saveDeadline ??= setTimeout(persist, DIRTY_SAVE_DEBOUNCE_MS);
      });
    };
    const changed = (text = false): void => {
      generation++;
      if (!restoreDone.current) {
        editedAtStartup ||= text;
        return;
      }
      if (elevated || blocked || closing) return;
      clearTimeout(saveTimer);
      const dirty = text || useTabStore.getState().tabs.some((t) => t.isDirty);
      saveTimer = setTimeout(persist, dirty ? DIRTY_SAVE_DEBOUNCE_MS : SAVE_DEBOUNCE_MS);
      // Continued typing should not postpone a recovery checkpoint forever.
      saveDeadline ??= setTimeout(persist, MAX_SAVE_WAIT_MS);
    };

    const restore = async (): Promise<void> => {
      let launch: Promise<string[]> | undefined;
      try {
        const draft = await getElevatedLaunch();
        if (!active) return;
        if (draft) {
          elevated = true;
          useRuntimeStore.getState().setElevatedTargetPath(draft.path);
          useExplorerStore.getState().closeRoot();
          const filename = basename(draft.path);
          await restoreSession({
            version: 2,
            activeIndex: 0,
            tabs: [{
              filepath: draft.path,
              filename,
              isNew: false,
              encoding: draft.encoding,
              lineEnding: draft.lineEnding,
              language: languageFromFilename(filename),
              content: draft.content,
              isDirty: true,
              diskModifiedMs: draft.modifiedMs,
              diskFingerprint: draft.fingerprint,
            }],
            explorerRoot: null,
            expandedPaths: [],
            theme: null,
          });
          if (active) restoreDone.current = true;
          return;
        }
        launch = getLaunchFiles().catch((e: unknown) => {
          toast.error(toastErrorMessage(e));
          return [];
        });
        startupMark("session-preview-load-start");
        // A broken preview is recoverable if the authoritative snapshot loads.
        let previewError: unknown;
        const preview = await loadSessionPreview().catch((e: unknown) => {
          previewError = e;
          return null;
        });
        if (!active) return;
        startupMeasure("session-preview-load", "session-preview-load-start");
        if (preview) restoreLayout(preview);

        startupMark("session-load-start");
        const snapshot = await loadSession();
        if (!active) return;
        startupMeasure("session-load", "session-load-start");
        if (snapshot) {
          await restoreSession(snapshot, { awaitActiveTabLoad: false });
        } else if (preview || previewError) {
          // Never promote metadata without content to a valid empty session.
          throw previewError ?? new Error(getT()("toast.sessionRestoreBlocked"));
        }
      } catch (e) {
        if (!active) return;
        blocked = true;
        const message = formatErrorMessage(e);
        const warning = getT()("toast.sessionRestoreBlocked");
        toast.error(warning, { description: message === warning ? undefined : message });
      }

      if (!active) return;
      if (!useTabStore.getState().tabs.length) useTabStore.getState().addNewTab();
      // A slow or unreachable file must not hold up checkpoints or window close.
      restoreDone.current = true;
      if (elevated) return;
      syncFileWatchesNow();
      if (editedAtStartup) changed(true);
      if (queuedPaths.length) void openLaunchFiles(queuedPaths.splice(0)).catch(reportError);
      const paths = await launch;
      if (!active) return;
      if (paths?.length) await openLaunchFiles(paths);
      startupMeasure("launch-files-opened");
    };

    const close = async (): Promise<void> => {
      if (!active || closing) return;
      if (!restoreDone.current || isSessionBusy()) {
        toast.error(getT()("toast.sessionCloseBusy"));
        return;
      }
      // The isolated editor has no recovery session. Confirm unsaved changes
      // through the same guard used when closing its single tab.
      if (elevated) {
        const { activeId } = useTabStore.getState();
        if (activeId) requestCloseTab(activeId);
        return;
      }
      const hasDraft = () => useTabStore.getState().tabs.some((t) => t.isDirty);
      if (blocked && hasDraft()) {
        toast.error(getT()("toast.sessionRestoreBlocked"));
        return;
      }

      closing = true;
      cancelTimers();
      const before = generation;
      const wasInert = document.body.inert;
      try {
        if (!blocked) {
          try {
            await persistSessionSnapshot({ includeWindowState: true });
          } catch (e) {
            if (!active) return;
            if (e instanceof SessionBusyError || hasDraft() || generation !== before || isSessionBusy()) {
              throw e;
            }
            const confirmed = await confirmCloseWithoutSession(
              getT()("dialog.closeWithoutSession", { message: formatErrorMessage(e) }),
            );
            if (!confirmed || hasDraft()) return;
          }
        }
        if (!active) return;
        // Committing the snapshot may have taken a while. Block input only for
        // the final handoff, then re-check in case losing focus ended an IME edit.
        document.body.inert = true;
        if (generation !== before || isSessionBusy()) {
          toast.error(getT()("toast.sessionCloseBusy"));
          return;
        }
        await finishWindowClose();
      } catch (e) {
        if (e instanceof SessionBusyError) {
          toast.error(getT()("toast.sessionCloseBusy"));
          changed(true);
        } else {
          showSaveError(e);
        }
      } finally {
        document.body.inert = wasInert;
        closing = false;
        if (active && generation !== before) changed(true);
      }
    };

    const onVisibility = (): void => {
      if (document.visibilityState === "hidden" && saveDeadline !== undefined) persist();
    };
    const unsubs = [
      useTabStore.subscribe(() => changed()),
      subscribeDocumentChanges(() => changed(true)),
      useExplorerStore.subscribe((state, prev) => {
        if (state.rootPath !== prev.rootPath || state.expandedPaths !== prev.expandedPaths) changed();
      }),
      useUiStore.subscribe((state, prev) => {
        if (state.theme !== prev.theme || state.sidebarCollapsed !== prev.sidebarCollapsed ||
            state.sidebarWidth !== prev.sidebarWidth) changed();
      }),
    ];
    document.addEventListener("visibilitychange", onVisibility);
    const register = (unlisten: () => void): void => {
      if (active) unsubs.push(unlisten);
      else unlisten();
    };
    const reportError = (e: unknown): void => { toast.error(toastErrorMessage(e)); };
    void listen(WINDOW_CLOSING_EVENT, () => { void close(); }).then(register, reportError);
    void listenOpenFiles((paths) => {
      if (!active || elevated || closing) return;
      if (!restoreDone.current) queuedPaths.push(...paths);
      else void openLaunchFiles(paths).then(syncFileWatchesNow, reportError);
    }).then(register, reportError);

    // StrictMode mounts the effect twice. Only the surviving mount starts IO.
    void Promise.resolve().then(() => {
      if (active) return restore();
    }).catch(reportError);
    return () => {
      active = false;
      restoreDone.current = false;
      cancelTimers();
      for (const unsub of unsubs) unsub();
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [requestCloseTab]);
}
