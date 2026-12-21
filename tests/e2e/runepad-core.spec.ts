import { expect, test, type Page } from "@playwright/test";

// An installed Chrome or Edge can be used instead of the bundled Chromium.
if (process.env.PLAYWRIGHT_CHANNEL) {
  test.use({ channel: process.env.PLAYWRIGHT_CHANNEL });
}

type IpcArgs = Record<string, unknown>;

declare global {
  interface Window {
    __runepadInvokes: Array<{ cmd: string; args: IpcArgs }>;
    __TAURI_INTERNALS__: {
      metadata: { currentWindow: { label: string } };
      invoke: (cmd: string, args?: IpcArgs) => Promise<unknown>;
      transformCallback: (callback: (payload: unknown) => void, once?: boolean) => number;
    };
    __TAURI_EVENT_PLUGIN_INTERNALS__: {
      unregisterListener: (event: string, id: number) => void;
    };
  }
}

async function installTauriMocks(page: Page): Promise<void> {
  await page.addInitScript(() => {
    window.localStorage.setItem(
      "runepad:settings",
      JSON.stringify({
        editorFontFamily: '"Cascadia Mono", Consolas, "Courier New", monospace',
        editorFontSize: 14,
        locale: "en-US",
      }),
    );
    window.__runepadInvokes = [];

    const callbacks = new Map<number, (payload: unknown) => void>();
    let nextCallbackId = 1;
    const invoke = async (cmd: string, args: IpcArgs = {}): Promise<unknown> => {
      window.__runepadInvokes.push({ cmd, args });
      if (cmd === "plugin:event|listen") return args.handler;
      if (cmd === "plugin:window|is_maximized") return false;
      if (cmd === "load_session" || cmd === "load_session_preview") return null;
      if (cmd === "get_launch_files") return [];
      if (cmd === "read_file") {
        const content = "console.log('from disk');";
        return {
          content,
          encoding: "UTF-8",
          lineEnding: "LF",
          modifiedMs: 100,
          fingerprint: "initial",
          byteLength: content.length,
        };
      }
      if (cmd === "write_file") {
        return {
          modifiedMs: 200,
          fingerprint: "saved",
          byteLength: new TextEncoder().encode(String(args.content)).length,
        };
      }
      if (cmd === "plugin:dialog|open") return "C:\\work\\sample.ts";
      if (cmd === "plugin:dialog|save") return "C:\\work\\saved.txt";
      return undefined;
    };

    window.__TAURI_INTERNALS__ = {
      metadata: { currentWindow: { label: "main" } },
      invoke,
      transformCallback: (callback, once = false) => {
        const id = nextCallbackId++;
        callbacks.set(id, (payload: unknown) => {
          callback(payload);
          if (once) callbacks.delete(id);
        });
        return id;
      },
    };
    window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
      unregisterListener: (_event, id) => { callbacks.delete(id); },
    };
  });
}

async function fileMenu(page: Page, action: RegExp): Promise<void> {
  await page.getByRole("button", { name: "File", exact: true }).click();
  await page.getByRole("button", { name: action }).click();
}

function lastArgs(page: Page, command: string): Promise<IpcArgs | undefined> {
  return page.evaluate((cmd) =>
    window.__runepadInvokes.slice().reverse().find((call) => call.cmd === cmd)?.args,
  command);
}

test.beforeEach(async ({ page }) => {
  await installTauriMocks(page);
  await page.goto("/");
  await expect(page.locator(".cm-content")).toBeVisible();
});

test("new file editing opens the unsaved close prompt", async ({ page }) => {
  await fileMenu(page, /^New file/);
  await expect(page.locator("[data-active-tab=true]")).toContainText("Untitled-");
  await page.locator(".cm-content").click();
  await page.keyboard.type("hello from e2e");
  await fileMenu(page, /^Close tab/);

  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("Unsaved changes");
  await dialog.getByRole("button", { name: "Don't save" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator("[data-tab-index]")).toHaveCount(1);
  expect(await lastArgs(page, "write_file")).toBeUndefined();
});

test("open once and save edits with the original disk version", async ({ page }) => {
  await fileMenu(page, /^Open file/);
  const editor = page.locator(".cm-content");
  await expect(editor).toHaveText("console.log('from disk');");
  await fileMenu(page, /^Open file/);
  await expect(page.locator("[data-tab-index]").filter({ hasText: "sample.ts" })).toHaveCount(1);

  await editor.click();
  await page.keyboard.press("Control+End");
  await page.keyboard.insertText(" // edited");
  await fileMenu(page, /^Save\b/);
  await expect.poll(() => lastArgs(page, "write_file")).toMatchObject({
    path: "C:\\work\\sample.ts",
    content: "console.log('from disk'); // edited",
    encoding: "UTF-8",
    lineEnding: "LF",
    expectedFingerprint: "initial",
    expectedModifiedMs: 100,
  });
  await expect(page.getByTitle("Unsaved changes", { exact: true })).toHaveCount(0);
});

test("switching tabs preserves both drafts, their snapshot and undo history", async ({ page }) => {
  const editor = page.locator(".cm-content");
  const tabs = page.locator("[data-tab-index]");
  await editor.click();
  await page.keyboard.insertText("草稿📝");
  await fileMenu(page, /^New file/);
  await editor.click();
  await page.keyboard.insertText("second draft");
  await expect.poll(() => lastArgs(page, "save_session")).toMatchObject({
    session: {
      activeIndex: 1,
      tabs: [
        { content: "草稿📝", isDirty: true },
        { content: "second draft", isDirty: true },
      ],
    },
  });

  await tabs.nth(0).click();
  await expect(editor).toHaveText("草稿📝");
  await expect(editor).toBeFocused();
  await page.keyboard.press("Control+z");
  await expect(editor).toHaveText("");
  await page.keyboard.press("Control+y");
  await expect(editor).toHaveText("草稿📝");
  await tabs.nth(1).click();
  await expect(editor).toHaveText("second draft");
});

test("saving a background tab closes only that draft", async ({ page }) => {
  const editor = page.locator(".cm-content");
  const tabs = page.locator("[data-tab-index]");
  await editor.click();
  await page.keyboard.insertText("非活动文档");
  await fileMenu(page, /^New file/);
  await editor.click();
  await page.keyboard.insertText("keep active");
  await tabs.nth(0).locator("[data-tab-close]").click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("'Untitled'");
  await dialog.getByRole("button", { name: "Save", exact: true }).click();

  await expect.poll(() => lastArgs(page, "write_file")).toMatchObject({
    path: "C:\\work\\saved.txt",
    content: "非活动文档",
  });
  await expect(dialog).toHaveCount(0);
  await expect(tabs).toHaveCount(1);
  await expect(editor).toHaveText("keep active");
  await expect(tabs.getByTitle("Unsaved changes")).toHaveCount(1);
});
