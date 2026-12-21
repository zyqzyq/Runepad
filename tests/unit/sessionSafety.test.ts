import { cleanup, renderHook } from "@testing-library/react";
import { listen } from "@tauri-apps/api/event";
import type { EditorView } from "@codemirror/view";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "sonner";
import { readFile, type ReadFileResponse } from "@/api/fileApi";
import { getElevatedLaunch, getLaunchFiles } from "@/api/systemApi";
import { loadSession, loadSessionPreview, saveSession } from "@/api/sessionApi";
import { confirmCloseWithoutSession, finishWindowClose } from "@/api/windowApi";
import { useSessionRestore } from "@/hooks/useSessionRestore";
import { buildSessionSnapshot } from "@/lib/buildSessionSnapshot";
import {
  disposeTabEditor,
  documentEdited,
  editorInstances,
  getDocumentText,
} from "@/lib/editorInstances";
import { pendingInitialDocs } from "@/lib/pendingDocs";
import { reserveSavePath } from "@/lib/openFileInTab";
import { persistSessionSnapshot } from "@/lib/persistSession";
import { beginSave } from "@/lib/reloadTabFromDisk";
import { restoreSession } from "@/lib/restoreSession";
import { useTabStore } from "@/stores/tabStore";
import { useCloseTabStore } from "@/stores/closeTabStore";
import { useRuntimeStore } from "@/stores/runtimeStore";
import { useEditorStore } from "@/stores/editorStore";
import { useUiStore } from "@/stores/uiStore";
import type { SessionSnapshot, SessionTab } from "@/types/session";
import { makeTab, resetStores } from "../helpers/storeState";

vi.mock("sonner", () => ({ toast: { error: vi.fn() } }));
vi.mock("@/api/fileApi", () => ({ readFile: vi.fn(), getFileMetadata: vi.fn() }));
vi.mock("@/api/sessionApi", () => ({
  loadSession: vi.fn(), loadSessionPreview: vi.fn(), saveSession: vi.fn(),
}));
vi.mock("@/api/systemApi", () => ({
  getElevatedLaunch: vi.fn(), getLaunchFiles: vi.fn(), listenOpenFiles: vi.fn(async () => vi.fn()),
}));
vi.mock("@/api/windowApi", () => ({
  confirmCloseWithoutSession: vi.fn(), finishWindowClose: vi.fn(),
}));
vi.mock("@/hooks/useDirWatcher", () => ({ syncFileWatchesNow: vi.fn() }));

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => { resolve = r; });
  return { promise, resolve };
}

const file: SessionTab = {
  filename: "draft.txt", filepath: "C:/draft.txt", language: "plaintext",
  isDirty: true, isNew: false, encoding: "UTF-8", lineEnding: "LF",
  diskFingerprint: "original", byteLength: 100,
};

function snapshot(...tabs: SessionTab[]): SessionSnapshot {
  return { version: 2, tabs, activeIndex: 0, explorerRoot: null, expandedPaths: [], theme: "dark" };
}

function edit(text: string, id = "scratch"): void {
  pendingInitialDocs.set(id, text);
  if (!useTabStore.getState().tabs.find((t) => t.id === id)?.isDirty) {
    useTabStore.getState().markDirty(id, true);
  }
  documentEdited(id);
}

async function start(): Promise<void> {
  renderHook(() => useSessionRestore());
  await vi.advanceTimersByTimeAsync(0);
}

async function close(): Promise<void> {
  const callback = vi.mocked(listen).mock.calls.find(([name]) => name === "runepad://window-closing")![1];
  callback({ event: "runepad://window-closing", id: 0, payload: null });
  await vi.advanceTimersByTimeAsync(0);
}

beforeEach(() => {
  vi.useFakeTimers();
  resetStores([makeTab({ id: "scratch" })]);
  vi.mocked(getElevatedLaunch).mockResolvedValue(null);
  vi.mocked(getLaunchFiles).mockResolvedValue([]);
  vi.mocked(loadSession).mockResolvedValue(null);
  vi.mocked(loadSessionPreview).mockResolvedValue(null);
  vi.mocked(saveSession).mockResolvedValue(undefined);
  vi.mocked(finishWindowClose).mockResolvedValue(undefined);
  vi.mocked(confirmCloseWithoutSession).mockResolvedValue(false);
});

afterEach(() => {
  cleanup();
  for (const { id } of useTabStore.getState().tabs) disposeTabEditor(id);
  vi.useRealTimers();
});

describe("session safety", () => {
  it("isolates an administrator draft and confirms closing it without writing a session", async () => {
    const path = "C:/Windows/protected.txt";
    vi.mocked(getElevatedLaunch).mockResolvedValue({
      path, content: "draft", encoding: "UTF-8", lineEnding: "CRLF", fingerprint: "base",
    });
    await start();
    expect(useRuntimeStore.getState().elevatedTargetPath).toBe(path);
    expect(getLaunchFiles).not.toHaveBeenCalled();
    expect(loadSessionPreview).not.toHaveBeenCalled();
    expect(loadSession).not.toHaveBeenCalled();
    expect(buildSessionSnapshot().tabs).toMatchObject([
      { filepath: path, content: "draft", diskFingerprint: "base", isDirty: true },
    ]);
    const id = useTabStore.getState().activeId!;
    edit("new text", id);
    await vi.advanceTimersByTimeAsync(5500);
    await close();
    expect(useCloseTabStore.getState().pendingTabId).toBe(id);
    expect(finishWindowClose).not.toHaveBeenCalled();
    useTabStore.getState().markDirty(id, false);
    await close();
    expect(finishWindowClose).toHaveBeenCalledOnce();
    expect(saveSession).not.toHaveBeenCalled();
  });

  it("distinguishes a missing draft from an intentionally empty one", () => {
    expect(buildSessionSnapshot().tabs[0]?.content).toBe("");
    useTabStore.getState().markDirty("scratch", true);
    expect(() => buildSessionSnapshot()).toThrow();
    edit("");
    expect(buildSessionSnapshot().tabs[0]?.content).toBe("");
  });

  it("uses preview for layout only and keeps edits made before the full snapshot arrives", async () => {
    const full = deferred<SessionSnapshot>();
    vi.mocked(loadSessionPreview).mockResolvedValue(snapshot(file));
    vi.mocked(loadSession).mockReturnValue(full.promise);
    await start();
    expect(useUiStore.getState().theme).toBe("dark");
    expect(useTabStore.getState().activeId).toBe("scratch");
    edit("startup typing");
    await close();
    expect(finishWindowClose).not.toHaveBeenCalled();
    expect(saveSession).not.toHaveBeenCalled();
    full.resolve(snapshot({ ...file, content: "" }));
    await vi.advanceTimersByTimeAsync(510);
    expect(useTabStore.getState().activeId).toBe("scratch");
    expect(readFile).not.toHaveBeenCalled();
    expect(saveSession).toHaveBeenCalledTimes(1);
    expect(vi.mocked(saveSession).mock.calls[0]![0].tabs).toMatchObject([
      { content: "", isDirty: true, diskFingerprint: "original", byteLength: 100 },
      { content: "startup typing", isDirty: true },
    ]);
  });

  it("does not read clean files from preview or preload inactive tabs", async () => {
    const clean = { ...file, isDirty: false };
    const session = snapshot(clean, { ...clean, filepath: "C:/other.txt", filename: "other.txt" });
    vi.mocked(loadSessionPreview).mockResolvedValue(session);
    vi.mocked(loadSession).mockResolvedValue(session);
    vi.mocked(readFile).mockResolvedValue({
      content: "disk", encoding: "UTF-8", lineEnding: "LF", modifiedMs: 2,
    });
    await start();
    const tabs = useTabStore.getState().tabs;
    expect(readFile).toHaveBeenCalledTimes(1);
    expect(getDocumentText(tabs[0]!.id)).toBe("disk");
    expect(getDocumentText(tabs[1]!.id)).toBeUndefined();
    expect(buildSessionSnapshot().tabs[1]?.content).toBeUndefined();
  });

  it("retains legacy draft bodies even when their dirty flag defaults to false", async () => {
    const legacy = snapshot(
      { ...file, isDirty: false, content: "" },
      { ...file, isDirty: false, content: "old draft", filepath: null, isNew: true },
    );
    await restoreSession({ ...legacy, version: 1 });
    expect(readFile).not.toHaveBeenCalled();
    expect(buildSessionSnapshot().tabs).toMatchObject([
      { content: "", isDirty: true }, { content: "old draft", isDirty: true },
    ]);
  });

  it("checkpoints new work without waiting for a slow restored file or launch arguments", async () => {
    const launch = deferred<string[]>();
    const disk = deferred<ReadFileResponse>();
    vi.mocked(getLaunchFiles).mockReturnValue(launch.promise);
    vi.mocked(loadSession).mockResolvedValue(snapshot({ ...file, isDirty: false }));
    vi.mocked(readFile).mockReturnValue(disk.promise);
    await start();
    expect(readFile).toHaveBeenCalledTimes(1);
    edit("new work", useTabStore.getState().addNewTab());
    await vi.advanceTimersByTimeAsync(500);
    expect(vi.mocked(saveSession).mock.calls[0]![0].tabs[1]?.content).toBe("new work");
    await close();
    expect(finishWindowClose).toHaveBeenCalledOnce();
    launch.resolve([]);
    disk.resolve({ content: "slow", encoding: "UTF-8", lineEnding: "LF", modifiedMs: 2 });
    await vi.advanceTimersByTimeAsync(0);
  });

  it("preserves both drafts if the user has opened the same path during startup", async () => {
    useTabStore.getState().updateTab("scratch", { filepath: "c:/DRAFT.txt", isNew: false });
    edit("new work");
    await restoreSession(snapshot({ ...file, content: "recovered" }));
    expect(buildSessionSnapshot().tabs).toMatchObject([
      { content: "recovered", isDirty: true, filepath: null, isNew: true },
      { content: "new work", isDirty: true, filepath: "c:/DRAFT.txt" },
    ]);
  });

  it("keeps a recovered draft separate from an in-flight Save As destination", async () => {
    edit("saving");
    const release = reserveSavePath("c:/DRAFT.txt", "scratch");
    try {
      await restoreSession(snapshot({ ...file, content: "recovered" }));
      expect(buildSessionSnapshot().tabs[0]).toMatchObject({
        content: "recovered", isDirty: true, filepath: null, isNew: true,
      });
    } finally {
      release();
    }
  });

  it("preserves text entered while a launch file is loading", async () => {
    const fileRead = deferred<ReadFileResponse>();
    vi.mocked(getLaunchFiles).mockResolvedValue(["C:/launch.txt"]);
    vi.mocked(readFile).mockReturnValue(fileRead.promise);
    await start();
    edit("do not replace");
    await vi.advanceTimersByTimeAsync(500);
    expect(vi.mocked(saveSession).mock.calls[0]![0].tabs[0]?.content).toBe("do not replace");
    fileRead.resolve({ content: "opened", encoding: "UTF-8", lineEnding: "LF", modifiedMs: 1 });
    await vi.advanceTimersByTimeAsync(0);
    expect(useTabStore.getState().tabs.map((t) => getDocumentText(t.id))).toEqual(["do not replace", "opened"]);
  });

  it("protects the original session on recovery failure, including on close", async () => {
    vi.mocked(loadSession).mockRejectedValueOnce(new Error("invalid session"));
    await start();
    edit("new work");
    await vi.advanceTimersByTimeAsync(2500);
    await close();
    expect(saveSession).not.toHaveBeenCalled();
    expect(finishWindowClose).not.toHaveBeenCalled();
    useTabStore.getState().updateTab("scratch", {
      isDirty: false, isNew: false, filepath: "C:/saved.txt",
    });
    await close();
    expect(saveSession).not.toHaveBeenCalled();
    expect(finishWindowClose).toHaveBeenCalledOnce();
  });

  it("does not promote a draft with missing content to a valid blank snapshot", async () => {
    vi.mocked(loadSession).mockResolvedValue(snapshot(file));
    await start();
    expect(useTabStore.getState().activeId).toBe("scratch");
    await close();
    expect(saveSession).not.toHaveBeenCalled();
    expect(toast.error).toHaveBeenCalled();
  });

  it("ignores cursor metadata and observes repeated edits of an already dirty tab", async () => {
    await start();
    edit("one");
    await vi.advanceTimersByTimeAsync(500);
    useEditorStore.getState().setMeta({
      docId: "scratch", wordCount: 1, cursorPos: { line: 1, col: 2 },
    });
    await vi.advanceTimersByTimeAsync(2500);
    expect(saveSession).toHaveBeenCalledTimes(1);
    edit("two");
    await vi.advanceTimersByTimeAsync(500);
    expect(vi.mocked(saveSession).mock.calls[1]![0].tabs[0]?.content).toBe("two");
  });

  it("checkpoints continuous edits after five seconds, then saves trailing text", async () => {
    await start();
    for (let i = 0; i < 13; i++) {
      edit(String(i));
      await vi.advanceTimersByTimeAsync(400);
    }
    expect(vi.mocked(saveSession).mock.calls.map(([s]) => s.tabs[0]?.content)).toEqual(["12"]);
    edit("done");
    await vi.advanceTimersByTimeAsync(500);
    expect(vi.mocked(saveSession).mock.calls[1]![0].tabs[0]?.content).toBe("done");
  });

  it("delays the checkpoint until IME composition ends", async () => {
    await start();
    edit("draft");
    editorInstances.set("scratch", { composing: true } as EditorView);
    await vi.advanceTimersByTimeAsync(5200);
    editorInstances.delete("scratch");
    expect(saveSession).not.toHaveBeenCalled();
    edit("输入完成");
    await vi.advanceTimersByTimeAsync(500);
    expect(vi.mocked(saveSession).mock.calls[0]![0].tabs[0]?.content).toBe("输入完成");
  });

  it("rechecks IME when a queued write eventually starts", async () => {
    const disk = deferred<void>();
    vi.mocked(saveSession).mockReturnValueOnce(disk.promise);
    await start();
    edit("first");
    await vi.advanceTimersByTimeAsync(500);
    edit("queued");
    await vi.advanceTimersByTimeAsync(500);
    editorInstances.set("scratch", { composing: true } as EditorView);
    disk.resolve();
    await vi.advanceTimersByTimeAsync(500);
    editorInstances.delete("scratch");
    expect(saveSession).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(500);
    expect(vi.mocked(saveSession).mock.calls[1]![0].tabs[0]?.content).toBe("queued");
  });

  it("serializes concurrent saves and coalesces queued requests to the newest draft", async () => {
    const disk = deferred<void>();
    vi.mocked(saveSession).mockReturnValueOnce(disk.promise);
    edit("first");
    const first = persistSessionSnapshot();
    await vi.advanceTimersByTimeAsync(0);
    edit("intermediate");
    const next = persistSessionSnapshot();
    edit("latest");
    const final = persistSessionSnapshot({ includeWindowState: true });
    expect(saveSession).toHaveBeenCalledTimes(1);
    disk.resolve();
    await Promise.all([first, next, final]);
    expect(vi.mocked(saveSession).mock.calls.map(([s]) => s.tabs[0]?.content)).toEqual(["first", "latest"]);
  });

  it("does not close during file save or IME composition", async () => {
    await start();
    const finish = beginSave("scratch");
    await close();
    finish();
    editorInstances.set("scratch", { composing: true } as EditorView);
    await close();
    editorInstances.delete("scratch");
    expect(saveSession).not.toHaveBeenCalled();
    expect(finishWindowClose).not.toHaveBeenCalled();
  });

  it("requires confirmation to exit after a failed checkpoint with no unsaved work", async () => {
    await start();
    vi.mocked(saveSession).mockRejectedValue(new Error("session changed on disk"));
    await close();
    expect(confirmCloseWithoutSession).toHaveBeenCalledOnce();
    expect(finishWindowClose).not.toHaveBeenCalled();
    vi.mocked(confirmCloseWithoutSession).mockResolvedValueOnce(true);
    await close();
    expect(finishWindowClose).toHaveBeenCalledOnce();
  });

  it("rechecks edits made while confirming a close without a session", async () => {
    await start();
    const approval = deferred<boolean>();
    vi.mocked(saveSession).mockRejectedValueOnce(new Error("cannot save session"));
    vi.mocked(confirmCloseWithoutSession).mockReturnValueOnce(approval.promise);
    await close();
    edit("new work");
    approval.resolve(true);
    await vi.advanceTimersByTimeAsync(500);
    expect(finishWindowClose).not.toHaveBeenCalled();
    expect(vi.mocked(saveSession).mock.calls[1]![0].tabs[0]?.content).toBe("new work");
  });

  it("holds the window open if final persistence fails or the draft changes in flight", async () => {
    await start();
    edit("before");
    vi.mocked(saveSession).mockRejectedValueOnce(new Error("disk full"));
    await close();
    expect(confirmCloseWithoutSession).not.toHaveBeenCalled();
    expect(toast.error).toHaveBeenCalled();
    expect(finishWindowClose).not.toHaveBeenCalled();
    const disk = deferred<void>();
    vi.mocked(saveSession).mockReturnValueOnce(disk.promise);
    await close();
    edit("after");
    disk.resolve();
    await vi.advanceTimersByTimeAsync(0);
    expect(finishWindowClose).not.toHaveBeenCalled();
    expect(document.body.inert).toBeFalsy();
    await close();
    expect(vi.mocked(saveSession).mock.calls[2]![0].tabs[0]?.content).toBe("after");
    expect(finishWindowClose).toHaveBeenCalledOnce();
  });
});
