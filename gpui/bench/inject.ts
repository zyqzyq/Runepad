// Benchmark copy only. Requires a dedicated app identifier, isolated session
// storage and a test-only bench_report command. Never import in a normal build.
import type { EditorView } from "@codemirror/view";
import { invoke } from "@tauri-apps/api/core";
import { editorInstances } from "@/lib/editorInstances";
import { useTabStore } from "@/stores/tabStore";

const nextFrame = () => new Promise<void>((resolve) => {
  requestAnimationFrame(() => resolve());
});

function activeView(expected: string): EditorView | undefined {
  const { activeId, tabs } = useTabStore.getState();
  if (activeId !== expected) return;
  const tab = tabs.find((t) => t.id === expected);
  // EditorArea now mounts file-backed views only once their text is ready.
  // Attaching a view consumes (and releases) its pending input.
  if (!tab) return;
  const view = editorInstances.get(expected);
  return view?.dom.isConnected && view.state.readOnly === false ? view : undefined;
}

async function waitActive(id: string): Promise<EditorView> {
  const deadline = performance.now() + 15000;
  for (;;) {
    const view = activeView(id);
    if (view) return view;
    if (performance.now() > deadline) throw new Error("Active view unavailable");
    await nextFrame();
  }
}

async function run() {
  const restoredMs = performance.now();
  const { tabs, activeId } = useTabStore.getState();
  if (!activeId || !tabs.length || tabs.some((t) => t.isDirty)) {
    throw new Error("Expected an isolated clean session");
  }
  const view = await waitActive(activeId);
  const readyEpochMs = Date.now();
  const readyMs = performance.now();
  const chars = view.state.doc.length;
  const report = {
    restoredMs, readyEpochMs, readyMs, chars, tabs: tabs.length,
    focused: view.hasFocus,
    firstMs: null as number | null, firstEndEpochMs: null as number | null,
    editMs: [] as number[], editFrameMs: [] as number[],
    cursorMs: [] as number[], cursorFrameMs: [] as number[],
    scrollMs: [] as number[], scrollFrameMs: [] as number[],
    switchMs: [] as number[], switchFrameMs: [] as number[],
    scrollStart: 0, scrollEnd: 0, scrollHeight: 0, viewportHeight: 0,
    switchesNeedingExtraFrames: 0,
  };
  if (tabs.length > 1) {
    // Switching must not dirty any documents or time reloading a lost edit.
    const start = tabs.findIndex((t) => t.id === activeId);
    await nextFrame();
    for (let i = 1; i <= 20; i++) {
      const id = tabs[(start + i) % tabs.length]!.id;
      const t = performance.now();
      useTabStore.getState().setActiveTab(id);
      report.switchMs.push(performance.now() - t);
      await nextFrame();
      if (!activeView(id)) {
        report.switchesNeedingExtraFrames++;
        await waitActive(id);
      }
      report.switchFrameMs.push(performance.now() - t);
    }
    return report;
  }

  function insert(offset: number): void {
    view.dispatch({
      changes: {from: offset, insert: "x"},
      selection: {anchor: offset + 1},
      userEvent: "input.type",
    });
  }
  const first = performance.now();
  insert(0);
  report.firstMs = performance.now() - first;
  report.firstEndEpochMs = Date.now();
  if (view.state.doc.length !== chars + 1) throw new Error("First edit failed");
  await nextFrame();
  for (let i = 1; i <= 20; i++) {
    const t = performance.now();
    insert(i);
    report.editMs.push(performance.now() - t);
    await nextFrame();
    report.editFrameMs.push(performance.now() - t);
  }
  if (view.state.doc.length !== chars + 21 ||
      view.state.sliceDoc(0, 21) !== "x".repeat(21)) {
    throw new Error("Edits were not retained");
  }
  const edited = view.state.doc;
  for (let anchor = 20; anchor >= 1; anchor--) {
    const t = performance.now();
    view.dispatch({ selection: { anchor }, userEvent: "select" });
    report.cursorMs.push(performance.now() - t);
    await nextFrame();
    report.cursorFrameMs.push(performance.now() - t);
    if (view.state.doc !== edited || view.state.selection.main.head !== anchor) {
      throw new Error("Unexpected selection-only transaction result");
    }
  }
  const scroller = view.scrollDOM;
  report.scrollStart = scroller.scrollTop;
  report.scrollHeight = scroller.scrollHeight;
  report.viewportHeight = scroller.clientHeight;
  if (report.scrollHeight > report.viewportHeight && report.viewportHeight > 0) {
    for (let i = 0; i < 20; i++) {
      const t = performance.now();
      scroller.scrollTop += scroller.clientHeight;
      report.scrollMs.push(performance.now() - t);
      await nextFrame();
      report.scrollFrameMs.push(performance.now() - t);
    }
    report.scrollEnd = scroller.scrollTop;
  }
  return report;
}

window.addEventListener("runepad-ready", () => {
  void run().catch((e: unknown) => ({ error: String(e) }))
    .then((data) => invoke("bench_report", { json: JSON.stringify(data) }))
    .catch((e: unknown) => console.error("Benchmark reporting failed", e));
}, { once: true });
