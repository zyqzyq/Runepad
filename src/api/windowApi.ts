// Runepad | Module: windowApi | Depends on: @tauri-apps/api, plugin-dialog

import { invoke } from "@tauri-apps/api/core";
import { ask } from "@tauri-apps/plugin-dialog";

export function confirmCloseWithoutSession(message: string): Promise<boolean> {
  return ask(message, { kind: "warning" });
}

export async function finishWindowClose(): Promise<void> {
  await invoke("finish_window_close");
}
