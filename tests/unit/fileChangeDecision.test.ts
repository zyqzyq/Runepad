import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as files from "@/api/fileApi";
import { disposeTabEditor, getDocumentText } from "@/lib/editorInstances";
import { handleChangedTabFromDisk } from "@/lib/fileChangeDecision";
import { pendingInitialDocs } from "@/lib/pendingDocs";
import { loadTabContentFromDisk, reloadTabFromDisk } from "@/lib/reloadTabFromDisk";
import { setEditorContent } from "@/lib/setEditorContent";
import { useFileChangeStore } from "@/stores/fileChangeStore";
import { useTabStore } from "@/stores/tabStore";
import { makeTab, resetStores } from "../helpers/storeState";

const file: files.ReadFileResponse = {
  content: "external",
  encoding: "UTF-8",
  lineEnding: "LF",
  modifiedMs: 100,
  fingerprint: "after",
  byteLength: 8,
};
const tab = { ...makeTab({ id: "a", filepath: "C:/work/a.txt", isNew: false }),
  diskFingerprint: "before" };

function edit(text: string): void {
  setEditorContent(tab.id, text);
  useTabStore.getState().markDirty(tab.id, true);
}

describe("document reads and watcher decisions", () => {
  beforeEach(() => {
    resetStores([tab]);
    pendingInitialDocs.set(tab.id, "original");
    vi.spyOn(files, "readFile").mockResolvedValue(file);
  });
  afterEach(() => disposeTabEditor(tab.id));

  it("queues an external change without replacing a dirty tab", async () => {
    edit("local");
    await handleChangedTabFromDisk(tab);
    expect(useFileChangeStore.getState().pendingTabIds).toEqual([tab.id]);
    expect(getDocumentText(tab.id)).toBe("local");
  });

  it("reloads a clean tab and advances its disk version", async () => {
    await handleChangedTabFromDisk(tab);
    expect(useFileChangeStore.getState().pendingTabIds).toEqual([]);
    expect(getDocumentText(tab.id)).toBe("external");
    expect(useTabStore.getState().getActiveTab()).toMatchObject({
      diskModifiedMs: 100, diskFingerprint: "after", byteLength: 8, isDirty: false,
    });
  });

  it("does not replay a watcher echo into a clean or newly dirty document", async () => {
    vi.mocked(files.readFile).mockResolvedValue({ ...file, fingerprint: "before" });
    await handleChangedTabFromDisk(tab);
    expect(getDocumentText(tab.id)).toBe("original");
    edit("local");
    await handleChangedTabFromDisk(tab);
    expect(useFileChangeStore.getState().pendingTabIds).toEqual([]);
    expect(getDocumentText(tab.id)).toBe("local");
  });

  it("never overwrites edits made after a watch read began", async () => {
    const reading = handleChangedTabFromDisk(tab);
    edit("local");
    await reading;
    expect(getDocumentText(tab.id)).toBe("local");
    expect(useFileChangeStore.getState().pendingTabIds).toEqual([tab.id]);
    expect(useTabStore.getState().getActiveTab()?.isDirty).toBe(true);
  });

  it("rejects a late discard if the user edits again or cancels the prompt", async () => {
    edit("local");
    useFileChangeStore.getState().enqueue(tab.id);
    const discard = reloadTabFromDisk(tab);
    edit("newer");
    expect(await discard).toBe(false);
    const cancelled = reloadTabFromDisk(tab);
    useFileChangeStore.getState().clear(tab.id);
    expect(await cancelled).toBe(false);
    expect(getDocumentText(tab.id)).toBe("newer");
  });

  it("coalesces activation and restore without replacing an existing draft", async () => {
    pendingInitialDocs.clear();
    const reads = [loadTabContentFromDisk(tab), loadTabContentFromDisk(tab)];
    expect(files.readFile).toHaveBeenCalledTimes(1);
    expect(await Promise.all(reads)).toEqual([true, true]);
    expect(getDocumentText(tab.id)).toBe("external");
    edit("local");
    expect(await loadTabContentFromDisk(tab)).toBe(true);
    expect(files.readFile).toHaveBeenCalledTimes(1);
    expect(getDocumentText(tab.id)).toBe("local");
  });

  it("will not remove a tab edited while an initial read fails", async () => {
    pendingInitialDocs.clear();
    vi.mocked(files.readFile).mockRejectedValueOnce(new Error("io"));
    const loading = loadTabContentFromDisk(tab);
    edit("keep");
    expect(await loading).toBe(true);
    expect(getDocumentText(tab.id)).toBe("keep");
  });

  it("checks disk again when a change arrives during an unmounted tab's first read", async () => {
    pendingInitialDocs.clear();
    let finish!: (result: files.ReadFileResponse) => void;
    vi.mocked(files.readFile).mockImplementationOnce(
      () => new Promise((resolve) => { finish = resolve; }),
    );
    const first = loadTabContentFromDisk(tab);
    const watch = handleChangedTabFromDisk(tab);
    expect(files.readFile).toHaveBeenCalledTimes(1);
    finish({ ...file, content: "stale", fingerprint: "before" });
    await Promise.all([first, watch]);
    expect(files.readFile).toHaveBeenCalledTimes(2);
    expect(getDocumentText(tab.id)).toBe("external");
    expect(useTabStore.getState().getActiveTab()?.diskFingerprint).toBe("after");
  });

  it("loads an unmounted tab even if the event matches its saved fingerprint", async () => {
    pendingInitialDocs.clear();
    vi.mocked(files.readFile).mockResolvedValue({ ...file, fingerprint: "before" });
    await handleChangedTabFromDisk(tab);
    expect(getDocumentText(tab.id)).toBe("external");
  });

  it("rechecks a change that arrived during an explicit discard", async () => {
    edit("draft");
    vi.mocked(files.readFile).mockResolvedValueOnce({ ...file, content: "earlier", fingerprint: "old" });
    const discard = reloadTabFromDisk(tab);
    const watch = handleChangedTabFromDisk(tab);
    await Promise.all([discard, watch]);
    expect(files.readFile).toHaveBeenCalledTimes(2);
    expect(getDocumentText(tab.id)).toBe("external");
  });

  it("ignores a late response for a closed tab", async () => {
    pendingInitialDocs.clear();
    const loading = loadTabContentFromDisk(tab);
    useTabStore.getState().closeTab(tab.id);
    expect(await loading).toBe(true);
    expect(getDocumentText(tab.id)).toBeUndefined();
  });

  it("uses only the newest watcher read, even if the first one resolves later", async () => {
    let resolveFirst!: (result: files.ReadFileResponse) => void;
    vi.mocked(files.readFile).mockImplementationOnce(
      () => new Promise((resolve) => { resolveFirst = resolve; }),
    );
    const old = handleChangedTabFromDisk(tab);
    await handleChangedTabFromDisk(tab);
    resolveFirst({ ...file, content: "outdated", fingerprint: "old" });
    await old;
    expect(getDocumentText(tab.id)).toBe("external");
    expect(useTabStore.getState().getActiveTab()?.diskFingerprint).toBe("after");
  });
});
