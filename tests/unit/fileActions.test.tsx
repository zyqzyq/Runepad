import { cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "sonner";
import * as files from "@/api/fileApi";
import { isSaving, useFileActions } from "@/hooks/useFileActions";
import { useCloseTab } from "@/hooks/useCloseTab";
import { getT } from "@/i18n";
import * as editors from "@/lib/editorInstances";
import { handleChangedTabFromDisk } from "@/lib/fileChangeDecision";
import { openFileInTab } from "@/lib/openFileInTab";
import { pendingInitialDocs } from "@/lib/pendingDocs";
import { setEditorContent } from "@/lib/setEditorContent";
import { useCloseTabStore } from "@/stores/closeTabStore";
import { useFileChangeStore } from "@/stores/fileChangeStore";
import { useTabStore } from "@/stores/tabStore";
import { makeTab, resetStores } from "../helpers/storeState";

const path = "C:/work/notes.txt";
const copy = "C:/work/copy.txt";
const saved = { modifiedMs: 2, fingerprint: "new", byteLength: 5 };
const a = {
  ...makeTab({ id: "A", filename: "notes.txt", filepath: path, isNew: false,
    isDirty: true, diskModifiedMs: 1 }),
  diskFingerprint: "old",
};
const b = makeTab({ id: "B", filename: "other.txt", filepath: "C:/work/other.txt", isNew: false });
const state = useTabStore.getState;
const first = () => state().tabs.find((t) => t.id === a.id);

function delayedWrite() {
  let finish!: (value: files.WriteFileResponse) => void;
  vi.mocked(files.writeFile).mockImplementationOnce(
    () => new Promise((resolve) => { finish = resolve; }),
  );
  return () => finish(saved);
}

describe("saving a document", () => {
  beforeEach(() => {
    resetStores([a,b]);
    pendingInitialDocs.set(a.id, "draft");
    vi.spyOn(files, "writeFile").mockResolvedValue(saved);
    vi.spyOn(files, "saveDialog").mockResolvedValue(copy);
    vi.spyOn(files, "readFile").mockResolvedValue({
      ...saved, content: "draft", encoding: "UTF-8", lineEnding: "LF",
    });
  });

  afterEach(() => {
    cleanup();
    for (const tab of state().tabs) editors.disposeTabEditor(tab.id);
    expect(isSaving()).toBe(false);
  });

  it("saves background text and its exact version without switching tabs", async () => {
    state().setActiveTab(b.id);
    const { result } = renderHook(useFileActions);
    expect(await result.current.saveTabById(a.id)).toBe(true);
    expect(files.writeFile).toHaveBeenCalledWith(path, "draft", {
      encoding: "UTF-8", lineEnding: "LF", expectedFingerprint: "old", expectedModifiedMs: 1,
    });
    expect(first()).toMatchObject({
      diskModifiedMs: 2, diskFingerprint: "new", byteLength: 5, isDirty: false,
    });
    expect(state().activeId).toBe(b.id);
  });

  it("refuses missing content but saves an intentionally empty document", async () => {
    const { result } = renderHook(useFileActions);
    pendingInitialDocs.clear();
    expect(await result.current.saveTabById(a.id)).toBe(false);
    expect(files.writeFile).not.toHaveBeenCalled();
    pendingInitialDocs.set(a.id, "");
    expect(await result.current.saveTabById(a.id)).toBe(true);
    expect(files.writeFile).toHaveBeenCalledWith(path, "", expect.any(Object));
  });

  it("keeps a newer edit dirty and saves it against the newly committed fingerprint", async () => {
    const { result } = renderHook(useFileActions);
    const release = delayedWrite();
    const writing = result.current.saveTabById(a.id);
    expect(isSaving(a.id)).toBe(true);
    expect(await result.current.saveTabById(a.id)).toBe(false);
    setEditorContent(a.id, "newer");
    const echo = handleChangedTabFromDisk(a);
    release();
    expect(await writing).toBe(false);
    await echo;
    expect(first()).toMatchObject({ isDirty: true, diskFingerprint: "new" });
    expect(editors.getDocumentText(a.id)).toBe("newer");
    expect(useFileChangeStore.getState().pendingTabIds).toEqual([]);
    expect(await result.current.saveTabById(a.id)).toBe(true);
    expect(files.writeFile).toHaveBeenLastCalledWith(path, "newer",
      expect.objectContaining({ expectedFingerprint: "new" }));
  });

  it("does not apply a delayed external read over a completed save", async () => {
    state().markDirty(a.id, false);
    const { result } = renderHook(useFileActions);
    let finish!: (value: files.ReadFileResponse) => void;
    vi.mocked(files.readFile).mockImplementationOnce(
      () => new Promise((resolve) => { finish = resolve; }),
    );
    const stale = handleChangedTabFromDisk(a);
    expect(await result.current.saveTabById(a.id)).toBe(true);
    finish({ content: "old", fingerprint: "stale", encoding: "UTF-8", lineEnding: "LF", modifiedMs: 0 });
    await stale;
    expect(first()?.diskFingerprint).toBe("new");
    expect(editors.getDocumentText(a.id)).toBe("draft");
  });

  it("reports a Ctrl+S conflict, preserves the draft and permits retry", async () => {
    const { result } = renderHook(useFileActions);
    const report = vi.spyOn(toast, "error");
    vi.mocked(files.writeFile).mockRejectedValueOnce(new Error("conflict"));
    await result.current.saveFile();
    expect(report).toHaveBeenCalledWith(expect.stringContaining("conflict"), {
      description: getT()("toast.saveAsHint"),
    });
    expect(first()).toMatchObject({ isDirty: true, diskFingerprint: "old" });
    expect(editors.getDocumentText(a.id)).toBe("draft");
    expect(await result.current.saveTabById(a.id)).toBe(true);
  });

  it("requires a chooser for a legacy draft without disk version, and respects Cancel", async () => {
    state().updateTab(a.id, { diskFingerprint: undefined, diskModifiedMs: undefined });
    vi.mocked(files.saveDialog).mockResolvedValueOnce(null);
    const { result } = renderHook(useFileActions);
    expect(await result.current.saveTabById(a.id)).toBe(false);
    expect(files.writeFile).not.toHaveBeenCalled();
    expect(first()?.isDirty).toBe(true);
  });

  it("does not overwrite another open tab or a path being opened", async () => {
    const { result } = renderHook(useFileActions);
    vi.mocked(files.saveDialog).mockResolvedValueOnce("c:/WORK/other.txt");
    expect(await result.current.saveTabById(a.id, true)).toBe(false);
    const saving = result.current.saveTabById(a.id, true);
    const opening = openFileInTab(copy);
    expect(await saving).toBe(false);
    await opening;
    expect(files.writeFile).not.toHaveBeenCalled();
    expect(first()?.isDirty).toBe(true);
  });

  it("reserves the save-as target and carries no old fingerprint to that path", async () => {
    const { result } = renderHook(useFileActions);
    const release = delayedWrite();
    const saving = result.current.saveTabById(a.id, true);
    await waitFor(() => expect(files.writeFile).toHaveBeenCalled());
    expect(files.writeFile).toHaveBeenCalledWith(copy, "draft",
      expect.objectContaining({ expectedFingerprint: undefined, expectedModifiedMs: undefined }));
    await expect(openFileInTab("c:/work/copy.txt")).rejects.toThrow();
    release();
    expect(await saving).toBe(true);
    expect(first()?.filepath).toBe(copy);
    expect(state().tabs).toHaveLength(2);
  });

  it("reports oversized writes only after success", async () => {
    const { result } = renderHook(useFileActions);
    const warn = vi.spyOn(toast, "warning");
    vi.mocked(files.writeFile).mockResolvedValueOnce({ ...saved, byteLength: 10 * 1024 * 1024 + 1 });
    expect(await result.current.saveTabById(a.id)).toBe(true);
    expect(warn).toHaveBeenCalledOnce();
  });

  it("protects against close, discard and late callbacks while a save is pending", async () => {
    const { result } = renderHook(() => ({ ...useFileActions(), ...useCloseTab() }));
    result.current.requestCloseTab(a.id);
    const release = delayedWrite();
    const writing = result.current.saveTabById(a.id);
    result.current.forceCloseTab(a.id);
    expect(first()).toBeDefined();
    result.current.cancelCloseTabs();
    release();
    expect(await writing).toBe(true);
    result.current.forceCloseTab(a.id, true);
    expect(first()).toBeDefined();
    expect(useCloseTabStore.getState().pendingTabId).toBeNull();
  });

  it("refuses save and close during IME composition", async () => {
    vi.spyOn(editors, "isDocumentComposing").mockReturnValue(true);
    const { result } = renderHook(() => ({ ...useFileActions(), ...useCloseTab() }));
    expect(await result.current.saveTabById(a.id)).toBe(false);
    result.current.requestCloseTab(a.id);
    expect(useCloseTabStore.getState().pendingTabId).toBeNull();
    expect(files.writeFile).not.toHaveBeenCalled();
  });
});
