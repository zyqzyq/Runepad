import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef } from "react";
import { toast } from "sonner";
import { getT } from "@/i18n";
import {
  readDir,
  syncWatchedDirs,
  unwatchDir,
  type DirChangedEvent,
  type DirChangedKind,
} from "@/api/dirApi";
import { collectWatchTargets } from "@/lib/collectWatchTargets";
import { handleChangedTabFromDisk } from "@/lib/fileChangeDecision";
import { parentDir } from "@/lib/parentDir";
import { normalizePath, pathsMatch } from "@/lib/normalizePath";
import { useExplorerStore } from "@/stores/explorerStore";
import { useTabStore } from "@/stores/tabStore";

const DEBOUNCE_MS = 300;
const MAX_BATCH_MS = 1000;

interface PendingChange {
  path: string;
  kind: DirChangedKind;
}

function isReloadKind(kind: DirChangedKind): boolean {
  return kind === "modify" || kind === "create" || kind === "rename";
}

export function useDirWatcher(): void {
  const pendingChanges = useRef(new Map<string, PendingChange>());
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const syncWatches = async (): Promise<void> => {
    const targets = collectWatchTargets();
    try {
      if (targets.length === 0) {
        await unwatchDir();
      } else {
        await syncWatchedDirs(targets);
      }
    } catch (e) {
      toast.error(
        getT()("toast.fileWatchFailed", {
          message: e instanceof Error ? e.message : String(e),
        }),
      );
    }
  };

  useEffect(() => {
    void syncWatches();

    const unsubExplorer = useExplorerStore.subscribe((state, prev) => {
      if (state.rootPath !== prev.rootPath) {
        void syncWatches();
      }
    });

    const unsubTabs = useTabStore.subscribe((state, prev) => {
      if (state.tabs === prev.tabs) return;
      const prevPaths = prev.tabs
        .map((t) => t.filepath)
        .filter(Boolean)
        .join("\0");
      const nextPaths = state.tabs
        .map((t) => t.filepath)
        .filter(Boolean)
        .join("\0");
      if (prevPaths !== nextPaths) {
        void syncWatches();
      }
    });

    return () => {
      unsubExplorer();
      unsubTabs();
      void unwatchDir();
    };
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let active = true;
    let deadline: ReturnType<typeof setTimeout> | undefined;

    const reloadMatchingTabs = async (
      eventPath: string,
      kind: DirChangedKind,
    ): Promise<void> => {
      if (!isReloadKind(kind)) return;

      const tabs = useTabStore.getState().tabs;

      for (const tab of tabs) {
        if (!tab.filepath) continue;
        if (!pathsMatch(tab.filepath, eventPath)) continue;

        await handleChangedTabFromDisk(tab);
      }
    };

    const flush = async (): Promise<void> => {
      if (timerRef.current) clearTimeout(timerRef.current);
      clearTimeout(deadline);
      deadline = undefined;
      const changes = [...pendingChanges.current.values()];
      pendingChanges.current.clear();
      timerRef.current = null;

      const { rootPath, expandedPaths, childrenByPath, setChildren } =
        useExplorerStore.getState();

      const dirsToRefresh = new Set<string>();
      if (rootPath) {
        // Compare normalized paths but preserve the exact keys used by the
        // file tree, including cached folders that are currently collapsed.
        const directories = new Map<string, string>();
        for (const dir of [...Object.keys(childrenByPath), ...Object.keys(expandedPaths), rootPath]) {
          directories.set(normalizePath(dir), dir);
        }
        for (const { path, kind } of changes) {
          const key = normalizePath(path);
          const parent = directories.get(parentDir(key));
          const directory = directories.get(key);
          if (parent) dirsToRefresh.add(parent);
          if (directory && kind !== "remove") dirsToRefresh.add(directory);
        }
      }

      for (const dir of dirsToRefresh) {
        try {
          const entries = await readDir(dir);
          if (active && useExplorerStore.getState().rootPath === rootPath) setChildren(dir, entries);
        } catch {
          // Directory may have been removed
        }
      }

      for (const { path, kind } of changes) {
        if (!active) return;
        await reloadMatchingTabs(path, kind);
      }
    };

    const schedule = (payload: DirChangedEvent): void => {
      // The same update may be reported by both file and directory watches.
      if (!active) return;
      pendingChanges.current.set(normalizePath(payload.path), payload);
      if (timerRef.current) clearTimeout(timerRef.current);
      timerRef.current = setTimeout(() => {
        void flush();
      }, DEBOUNCE_MS);
      deadline ??= setTimeout(() => { void flush(); }, MAX_BATCH_MS);
    };

    const setupListener = async (): Promise<void> => {
      try {
        const dispose = await listen<DirChangedEvent>("dir-changed", (event) => {
          schedule(event.payload);
        });
        if (active) unlisten = dispose;
        else dispose();
      } catch (e) {
        if (active) toast.error(getT()("toast.fileWatchFailed", {
          message: e instanceof Error ? e.message : String(e),
        }));
      }
    };

    void setupListener();

    return () => {
      active = false;
      if (timerRef.current) clearTimeout(timerRef.current);
      clearTimeout(deadline);
      pendingChanges.current.clear();
      unlisten?.();
    };
  }, []);
}

/** Re-register watches after session restore adds tabs. */
export function syncFileWatchesNow(): void {
  const targets = collectWatchTargets();
  void (async () => {
    try {
      if (targets.length === 0) {
        await unwatchDir();
      } else {
        await syncWatchedDirs(targets);
      }
    } catch {
      // Caller may surface errors
    }
  })();
}
