import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { saveDialog, writeFile } from "@/api/fileApi";
import { launchElevatedEditor } from "@/api/systemApi";
import { useCloseTab } from "@/hooks/useCloseTab";
import { useFileActions } from "@/hooks/useFileActions";
import { getDocumentText } from "@/lib/editorInstances";
import { setEditorContent } from "@/lib/setEditorContent";
import { usePermissionSaveStore } from "@/stores/permissionSaveStore";
import { useRuntimeStore } from "@/stores/runtimeStore";
import { useTabStore } from "@/stores/tabStore";
import { makeTab, resetStores } from "../helpers/storeState";

vi.mock("@/api/systemApi", () => ({ launchElevatedEditor: vi.fn() }));

vi.mock("@/api/fileApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api/fileApi")>();
  return {
    ...actual,
    saveDialog: vi.fn(),
    writeFile: vi.fn(),
  };
});

describe("useFileActions permission handling", () => {
  const path = "C:/Windows/System32/drivers/etc/hosts";
  beforeEach(() => {
    resetStores([
      makeTab({
        id: "hosts-tab",
        filename: "hosts",
        filepath: path,
        isDirty: true,
        isNew: false,
        diskModifiedMs: 123,
        diskFingerprint: "original",
      }),
    ]);
    setEditorContent("hosts-tab", "127.0.0.1 localhost");
    vi.mocked(launchElevatedEditor).mockResolvedValue(undefined);
    vi.mocked(writeFile).mockRejectedValue({ code: "permission_denied", message: "Access is denied" });
  });

  it("requests an administrator window only for structured permission errors", async () => {
    const { result } = renderHook(() => useFileActions());

    await act(async () => {
      await expect(result.current.saveTabById("hosts-tab")).resolves.toBe(
        false,
      );
    });

    expect(usePermissionSaveStore.getState().request).toEqual({
      tabId: "hosts-tab",
      path,
    });
  });

  it("transfers a background draft and releases the original tab after confirmation", async () => {
    const next = useTabStore.getState().addNewTab();
    const { result } = renderHook(() => ({ ...useFileActions(), ...useCloseTab() }));
    expect(await result.current.saveTabById("hosts-tab")).toBe(false);
    expect(await result.current.reopenTabAsAdministrator("hosts-tab", path)).toBe(true);
    expect(launchElevatedEditor).toHaveBeenCalledWith({
      path, content: "127.0.0.1 localhost", encoding: "UTF-8", lineEnding: "LF",
      modifiedMs: 123, fingerprint: "original",
    });
    result.current.closeTransferredTab("hosts-tab");
    expect(useTabStore.getState().tabs.map((tab) => tab.id)).toEqual([next]);
    expect(getDocumentText("hosts-tab")).toBeUndefined();
  });

  it("keeps edits made while UAC was pending", async () => {
    const { result } = renderHook(useFileActions);
    const opening = result.current.reopenTabAsAdministrator("hosts-tab", path);
    setEditorContent("hosts-tab", "newer");
    expect(await opening).toBe(false);
    expect(getDocumentText("hosts-tab")).toBe("newer");
    expect(useTabStore.getState().getActiveTab()?.isDirty).toBe(true);
  });

  it("does not offer Save As or request UAC again in the isolated editor", async () => {
    useRuntimeStore.getState().setElevatedTargetPath(path);
    const { result } = renderHook(useFileActions);
    result.current.newFile();
    await result.current.saveAsFile();
    expect(saveDialog).not.toHaveBeenCalled();
    expect(writeFile).not.toHaveBeenCalled();
    await result.current.saveFile();
    expect(writeFile).toHaveBeenCalledWith(path, "127.0.0.1 localhost",
      expect.objectContaining({ expectedFingerprint: "original" }));
    expect(usePermissionSaveStore.getState().request).toBeNull();
    expect(useTabStore.getState().tabs).toHaveLength(1);
  });
});
