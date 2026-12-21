import { beforeEach, describe, expect, it, vi } from "vitest";
import { resetStores } from "../helpers/storeState";
import { useTabStore } from "@/stores/tabStore";

describe("tabStore", () => {
  beforeEach(() => {
    resetStores();
  });

  it("adds a new editable tab and makes it active", () => {
    const nextId = "00000000-0000-4000-8000-000000000001";
    vi.spyOn(crypto, "randomUUID").mockReturnValue(nextId);

    const id = useTabStore.getState().addNewTab();

    expect(id).toBe(nextId);
    const { tabs, activeId } = useTabStore.getState();
    expect(activeId).toBe(nextId);
    expect(tabs[tabs.length - 1]).toMatchObject({
      id: nextId,
      isDirty: false,
      isNew: true,
      language: "plaintext",
    });
  });

  it("marks and clears dirty state without storing document text", () => {
    useTabStore.getState().markDirty("tab-1");
    expect(useTabStore.getState().tabs[0]).toMatchObject({ isDirty: true });

    useTabStore.getState().markDirty("tab-1", false);
    expect(useTabStore.getState().tabs[0]).toMatchObject({ isDirty: false });
    expect("content" in useTabStore.getState().tabs[0]!).toBe(false);
  });

  it("keeps one fresh tab when closing the last tab", () => {
    const nextId = "00000000-0000-4000-8000-000000000002";
    vi.spyOn(crypto, "randomUUID").mockReturnValue(nextId);

    useTabStore.getState().closeTab("tab-1");

    expect(useTabStore.getState().tabs).toHaveLength(1);
    expect(useTabStore.getState().activeId).toBe(nextId);
    expect(useTabStore.getState().tabs[0]).toMatchObject({
      id: nextId,
      isNew: true,
    });
  });

  it("ignores stale closes and redundant dirty notifications", () => {
    const listener = vi.fn();
    const unsubscribe = useTabStore.subscribe(listener);
    const store = useTabStore.getState();
    try {
      store.closeTab("stale");
      store.setActiveTab("stale");
      store.markDirty("tab-1");
      store.markDirty("tab-1");
      expect(listener).toHaveBeenCalledTimes(1);
      expect(useTabStore.getState().activeId).toBe("tab-1");
    } finally {
      unsubscribe();
    }
  });
});
