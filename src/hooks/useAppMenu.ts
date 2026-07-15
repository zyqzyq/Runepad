import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef } from "react";
import { useExplorerActions } from "@/hooks/useExplorerActions";
import { useFileActions } from "@/hooks/useFileActions";
import { useUiStore } from "@/stores/uiStore";
import { useRuntimeStore } from "@/stores/runtimeStore";

type MenuFileActionId =
  | "file-new"
  | "file-open"
  | "file-recent"
  | "file-open-folder"
  | "file-close-folder"
  | "file-save"
  | "file-close";

function isMenuFileActionId(value: string): value is MenuFileActionId {
  return (
    value === "file-new" ||
    value === "file-open" ||
    value === "file-recent" ||
    value === "file-open-folder" ||
    value === "file-close-folder" ||
    value === "file-save" ||
    value === "file-close"
  );
}

/** Handles Tauri native menu clicks (see `src-tauri/src/menu.rs`). */
export function useAppMenu(): void {
  const actions = useFileActions();
  const explorer = useExplorerActions();
  const actionsRef = useRef(actions);
  const explorerRef = useRef(explorer);
  actionsRef.current = actions;
  explorerRef.current = explorer;

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    void listen<string>("menu-file-action", (event) => {
      const id = event.payload;
      if (!isMenuFileActionId(id)) return;

      const current = actionsRef.current;
      const explorerCurrent = explorerRef.current;
      const isElevated =
        useRuntimeStore.getState().elevatedTargetPath !== null;
      switch (id) {
        case "file-new":
          if (isElevated) break;
          current.newFile();
          break;
        case "file-open":
          if (isElevated) break;
          void current.openFile();
          break;
        case "file-recent":
          if (isElevated) break;
          useUiStore.getState().setRecentFilesOpen(true);
          break;
        case "file-open-folder":
          if (isElevated) break;
          void explorerCurrent.openFolder();
          break;
        case "file-close-folder":
          if (isElevated) break;
          explorerCurrent.closeFolder();
          break;
        case "file-save":
          void current.saveFile();
          break;
        case "file-close":
          current.closeActiveTab();
          break;
      }
    }).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlisten = fn;
      }
    });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);
}
