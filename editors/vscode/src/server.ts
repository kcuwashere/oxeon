import * as fs from "node:fs";
import * as path from "node:path";
import * as vscode from "vscode";

export type ServerSource = "setting" | "bundled" | "path";

export interface ServerLocation {
  command: string;
  source: ServerSource;
}

const EXECUTABLE = process.platform === "win32" ? "oxeon-lsp.exe" : "oxeon-lsp";

/**
 * Finds the language server, in order of preference:
 * 1. the `oxeon.server.path` setting,
 * 2. the binary bundled in platform-specific builds of the extension,
 * 3. `oxeon-lsp` on the `PATH`.
 */
export function findServer(context: vscode.ExtensionContext): ServerLocation {
  const configured = vscode.workspace.getConfiguration("oxeon").get<string | null>("server.path");
  if (configured && configured.trim() !== "") {
    return { command: resolveConfiguredPath(configured.trim()), source: "setting" };
  }

  const bundled = path.join(context.extensionPath, "server", EXECUTABLE);
  if (fs.existsSync(bundled)) {
    ensureExecutable(bundled);
    return { command: bundled, source: "bundled" };
  }

  return { command: EXECUTABLE, source: "path" };
}

/** Expands `~` and resolves relative paths against the first workspace folder. */
function resolveConfiguredPath(configured: string): string {
  if (configured === "~" || configured.startsWith("~/")) {
    const home = process.env.HOME ?? process.env.USERPROFILE ?? "";
    return path.join(home, configured.slice(1));
  }
  if (path.isAbsolute(configured) || !configured.includes(path.sep) && !configured.includes("/")) {
    return configured; // absolute, or a bare command name looked up on PATH
  }
  const folder = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
  return folder ? path.resolve(folder, configured) : configured;
}

/** Zip archives don't always keep the executable bit; restore it if needed. */
function ensureExecutable(file: string): void {
  if (process.platform === "win32") return;
  try {
    fs.accessSync(file, fs.constants.X_OK);
  } catch {
    try {
      fs.chmodSync(file, 0o755);
    } catch {
      // Starting the server will report a clear error if this didn't work.
    }
  }
}
