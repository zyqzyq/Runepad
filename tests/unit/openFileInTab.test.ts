import { beforeEach, describe, expect, it, vi } from "vitest";
import { readFile } from "@/api/fileApi";
import { resetStores, makeTab } from "../helpers/storeState";
import { pendingInitialDocs } from "@/lib/pendingDocs";
import { openFileInTab } from "@/lib/openFileInTab";
import { useFileChangeStore } from "@/stores/fileChangeStore";
import { useRecentFilesStore } from "@/stores/recentFilesStore";
import { useTabStore } from "@/stores/tabStore";

vi.mock("@/api/fileApi", () => ({
  readFile: vi.fn(async () => ({
    content: "hello",
    encoding: "UTF-8",
    lineEnding: "LF",
    modifiedMs: 10,
    fingerprint: "first",
    byteLength: 5,
  })),
}));

vi.mock("@/hooks/useDirWatcher", () => ({
  syncFileWatchesNow: vi.fn(),
}));

describe("openFileInTab", () => {
  beforeEach(() => {
    resetStores([
      makeTab({
        id: "existing",
        filename: "a.txt",
        filepath: "C:/work/a.txt",
        isNew: false,
      }),
    ]);
  });

  it("activates an already-open path instead of duplicating it", async () => {
    useTabStore.getState().addTabFromFile({
      id: "other",
      filepath: "C:/work/other.txt",
      filename: "other.txt",
      encoding: "UTF-8",
      lineEnding: "LF",
      language: "plaintext",
    });

    await openFileInTab("c:/WORK/a.txt");

    expect(useTabStore.getState().activeId).toBe("existing");
    expect(useTabStore.getState().tabs).toHaveLength(2);
  });

  it("prompts for an already-open dirty file only if disk bytes changed", async () => {
    useTabStore.getState().updateTab("existing", { isDirty: true, diskFingerprint: "first" });
    pendingInitialDocs.set("existing", "draft");
    await openFileInTab("c:/WORK/a.txt");
    expect(useFileChangeStore.getState().pendingTabIds).toEqual([]);
    expect(pendingInitialDocs.get("existing")).toBe("draft");

    vi.mocked(readFile).mockResolvedValueOnce({
      content: "changed", encoding: "UTF-8", lineEnding: "LF", modifiedMs: 11,
      fingerprint: "second", byteLength: 7,
    });
    await openFileInTab("c:/WORK/a.txt");

    expect(useTabStore.getState().activeId).toBe("existing");
    expect(useFileChangeStore.getState().pendingTabIds).toEqual(["existing"]);
    expect(pendingInitialDocs.get("existing")).toBe("draft");
  });

  it("does not infer a disk conflict from reopening a legacy draft", async () => {
    useTabStore.getState().markDirty("existing", true);
    await openFileInTab("c:/WORK/a.txt");
    expect(useFileChangeStore.getState().pendingTabIds).toEqual([]);
  });

  it("opens a new file with pending content and recent file entry", async () => {
    const id = crypto.randomUUID();
    vi.spyOn(crypto, "randomUUID").mockReturnValue(id);

    await openFileInTab("C:/work/app.ts");

    expect(useTabStore.getState().activeId).toBe(id);
    expect(useTabStore.getState().getActiveTab()).toMatchObject({
      filepath: "C:/work/app.ts",
      filename: "app.ts",
      language: "javascript",
      isDirty: false,
      diskModifiedMs: 10,
      diskFingerprint: "first",
      byteLength: 5,
    });
    expect(pendingInitialDocs.get(id)).toBe("hello");
    expect(useRecentFilesStore.getState().paths).toEqual(["C:/work/app.ts"]);
  });

  it("coalesces overlapping opens and releases failed reservations", async () => {
    const path = "C:/work/another.txt";
    vi.mocked(readFile).mockRejectedValueOnce(new Error("temporary"));
    await expect(openFileInTab(path)).rejects.toThrow("temporary");
    await Promise.all([openFileInTab(path), openFileInTab("c:/WORK/another.txt")]);
    expect(readFile).toHaveBeenCalledTimes(2);
    expect(useTabStore.getState().tabs).toHaveLength(2);
  });

  it("rechecks tabs created by session restore while reading", async () => {
    const opening = openFileInTab("C:/work/shared.txt");
    const restored = makeTab({ filepath: "c:/work/shared.txt", isNew: false, isDirty: true });
    useTabStore.getState().replaceTabs([restored], restored.id);
    await opening;
    expect(useTabStore.getState().tabs).toEqual([restored]);
    expect(pendingInitialDocs.has(restored.id)).toBe(false);
  });
});
