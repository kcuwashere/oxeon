#!/usr/bin/env node
// Builds a platform-specific .vsix with `oxeon-lsp` bundled inside it.
//
//   node scripts/package.mjs                 # for this machine
//   node scripts/package.mjs --target x86_64-pc-windows-msvc
//   node scripts/package.mjs --universal     # no bundled server (uses PATH)
//
// Cross-compiling needs the matching Rust target and linker; CI should build
// each target on its native runner instead.

import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const extensionDir = join(dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = join(extensionDir, "..", "..");
const { version } = JSON.parse(readFileSync(join(extensionDir, "package.json"), "utf8"));

// Rust target triple -> VS Code platform target.
const TARGETS = {
  "x86_64-unknown-linux-gnu": "linux-x64",
  "aarch64-unknown-linux-gnu": "linux-arm64",
  "x86_64-pc-windows-msvc": "win32-x64",
  "aarch64-pc-windows-msvc": "win32-arm64",
  "x86_64-apple-darwin": "darwin-x64",
  "aarch64-apple-darwin": "darwin-arm64",
};

const args = process.argv.slice(2);
const run = (cmd, cmdArgs, cwd = extensionDir) => execFileSync(cmd, cmdArgs, { cwd, stdio: "inherit" });
// Run npm tools through Node itself: on Windows, `npx` and the scripts in
// node_modules/.bin are .cmd files, which can't be started without a shell.
const nodeTool = (entry, toolArgs) => run(process.execPath, [join(extensionDir, "node_modules", entry), ...toolArgs]);
const vsce = (extra) => nodeTool("@vscode/vsce/vsce", ["package", "--no-dependencies", ...extra]);

mkdirSync(join(extensionDir, "dist"), { recursive: true });
nodeTool("typescript/bin/tsc", ["--noEmit"]);

if (args.includes("--universal")) {
  rmSync(join(extensionDir, "server"), { recursive: true, force: true });
  vsce(["-o", `dist/oxeon-${version}.vsix`]);
  process.exit(0);
}

const hostTriple = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (.+)$/m)[1];
const targetIndex = args.indexOf("--target");
const triple = targetIndex >= 0 ? args[targetIndex + 1] : hostTriple;
const platform = TARGETS[triple];
if (!platform) {
  console.error(`Unsupported target ${triple}. Supported: ${Object.keys(TARGETS).join(", ")}`);
  process.exit(1);
}

run("cargo", ["build", "--release", "--locked", "-p", "oxeon-lsp", "--target", triple], repoRoot);

const exe = triple.includes("windows") ? "oxeon-lsp.exe" : "oxeon-lsp";
const serverDir = join(extensionDir, "server");
rmSync(serverDir, { recursive: true, force: true });
mkdirSync(serverDir);
copyFileSync(join(repoRoot, "target", triple, "release", exe), join(serverDir, exe));

try {
  vsce(["--target", platform, "-o", `dist/oxeon-${platform}-${version}.vsix`]);
} finally {
  rmSync(serverDir, { recursive: true, force: true });
}
