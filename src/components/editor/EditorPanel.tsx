import { history } from "@codemirror/commands";
import { foldGutter, foldKeymap, indentUnit } from "@codemirror/language";
import { search, searchKeymap } from "@codemirror/search";
import { Compartment, EditorState, Prec, type Extension } from "@codemirror/state";
import {
  drawSelection,
  EditorView,
  highlightActiveLine,
  keymap,
  lineNumbers,
} from "@codemirror/view";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  getCodemirrorTheme,
  getEditorFontTheme,
  getLanguagePresentationTheme,
} from "@/lib/codemirrorTheme";
import { getEditorSyntaxThemeExtension } from "@/lib/codemirrorSyntaxThemes";
import { loadLanguageExtension } from "@/lib/codemirrorLanguages";
import { documentStats } from "@/lib/documentStats";
import { LARGE_FILE_BYTES } from "@/types/editor";
import { editorKeymap } from "@/lib/editorKeymap";
import {
  closeFindPanelIfOpen,
  toggleFindPanel,
  toggleReplacePanel,
} from "@/lib/editorSearch";
import {
  attachDocument,
  detachDocument,
  documentEdited,
  editorInstances,
} from "@/lib/editorInstances";
import { startupMeasure } from "@/lib/startupPerf";
import { useEditorStore } from "@/stores/editorStore";
import { useTabStore } from "@/stores/tabStore";
import { useSettingsStore } from "@/stores/settingsStore";
import { useUiStore } from "@/stores/uiStore";

interface EditorPanelProps {
  docId: string;
  language: string;
  isActive: boolean;
}

// Compartments identify configuration slots inside each independent state.
// Their identity must survive a React remount.
const appearance = new Compartment();
const syntax = new Compartment();

function publishMeta(docId: string, state: EditorState): void {
  const pos = state.selection.main.head;
  const line = state.doc.lineAt(pos);
  const stats = state.field(documentStats);
  useEditorStore.getState().setMeta({
    docId,
    wordCount: stats.words,
    largeFile: stats.utf8Bytes >= LARGE_FILE_BYTES,
    cursorPos: { line: line.number, col: pos - line.from + 1 },
  });
}

function createState(docId: string, doc: string): EditorState {
  return EditorState.create({
    doc,
    extensions: [
      documentStats,
      lineNumbers(),
      drawSelection(),
      highlightActiveLine(),
      history(),
      search({ top: true }),
      indentUnit.of("    "),
      EditorState.tabSize.of(4),
      Prec.highest(keymap.of([
        { key: "Mod-f", run: toggleFindPanel, scope: "editor search-panel" },
        { key: "Mod-r", run: toggleReplacePanel, scope: "editor search-panel" },
        { key: "Escape", run: closeFindPanelIfOpen, scope: "editor search-panel" },
      ])),
      keymap.of([...editorKeymap, ...searchKeymap, ...foldKeymap]),
      appearance.of([]),
      syntax.of([]),
      EditorView.updateListener.of((update) => {
        if (update.docChanged) {
          useTabStore.getState().markDirty(docId, true);
          documentEdited(docId);
        }
        if (update.selectionSet || update.docChanged) {
          publishMeta(docId, update.state);
        }
      }),
    ],
  });
}

export function EditorPanel({
  docId,
  language,
  isActive,
}: EditorPanelProps): JSX.Element {
  const containerRef = useRef<HTMLDivElement>(null);
  const [reload, setReload] = useState(0);
  const resolvedTheme = useUiStore((s) => s.resolvedTheme);
  const editorFontFamily = useSettingsStore((s) => s.editorFontFamily);
  const editorFontSize = useSettingsStore((s) => s.editorFontSize);
  const editorSyntaxTheme = useSettingsStore((s) => s.editorSyntaxTheme);
  const largeText = useEditorStore((s) => s.metaByDocId[docId]?.largeFile);
  const largeOnDisk = useTabStore((s) =>
    (s.tabs.find((tab) => tab.id === docId)?.byteLength ?? 0) >= LARGE_FILE_BYTES,
  );
  const large = largeText || largeOnDisk;

  useLayoutEffect(() => {
    const parent = containerRef.current;
    if (!parent) return;
    const view = attachDocument(
      docId,
      (saved, initial) => new EditorView({
        parent,
        state: saved?.state ?? createState(docId, initial),
        scrollTo: saved?.scroll,
      }),
      (text) => {
        view.setState(createState(docId, text));
        publishMeta(docId, view.state);
        setReload((n) => n + 1);
      },
    );
    publishMeta(docId, view.state);
    if (isActive) {
      view.focus();
      startupMeasure("editor-mounted", "start");
    }
    return () => detachDocument(docId, view);
  }, [docId, isActive]);

  useLayoutEffect(() => {
    const view = editorInstances.get(docId);
    if (!view) return;
    view.dispatch({
      effects: appearance.reconfigure([
        getCodemirrorTheme(resolvedTheme),
        getEditorFontTheme(editorFontFamily, editorFontSize),
        getEditorSyntaxThemeExtension(editorSyntaxTheme),
      ]),
    });
  }, [docId, reload, resolvedTheme, editorFontFamily, editorFontSize, editorSyntaxTheme]);

  useEffect(() => {
    const view = editorInstances.get(docId);
    if (!view) return;
    // Check the freshly created state as well as the cached metadata: the
    // first effect can run before React sees the initial publishMeta call.
    if (large || view.state.field(documentStats).utf8Bytes >= LARGE_FILE_BYTES) {
      view.dispatch({ effects: syntax.reconfigure([]) });
      return;
    }
    let cancelled = false;
    void loadLanguageExtension(language).then((ext: Extension | null) => {
      if (cancelled || editorInstances.get(docId) !== view) return;
      view.dispatch({
        effects: syntax.reconfigure([
          foldGutter(),
          getLanguagePresentationTheme(language),
          ext ?? [],
        ]),
      });
    });
    return () => {
      cancelled = true;
    };
  }, [docId, language, large, reload]);

  return (
    <div
      ref={containerRef}
      className="h-full w-full overflow-hidden"
      style={{ display: isActive ? "block" : "none" }}
    />
  );
}
