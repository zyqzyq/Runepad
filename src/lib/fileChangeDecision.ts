// Runepad | Module: fileChangeDecision | Depends on: reloadTabFromDisk, stores

import { pendingSave, reloadTabFromDisk } from "@/lib/reloadTabFromDisk";
import { useFileChangeStore } from "@/stores/fileChangeStore";
import { useTabStore } from "@/stores/tabStore";
import type { Tab } from "@/types/tab";

export async function handleChangedTabFromDisk(tab: Tab): Promise<void> {
  const save = pendingSave(tab.id);
  if (save) await save;
  const current = useTabStore.getState().tabs.find((t) => t.id === tab.id);
  if (!current || current.filepath !== tab.filepath) return;

  if (current.isDirty && !current.diskFingerprint) {
    useFileChangeStore.getState().enqueue(tab.id);
    return;
  }
  // Even an unmounted tab may already have an older activation read in flight.
  await reloadTabFromDisk(current, "watch");
}
