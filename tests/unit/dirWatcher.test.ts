import { cleanup, renderHook } from "@testing-library/react";
import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { readDir, type DirChangedEvent } from "@/api/dirApi";
import { useDirWatcher } from "@/hooks/useDirWatcher";
import { useExplorerStore } from "@/stores/explorerStore";
import { resetStores } from "../helpers/storeState";

vi.mock("@/api/dirApi", () => ({
  readDir: vi.fn(async () => []),
  syncWatchedDirs: vi.fn(async () => undefined),
  unwatchDir: vi.fn(async () => undefined),
}));

const root = "C:\\Work";
const nested = "\\\\?\\C:\\Work\\Source";

function change(path: string, kind: DirChangedEvent["kind"] = "create"): void {
  const callback = vi.mocked(listen).mock.calls.find(([name]) => name === "dir-changed")![1];
  callback({ event: "dir-changed", id: 1, payload: { path, kind } });
}

describe("directory watch batches", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    resetStores();
    useExplorerStore.getState().restoreExplorer(root, [nested]);
    renderHook(useDirWatcher);
  });
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
  });

  it("updates original tree keys and coalesces equivalent Windows paths", async () => {
    change("c:/work/new.txt");
    change("\\\\?\\C:\\Work\\New.txt", "modify");
    change("C:/WORK/source/file.txt");
    change("C:/Work/build/other.txt");
    await vi.advanceTimersByTimeAsync(300);
    expect(readDir).toHaveBeenCalledTimes(2);
    expect(readDir).toHaveBeenCalledWith(root);
    expect(readDir).toHaveBeenCalledWith(nested);
    expect(useExplorerStore.getState().childrenByPath).toEqual({ [root]: [], [nested]: [] });
  });

  it("refreshes the parent when an expanded directory disappears", async () => {
    change(nested, "remove");
    await vi.advanceTimersByTimeAsync(300);
    expect(readDir).toHaveBeenCalledOnce();
    expect(readDir).toHaveBeenCalledWith(root);
  });

  it("flushes continuous events within one second and clears both timers", async () => {
    for (let i = 0; i < 5; i++) {
      change("c:/work/build.log", "modify");
      await vi.advanceTimersByTimeAsync(200);
    }
    expect(readDir).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(1000);
    expect(readDir).toHaveBeenCalledOnce();
  });
});
