// Runepad | Module: editorInstances | Depends on: CodeMirror types, pendingDocs

import type { EditorState } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { pendingInitialDocs } from "@/lib/pendingDocs";

// A document has exactly one owner: pending input, a live view, or a detached
// immutable state. Detached tabs keep history and selection without a DOM tree.
export const editorInstances = new Map<string, EditorView>();
interface DetachedDocument {
  state: EditorState;
  scroll: ReturnType<EditorView["scrollSnapshot"]>;
}
const detached = new Map<string, DetachedDocument>();
const replacements = new Map<string, (text: string) => void>();
const revisions = new Map<string, number>();
const changes = new Set<() => void>();

export function hasDocument(id: string): boolean {
  return editorInstances.has(id) || detached.has(id) || pendingInitialDocs.has(id);
}

export function getDocumentText(id: string): string | undefined {
  const state = editorInstances.get(id)?.state ?? detached.get(id)?.state;
  return state ? state.doc.toString() : pendingInitialDocs.get(id);
}

export function getDocumentRevision(id: string): number {
  return revisions.get(id) ?? 0;
}

export function isDocumentComposing(id: string): boolean {
  const view = editorInstances.get(id);
  return !!(view?.composing || view?.compositionStarted);
}

export function subscribeDocumentChanges(listener: () => void): () => void {
  changes.add(listener);
  return () => changes.delete(listener);
}

export function documentEdited(id: string): void {
  revisions.set(id, getDocumentRevision(id) + 1);
  for (const listener of changes) listener();
}

export function attachDocument(
  id: string,
  create: (saved: DetachedDocument | undefined, initial: string) => EditorView,
  replace: (text: string) => void,
): EditorView {
  const view = create(detached.get(id), pendingInitialDocs.get(id) ?? "");
  editorInstances.set(id, view);
  replacements.set(id, replace);
  detached.delete(id);
  pendingInitialDocs.delete(id);
  return view;
}

/** Use a new history on disk reload. Undo must not resurrect discarded edits. */
export function replaceDocument(id: string, text: string): void {
  const replace = replacements.get(id);
  if (replace) {
    replace(text);
  } else {
    detached.delete(id);
    pendingInitialDocs.set(id, text);
  }
  revisions.set(id, getDocumentRevision(id) + 1);
}

/** React cleanup can run after explicit disposal. Never resurrect a closed tab. */
export function detachDocument(id: string, view: EditorView): void {
  if (editorInstances.get(id) !== view) return;
  detached.set(id, { state: view.state, scroll: view.scrollSnapshot() });
  destroyEditorInstance(id);
}

function destroyEditorInstance(id: string): void {
  const view = editorInstances.get(id);
  editorInstances.delete(id);
  replacements.delete(id);
  view?.destroy();
}

export function disposeTabEditor(id: string): void {
  destroyEditorInstance(id);
  detached.delete(id);
  revisions.delete(id);
  pendingInitialDocs.delete(id);
}
