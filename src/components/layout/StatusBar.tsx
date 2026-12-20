import { useI18n } from "@/i18n";
import { LARGE_FILE_BYTES } from "@/types/editor";
import { useEditorStore } from "@/stores/editorStore";
import { useTabStore } from "@/stores/tabStore";

export function StatusBar(): JSX.Element {
  const { t } = useI18n();
  const activeId = useTabStore((s) => s.activeId);
  const activeTab = useTabStore((s) =>
    s.tabs.find((tab) => tab.id === s.activeId),
  );
  const meta = useEditorStore((s) =>
    activeId ? s.metaByDocId[activeId] : undefined,
  );

  const line = meta?.cursorPos.line ?? 1;
  const col = meta?.cursorPos.col ?? 1;
  const wordCount = meta?.wordCount ?? 0;
  const encoding = activeTab?.encoding ?? "UTF-8";
  const lineEnding = activeTab?.lineEnding ?? "LF";

  return (
    <footer className="flex h-[22px] shrink-0 items-center justify-between bg-background px-2 text-[12px] text-muted-foreground">
      <span className="tabular-nums tracking-tight">
        {t("status.lineCol", { line: String(line), col: String(col) })}
      </span>
      {(meta?.largeFile || (activeTab?.byteLength ?? 0) >= LARGE_FILE_BYTES) && (
        <span className="truncate px-2 text-amber-700 dark:text-amber-400">
          {t("status.largeFile")}
        </span>
      )}
      <span className="tabular-nums tracking-tight">
        {encoding} · {lineEnding} ·{" "}
        {t("status.words", { count: String(wordCount) })}
      </span>
    </footer>
  );
}
