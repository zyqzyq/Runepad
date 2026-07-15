// Runepad | Module: api_index | Depends on: api modules

export {
  readFile,
  getFileMetadata,
  writeFile,
  openDialog,
  openFolderDialog,
  saveDialog,
} from "./fileApi";
export type {
  FileCommandError,
  FileMetadataResponse,
  ReadFileResponse,
} from "./fileApi";
export { readDir } from "./dirApi";
export {
  getElevatedLaunch,
  getLaunchFiles,
  launchElevatedEditor,
} from "./systemApi";
export type { ElevatedLaunch } from "./systemApi";
export {
  saveSession,
  loadSession,
  loadSessionPreview,
  clearSession,
} from "./sessionApi";
export type { SessionSnapshot, SessionTab } from "@/types/session";
export { syncWatchedDirs, unwatchDir } from "./dirApi";
export type { DirChangedEvent, WatchTarget } from "./dirApi";
