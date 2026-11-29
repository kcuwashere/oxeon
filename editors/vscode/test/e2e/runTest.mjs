// Runs the end-to-end suite inside a real VS Code instance.
//
//   npm run test:e2e
//
// Downloads VS Code into .vscode-test on first run. Needs a display: on a
// desktop a window opens briefly; in CI run it under `xvfb-run -a`.
// The tests use the debug build of oxeon-lsp from this repository.

import { execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { runTests } from "@vscode/test-electron";

const extensionDir = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const repoRoot = join(extensionDir, "..", "..");

execFileSync("cargo", ["build", "-p", "oxeon-lsp"], { cwd: repoRoot, stdio: "inherit" });
const server = join(repoRoot, "target", "debug", process.platform === "win32" ? "oxeon-lsp.exe" : "oxeon-lsp");

// A throwaway workspace whose settings point the extension at that server.
const workspace = mkdtempSync(join(tmpdir(), "oxeon-e2e-"));
mkdirSync(join(workspace, ".vscode"));
writeFileSync(join(workspace, ".vscode", "settings.json"), JSON.stringify({ "oxeon.server.path": server }, null, 2));
writeFileSync(join(workspace, "good.ox"), "struct Health(f32);\n\nfn regen(mut q: Query<&mut Health>) {\n    for mut hp in &mut q {\n        hp.0 += 1.0;\n    }\n}\n");
writeFileSync(join(workspace, "broken.ox"), "fn main() {\n    let x = \n}\n");

await runTests({
  extensionDevelopmentPath: extensionDir,
  extensionTestsPath: join(extensionDir, "test", "e2e", "suite", "index.cjs"),
  launchArgs: [workspace, "--disable-extensions", "--skip-welcome", "--skip-release-notes"],
});
