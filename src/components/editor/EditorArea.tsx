import { lazy, Suspense, useEffect, useState } from "react";
import { useI18n } from "@/i18n";
import { FileChangeHost } from "@/components/layout/FileChangeHost";
import { hasDocument } from "@/lib/editorInstances";
import { loadTabContentFromDisk } from "@/lib/reloadTabFromDisk";
import { useFileChangeStore } from "@/stores/fileChangeStore";
import { useTabStore } from "@/stores/tabStore";

const EditorPanel = lazy(() =>
  import("@/components/editor/EditorPanel").then((module) => ({
    default: module.EditorPanel,
  })),
);

function EditorAreaFallback(): JSX.Element {
  return (
    <div className="flex h-full w-full bg-[var(--editor-background)] text-[13px] text-[var(--editor-foreground)]">
      <div className="h-full w-12 shrink-0 border-r border-border/30 bg-[var(--editor-gutter-bg)] px-2 py-2 text-right text-[12px] leading-5 text-[var(--editor-gutter-fg)]">
        1
      </div>
      <div className="min-w-0 flex-1 px-3 py-2 font-mono leading-5" />
    </div>
  );
}

export function EditorArea(): JSX.Element {
  const { t } = useI18n();
  const [failed, setFailed] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const tabs = useTabStore((s) => s.tabs);
  const activeId = useTabStore((s) => s.activeId);
  const pendingFileChangeCount = useFileChangeStore(
    (s) => s.pendingTabIds.length,
  );
  const activeTab = tabs.find((tab) => tab.id === activeId);

  const loading = Boolean(activeTab?.filepath && !hasDocument(activeTab.id));

  useEffect(() => {
    setFailed(null);
    if (!activeTab || !loading || activeTab.isDirty) return;
    let active = true;
    void loadTabContentFromDisk(activeTab).then((ok) => {
      if (active && !ok) setFailed(activeTab.id);
    });
    return () => { active = false; };
  }, [activeTab, loading, attempt]);

  return (
    <div
      data-editor-area
      className="relative min-h-0 flex-1 overflow-hidden bg-[var(--editor-background)]"
    >
      <Suspense fallback={<EditorAreaFallback />}>
        {activeTab && !loading ? (
          <EditorPanel
            key={activeTab.id}
            docId={activeTab.id}
            language={activeTab.language}
            isActive
          />
        ) : activeTab && failed === activeTab.id ? (
          <div role="alert" className="flex h-full flex-col items-center justify-center gap-3 text-sm">
            {t("editor.unavailable", { filename: activeTab.filename })}
            <button
              type="button"
              onClick={() => setAttempt((value) => value + 1)}
              className="rounded-md border px-3 py-1 hover:bg-accent"
            >
              {t("editor.retry")}
            </button>
          </div>
        ) : (
          <EditorAreaFallback />
        )}
      </Suspense>
      {pendingFileChangeCount > 0 && <FileChangeHost />}
    </div>
  );
}
