export const LARGE_FILE_BYTES = 1024 * 1024;

export interface EditorMeta {
  docId: string;
  wordCount: number;
  largeFile?: boolean;
  cursorPos: { line: number; col: number };
}
