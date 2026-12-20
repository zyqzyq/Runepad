// Runepad | Module: persistSession | Depends on: sessionApi, buildSessionSnapshot

import { saveSession } from "@/api/sessionApi";
import { buildSessionSnapshot } from "@/lib/buildSessionSnapshot";
import { isDocumentComposing } from "@/lib/editorInstances";
import { isSaving } from "@/lib/reloadTabFromDisk";
import { readCurrentWindowState } from "@/lib/windowState";
import { useTabStore } from "@/stores/tabStore";

interface PersistSessionSnapshotOptions {
  includeWindowState?: boolean;
}

let tail = Promise.resolve();
let waiting: { includeWindowState: boolean; done: Promise<void> } | undefined;

export class SessionBusyError extends Error {}

export function isSessionBusy(): boolean {
  return isSaving() || useTabStore.getState().tabs.some((t) => isDocumentComposing(t.id));
}

/** At most one write in flight and one pending. Capture the latest text only
 * when the pending write starts, after the previous IPC has settled. */
export function persistSessionSnapshot(
  options: PersistSessionSnapshotOptions = {},
): Promise<void> {
  if (waiting) {
    waiting.includeWindowState ||= !!options.includeWindowState;
    return waiting.done;
  }
  const done = tail.then(async () => {
    const includeWindowState = waiting?.includeWindowState;
    waiting = undefined;
    const windowState = includeWindowState ? await readCurrentWindowState() : null;
    // Composition or a file save may have started behind the previous write.
    if (isSessionBusy()) throw new SessionBusyError();
    await saveSession(buildSessionSnapshot({ windowState }));
  });
  // Each caller observes its own failure. Later writes can still retry.
  tail = done.catch(() => undefined);
  waiting = { includeWindowState: !!options.includeWindowState, done };
  return done;
}
