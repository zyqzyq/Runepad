import { EditorState } from "@codemirror/state";
import { describe, expect, it, vi } from "vitest";
import { documentStats } from "@/lib/documentStats";

function stateFor(doc: string): EditorState {
  return EditorState.create({ doc, extensions: [documentStats] });
}

function check(state: EditorState): void {
  const text = state.doc.toString();
  expect(state.field(documentStats)).toEqual({
    words: text.match(/\S+/g)?.length ?? 0,
    utf8Bytes: new TextEncoder().encode(text).length,
  });
}

describe("incremental document statistics", () => {
  it("counts just the inserted spans and word boundaries across disjoint edits", () => {
    let state = stateFor("中文📝 hi\tZ\nA B\u3000C");
    check(state);
    state = state.update({ changes: [
      { from: 1, insert: " " }, { from: 4, to: 5 }, { from: 7, to: 10, insert: "🙂" },
    ] }).state;
    check(state);
    state = state.update({ changes: [{from: 0, to: 2}, {from: 2, to: 4, insert: " "}] }).state;
    check(state);
    state = state.update({ changes: {from: 0, to: state.doc.length} }).state;
    check(state);
  });

  it("matches the full-text reference after 500 deterministic Unicode edits", () => {
    let seed = 712;
    function pick(n: number): number {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      return seed % n;
    }
    let state = stateFor("混合 text 📝\n".repeat(250));
    const fragments = ["\t", "\r\n", "a", "", "一个", "📝", "\ufeff", "ab cd", "\u2028", "\u00a0"];
    for (let i = 0; i < 500; i++) {
      const from = pick(state.doc.length + 1);
      const to = Math.min(state.doc.length, from + pick(6));
      state = state.update({changes: {from, to, insert: fragments[pick(fragments.length)]}}).state;
      check(state);
    }
  });

  it("does not flatten or rescan 10 MiB for cursor movement and a single insertion", () => {
    const text = ("a b" + " ".repeat(60) + "\n").repeat(163840);
    const state = stateFor(text);
    const before = state.field(documentStats);
    expect(before.words).toBe(327680);
    const stringify = vi.spyOn(state.doc, "toString");
    const scan = vi.spyOn(state.doc, "iterRange");
    try {
      const moved = state.update({selection: {anchor: 2000000}}).state;
      expect(moved.field(documentStats)).toBe(before);
      expect(scan).not.toHaveBeenCalled();
      const edited = moved.update({changes: {from: 1, insert: " b"}}).state;
      expect(edited.field(documentStats).words).toBe(before.words + 1);
      expect(stringify).not.toHaveBeenCalled();
      for (const [from, to] of scan.mock.calls) {
        expect((to ?? state.doc.length) - from).toBeLessThanOrEqual(2);
      }
    } finally {
      stringify.mockRestore();
      scan.mockRestore();
    }
  });
});
