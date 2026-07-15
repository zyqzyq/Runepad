import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { writeFile } from "@/api/fileApi";
import { useFileActions } from "@/hooks/useFileActions";
import { editorInstances } from "@/lib/editorInstances";
import { usePermissionSaveStore } from "@/stores/permissionSaveStore";
import { makeTab, resetStores } from "../helpers/storeState";
import type { EditorView } from "@codemirror/view";

vi.mock("@/api/fileApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api/fileApi")>();
  return {
    ...actual,
    writeFile: vi.fn(),
  };
});

describe("useFileActions permission handling", () => {
  beforeEach(() => {
    resetStores([
      makeTab({
        id: "hosts-tab",
        filename: "hosts",
        filepath: "C:/Windows/System32/drivers/etc/hosts",
        isDirty: true,
        isNew: false,
      }),
    ]);
    editorInstances.set(
      "hosts-tab",
      {
        state: { doc: { toString: () => "127.0.0.1 localhost" } },
      } as unknown as EditorView,
    );
  });

  it("requests an administrator window only for structured permission errors", async () => {
    vi.mocked(writeFile).mockRejectedValue({
      code: "permission_denied",
      message: "Access is denied",
    });
    const { result } = renderHook(() => useFileActions());

    await act(async () => {
      await expect(result.current.saveTabById("hosts-tab")).resolves.toBe(
        false,
      );
    });

    expect(usePermissionSaveStore.getState().request).toEqual({
      tabId: "hosts-tab",
      path: "C:/Windows/System32/drivers/etc/hosts",
    });
  });
});
