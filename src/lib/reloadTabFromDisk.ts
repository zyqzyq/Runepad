// Runepad | Module: reloadTabFromDisk | Depends on: fileApi, editor helpers, stores

import { toast } from "sonner";
import { readFile } from "@/api/fileApi";
import { getT } from "@/i18n";
import { getDocumentRevision, hasDocument, isDocumentComposing } from "@/lib/editorInstances";
import { languageFromFilename } from "@/lib/languageFromFilename";
import { setEditorContent } from "@/lib/setEditorContent";
import { startupEvent, startupMark, startupMeasure } from "@/lib/startupPerf";
import { useFileChangeStore } from "@/stores/fileChangeStore";
import { useTabStore } from "@/stores/tabStore";
import type { Tab } from "@/types/tab";

type ReadReason = "initial" | "watch" | "discard";
interface LoadTabContentOptions {
  showErrorToast?: boolean;
}

interface Loading {
  path: string;
  reason: ReadReason;
  promise: Promise<boolean>;
}

const loading = new Map<string, Loading>();
const saving = new Map<string, Promise<void>>();

export function isSaving(tabId?: string): boolean {
  return tabId === undefined ? saving.size > 0 : saving.has(tabId);
}

// A save invalidates any earlier read, even if the file's mtime did not change.
// Watch notifications during the write can check the committed fingerprint later.
export function beginSave(tabId: string): () => void {
  loading.delete(tabId);
  let done!: () => void;
  saving.set(tabId, new Promise<void>((resolve) => { done = resolve; }));
  return () => {
    saving.delete(tabId);
    done();
  };
}

export function pendingSave(tabId: string): Promise<void> | undefined {
  return saving.get(tabId);
}

function findTab(tabId: string): Tab | undefined {
  return useTabStore.getState().tabs.find((t) => t.id === tabId);
}

function readTab(
  tab: Tab,
  reason: ReadReason,
  showErrorToast: boolean,
): Promise<boolean> {
  const { id, filepath: path } = tab;
  const current = findTab(id);
  const initial = reason === "initial";
  // Initial restore may remove a tab only on an actual read failure. A stale
  // or superseded read is never permission to remove it or discard a draft.
  if (!path || !current || current.filepath !== path || isSaving(id)) {
    return Promise.resolve(initial);
  }
  if (initial && (current.isDirty || hasDocument(id))) return Promise.resolve(true);
  if (reason !== "watch" && isDocumentComposing(id)) {
    if (reason === "discard") toast.error(getT()("toast.fileBusy"));
    return Promise.resolve(initial);
  }
  const pending = loading.get(id);
  if (pending?.path === path) {
    // An activation or discard read may already have captured the old bytes
    // when a new disk event arrives. Revalidate after it settles.
    if (reason === "watch" && pending.reason !== "watch") {
      return pending.promise.then(() => readTab(tab, reason, showErrorToast));
    }
    if (initial || pending.reason === "discard") return pending.promise;
  }

  const revision = getDocumentRevision(id);
  const needsConfirmation = reason === "discard" &&
    useFileChangeStore.getState().pendingTabIds.includes(id);
  const mark = `tab-content-load-start-${id}`;
  startupMark(mark);
  startupEvent("tab-content-load-start", `filename=${current.filename}`);

  const promise: Promise<boolean> = readFile(path).then((file) => {
    const live = findTab(id);
    if (!live || live.filepath !== path || loading.get(id)?.promise !== promise) {
      return initial;
    }
    // Watchers also report our own writes. Do not reset selection/history or
    // ask to discard a newer draft when the on-disk bytes still match.
    if (reason === "watch" && hasDocument(id) && file.fingerprint &&
        file.fingerprint === live.diskFingerprint) {
      return true;
    }
    if (getDocumentRevision(id) !== revision || isDocumentComposing(id) ||
        (reason !== "discard" && live.isDirty)) {
      if (reason === "watch") useFileChangeStore.getState().enqueue(id);
      return initial;
    }
    if (needsConfirmation && !useFileChangeStore.getState().pendingTabIds.includes(id)) {
      return false;
    }
    setEditorContent(id, file.content);
    useTabStore.getState().updateTab(id, {
      encoding: file.encoding,
      lineEnding: file.lineEnding,
      language: languageFromFilename(live.filename),
      isDirty: false,
      diskModifiedMs: file.modifiedMs,
      diskFingerprint: file.fingerprint,
      byteLength: file.byteLength,
    });
    startupMeasure(`tab-content-load:${live.filename}`, mark);
    startupEvent("tab-content-load-end", `filename=${live.filename} chars=${file.content.length}`);
    return true;
  }).catch((e: unknown) => {
    const live = findTab(id);
    if (loading.get(id)?.promise !== promise || live?.filepath !== path ||
        getDocumentRevision(id) !== revision || isDocumentComposing(id) ||
        (initial && (live.isDirty || hasDocument(id)))) return initial;
    if (showErrorToast) {
      toast.error(getT()("toast.reloadFailed", {
        filename: live.filename,
        message: e instanceof Error ? e.message : String(e),
      }));
    }
    startupMeasure(`tab-content-load-failed:${live.filename}`, mark);
    return false;
  }).finally(() => {
    if (loading.get(id)?.promise === promise) loading.delete(id);
  });
  loading.set(id, { path, reason, promise });
  return promise;
}

/** Deduplicate startup and activation reads, without replacing any live draft. */
export function loadTabContentFromDisk(
  tab: Tab,
  options: LoadTabContentOptions = {},
): Promise<boolean> {
  return readTab(tab, "initial", options.showErrorToast ?? true);
}

/** Only the explicit "discard and reload" action may replace dirty text. */
export function reloadTabFromDisk(tab: Tab, reason: "discard" | "watch" = "discard"): Promise<boolean> {
  return readTab(tab, reason, true);
}
