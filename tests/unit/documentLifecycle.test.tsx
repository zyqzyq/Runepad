import { StrictMode } from "react";
import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { undo, redo, undoDepth } from "@codemirror/commands";
import type { EditorView } from "@codemirror/view";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { EditorArea } from "@/components/editor/EditorArea";
import { buildSessionSnapshot } from "@/lib/buildSessionSnapshot";
import { loadLanguageExtension } from "@/lib/codemirrorLanguages";
import {
  disposeTabEditor,
  editorInstances,
  getDocumentRevision,
  getDocumentText,
  hasDocument,
  subscribeDocumentChanges,
} from "@/lib/editorInstances";
import { pendingInitialDocs } from "@/lib/pendingDocs";
import { setEditorContent } from "@/lib/setEditorContent";
import { useEditorStore } from "@/stores/editorStore";
import { useTabStore } from "@/stores/tabStore";
import { makeTab, resetStores } from "../helpers/storeState";

vi.mock("@/lib/codemirrorLanguages", () => ({ loadLanguageExtension: vi.fn(async () => null) }));

// jsdom has no layout engine. CodeMirror queries visible ranges on the next frame.
if (!Range.prototype.getClientRects) {
  Object.defineProperties(Range.prototype, {
    getClientRects: { configurable: true, value: () => [] },
    getBoundingClientRect: { configurable: true, value: () => new DOMRect() },
  });
}

function current(): EditorView {
  const id = useTabStore.getState().activeId!;
  const view = editorInstances.get(id);
  if (!view) throw new Error("Expected a mounted editor");
  return view;
}

async function mount(): Promise<void> {
  render(<StrictMode><EditorArea /></StrictMode>);
  await waitFor(() => expect(editorInstances.size).toBe(1));
}

function select(id: string): void {
  act(() => useTabStore.getState().setActiveTab(id));
}

describe("real CodeMirror document lifecycle", () => {
  beforeEach(() => {
    resetStores([makeTab({ id: "a" }), makeTab({ id: "b" })]);
  });
  afterEach(() => {
    cleanup();
    resetStores();
    vi.restoreAllMocks();
  });

  it("retains both drafts, selection and undo/redo in a single mounted view", async () => {
    await mount();
    act(() => current().dispatch({changes: {from: 0, insert: "草稿📝"}, selection: {anchor: 2}}));
    const a = current();
    const revision = getDocumentRevision("a");
    select("b");
    expect(editorInstances.has("a")).toBe(false);
    expect(a.dom.isConnected).toBe(false);
    act(() => current().dispatch({changes: {from: 0, insert: "another"}}));
    const snapshot = buildSessionSnapshot();
    expect(snapshot.tabs.map((t) => t.content)).toEqual(["草稿📝", "another"]);
    select("a");
    expect(current().state.selection.main.head).toBe(2);
    expect(getDocumentRevision("a")).toBe(revision);
    expect(undoDepth(current().state)).toBe(1);
    act(() => { expect(undo(current())).toBe(true); });
    expect(getDocumentText("a")).toBe("");
    select("b");
    expect(getDocumentText("b")).toBe("another");
    select("a");
    act(() => { expect(redo(current())).toBe(true); });
    expect(getDocumentText("a")).toBe("草稿📝");
    act(() => {
      disposeTabEditor("a");
      useTabStore.getState().closeTab("a");
    });
    expect(hasDocument("a")).toBe(false);
    expect(getDocumentRevision("a")).toBe(0);
    expect(editorInstances.size).toBe(1);
  });

  it("never falls back to the original disk content after deletion or save", async () => {
    resetStores([makeTab({id: "a", filepath: "C:/a.txt", isNew: false}), makeTab({id: "b"})]);
    pendingInitialDocs.set("a", "disk");
    await mount();
    expect(pendingInitialDocs.has("a")).toBe(false);
    act(() => current().dispatch({ changes: {from: 0, to: 4} }));
    select("b");
    expect(buildSessionSnapshot().tabs[0]?.content).toBe("");
    select("a");
    expect(current().state.doc.length).toBe(0);
    act(() => {
      current().dispatch({changes: {from: 0, insert: "saved"}});
      useTabStore.getState().markDirty("a", false);
    });
    select("b");
    select("a");
    expect(getDocumentText("a")).toBe("saved");
    expect(invoke).not.toHaveBeenCalledWith("read_file", expect.anything());
  });

  it("updates cursor metadata without dirtying or emitting text changes", async () => {
    pendingInitialDocs.set("a", "hello\nworld");
    await mount();
    const onText = vi.fn();
    const unsubscribe = subscribeDocumentChanges(onText);
    try {
      const revision = getDocumentRevision("a");
      act(() => current().dispatch({selection: {anchor: 8}}));
      expect(useEditorStore.getState().getMeta("a")).toMatchObject({
        wordCount: 2, cursorPos: {line: 2, col: 3},
      });
      expect(onText).not.toHaveBeenCalled();
      expect(getDocumentRevision("a")).toBe(revision);
      expect(useTabStore.getState().getActiveTab()?.isDirty).toBe(false);
      act(() => current().dispatch({changes: {from: 0, insert: "x "}}));
      expect(onText).toHaveBeenCalledTimes(1);
      expect(useEditorStore.getState().getMeta("a").wordCount).toBe(3);
    } finally {
      unsubscribe();
    }
  });

  it("resets the correct history on active and background disk reloads", async () => {
    await mount();
    act(() => current().dispatch({changes: {from: 0, insert: "local"}}));
    act(() => setEditorContent("a", "disk1"));
    expect(undoDepth(current().state)).toBe(0);
    select("b");
    setEditorContent("a", "disk2");
    select("a");
    expect(getDocumentText("a")).toBe("disk2");
    expect(undoDepth(current().state)).toBe(0);
  });

  it("keeps a failed clean read non-editable and retries without creating a blank draft", async () => {
    resetStores([makeTab({ id: "missing", isNew: false, filepath: "C:/lost.txt" })]);
    vi.mocked(invoke).mockRejectedValueOnce(new Error("unavailable")).mockResolvedValueOnce({
      content: "restored", modifiedMs: 87, lineEnding: "LF", encoding: "UTF-8",
    });
    const area = render(<StrictMode><EditorArea /></StrictMode>);
    const retry = await area.findByRole("button");
    expect(hasDocument("missing")).toBe(false);
    expect(editorInstances.size).toBe(0);
    fireEvent.click(retry);
    await waitFor(() => expect(getDocumentText("missing")).toBe("restored"));
    expect(useTabStore.getState().getActiveTab()?.isDirty).toBe(false);
  });

  it("never attaches syntax extensions to large inputs even on the first render", async () => {
    resetStores([makeTab({id: "a", language: "json"})]);
    pendingInitialDocs.set("a", "中文\n".repeat(160000));
    await mount();
    expect(useEditorStore.getState().getMeta("a").largeFile).toBe(true);
    expect(loadLanguageExtension).not.toHaveBeenCalled();
    act(() => current().dispatch({changes: {from: 2, to: current().state.doc.length}}));
    await waitFor(() => expect(loadLanguageExtension).toHaveBeenCalledWith("json"));
    expect(useEditorStore.getState().getMeta("a").largeFile).toBe(false);
  });
});
