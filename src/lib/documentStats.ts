// Runepad | Module: documentStats | Depends on: @codemirror/state

import { StateField, type Text } from "@codemirror/state";

interface Stats {
  words: number;
  utf8Bytes: number;
}

function isSpace(code: number): boolean {
  return code < 128
    ? code === 32 || (code >= 9 && code <= 13)
    : /\s/.test(String.fromCharCode(code));
}

// A word starts at a non-space preceded by whitespace or the start of text.
// Both that predicate and the UTF-8 cost of a low surrogate depend only on
// the current and preceding UTF-16 units. Include the first unit *after*
// each changed range on both sides, even for zero-length insertions/deletions.
function measure(doc: Text, from: number, to: number): Stats {
  let previous = from ? doc.sliceString(from - 1, from).charCodeAt(0) : 32;
  let space = isSpace(previous);
  let words = 0;
  let utf8Bytes = 0;
  const cursor = doc.iterRange(from, Math.min(doc.length, to + 1));
  while (!cursor.next().done) {
    const chunk = cursor.value;
    for (let i = 0; i < chunk.length; i++) {
      const code = chunk.charCodeAt(i);
      const nextSpace = isSpace(code);
      if (space && !nextSpace) words++;
      space = nextSpace;
      if (code < 128) utf8Bytes++;
      else if (code < 2048) utf8Bytes += 2;
      else if (
        code >= 0xdc00 && code <= 0xdfff &&
        previous >= 0xd800 && previous <= 0xdbff
      ) utf8Bytes++; // The high surrogate already counted for three.
      else utf8Bytes += 3;
      previous = code;
    }
  }
  return { words, utf8Bytes };
}

export const documentStats = StateField.define<Stats>({
  create: (state) => measure(state.doc, 0, state.doc.length),
  update(stats, tr) {
    if (!tr.docChanged) return stats;
    let { words, utf8Bytes } = stats;
    // CodeMirror merges adjacent edits when individual=false (the default).
    tr.changes.iterChangedRanges((fromA, toA, fromB, toB) => {
      const before = measure(tr.startState.doc, fromA, toA);
      const after = measure(tr.newDoc, fromB, toB);
      words += after.words - before.words;
      utf8Bytes += after.utf8Bytes - before.utf8Bytes;
    });
    return { words, utf8Bytes };
  },
});
