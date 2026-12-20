// Runepad | Module: openFileInTab | Depends on: fileApi, stores, editor helpers

import { readFile } from "@/api/fileApi";
import { syncFileWatchesNow } from "@/hooks/useDirWatcher";
import { getT } from "@/i18n";
import { handleChangedTabFromDisk } from "@/lib/fileChangeDecision";
import { basename, languageFromFilename } from "@/lib/languageFromFilename";
import { normalizePath } from "@/lib/normalizePath";
import { pendingInitialDocs } from "@/lib/pendingDocs";
import { useRecentFilesStore } from "@/stores/recentFilesStore";
import { useTabStore } from "@/stores/tabStore";

// One owner for a destination, including while an untitled tab has no filepath.
const operations = new Map<string, Promise<void> | "saving">();

function findPath(normalized: string, exceptId?: string) {
  return useTabStore.getState().tabs.find(
    (tab) => tab.id !== exceptId && tab.filepath && normalizePath(tab.filepath) === normalized,
  );
}

export function isSavePathReserved(path: string): boolean {
  return operations.get(normalizePath(path)) === "saving";
}

export function reserveSavePath(path: string, tabId: string): () => void {
  const key = normalizePath(path);
  if (findPath(key, tabId) || operations.has(key)) {
    throw new Error(getT()("toast.destinationOpen"));
  }
  operations.set(key, "saving");
  return () => { operations.delete(key); };
}

async function readIntoTab(path: string, key: string): Promise<void> {
  const file = await readFile(path);
  // Restore can populate the store while the open request is in flight.
  const existing = findPath(key);
  if (existing) {
    useTabStore.getState().setActiveTab(existing.id);
    return;
  }
  const filename = basename(path);
  const id = crypto.randomUUID();
  pendingInitialDocs.set(id, file.content);
  useTabStore.getState().addTabFromFile({
    id,
    filepath: path,
    filename,
    encoding: file.encoding,
    lineEnding: file.lineEnding,
    language: languageFromFilename(filename),
    diskModifiedMs: file.modifiedMs,
    diskFingerprint: file.fingerprint,
    byteLength: file.byteLength,
  });
  useRecentFilesStore.getState().push(path);
  syncFileWatchesNow();
}

export async function openFileInTab(path: string): Promise<void> {
  const key = normalizePath(path);
  const operation = operations.get(key);
  const existing = findPath(key);
  if (existing) {
    useTabStore.getState().setActiveTab(existing.id);
    // Reopening a path does not itself prove an external change. With no
    // fingerprint, leave the draft alone until a real watch event or save.
    if (existing.isDirty && existing.diskFingerprint && operation !== "saving") {
      await handleChangedTabFromDisk(existing);
    }
    return;
  }

  if (operation === "saving") throw new Error(getT()("toast.fileBusy"));
  if (operation) return operation;
  const read = readIntoTab(path, key);
  operations.set(key, read);
  try {
    await read;
  } finally {
    operations.delete(key);
  }
}
