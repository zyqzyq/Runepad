// Runepad | Module: systemApi | Depends on: @tauri-apps/api

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

const OPEN_FILES_EVENT = "runepad://open-files";

export interface ElevatedLaunch {
  path: string;
  content: string;
  encoding: string;
  lineEnding: string;
  modifiedMs?: number;
  fingerprint?: string;
}

export async function getLaunchFiles(): Promise<string[]> {
  return await invoke<string[]>("get_launch_files");
}

export async function getElevatedLaunch(): Promise<ElevatedLaunch | null> {
  return await invoke<ElevatedLaunch | null>("get_elevated_launch");
}

export async function launchElevatedEditor(
  launch: ElevatedLaunch,
): Promise<void> {
  await invoke("launch_elevated_editor", {
    path: launch.path,
    content: launch.content,
    encoding: launch.encoding,
    lineEnding: launch.lineEnding,
    modifiedMs: launch.modifiedMs,
    fingerprint: launch.fingerprint,
  });
}

export async function listenOpenFiles(
  handler: (paths: string[]) => void,
): Promise<UnlistenFn> {
  return await listen<string[]>(OPEN_FILES_EVENT, (event) => {
    handler(event.payload);
  });
}
