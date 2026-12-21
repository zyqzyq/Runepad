// Runepad | Module: fileApi | Depends on: @tauri-apps/api, plugin-dialog

import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import type { LineEnding } from "@/types/tab";

export interface ReadFileResponse {
  content: string;
  encoding: string;
  lineEnding: LineEnding;
  modifiedMs: number;
  fingerprint?: string;
  byteLength?: number;
}

export interface WriteFileResponse {
  modifiedMs: number;
  fingerprint: string;
  byteLength: number;
}

export interface FileMetadataResponse {
  modifiedMs: number;
}

export interface FileCommandError {
  code: string;
  message: string;
}

export function isFilePermissionDenied(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  return (error as Partial<FileCommandError>).code === "permission_denied";
}

export async function readFile(path: string): Promise<ReadFileResponse> {
  const result = await invoke<ReadFileResponse>("read_file", { path });

  return {
    ...result,
    lineEnding: result.lineEnding === "CRLF" ? "CRLF" : "LF",
  };
}

export async function getFileMetadata(
  path: string,
): Promise<FileMetadataResponse> {
  return invoke<FileMetadataResponse>("get_file_metadata", { path });
}

export async function writeFile(
  path: string,
  content: string,
  options?: {
    encoding?: string;
    lineEnding?: LineEnding;
    expectedFingerprint?: string;
    expectedModifiedMs?: number;
  },
): Promise<WriteFileResponse> {
  return invoke<WriteFileResponse>("write_file", {
    path,
    content,
    encoding: options?.encoding ?? "UTF-8",
    lineEnding: options?.lineEnding,
    expectedFingerprint: options?.expectedFingerprint,
    expectedModifiedMs: options?.expectedModifiedMs,
  });
}

export async function openDialog(options?: {
  multiple?: boolean;
  filters?: Array<{ name: string; extensions: string[] }>;
}): Promise<string | string[] | null> {
  const selected = await open({
    multiple: options?.multiple ?? false,
    filters: options?.filters,
  });
  if (selected === null) return null;
  if (Array.isArray(selected)) return selected.map(String);
  return String(selected);
}

export async function openFolderDialog(): Promise<string | null> {
  const selected = await open({ directory: true, multiple: false });
  if (selected === null) return null;
  if (Array.isArray(selected)) return selected[0] ? String(selected[0]) : null;
  return String(selected);
}

export async function saveDialog(options?: {
  defaultPath?: string;
  filters?: Array<{ name: string; extensions: string[] }>;
}): Promise<string | null> {
  const selected = await save({
    defaultPath: options?.defaultPath,
    filters: options?.filters,
  });
  if (selected === null) return null;
  return String(selected);
}
