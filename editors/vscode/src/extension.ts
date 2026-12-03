import * as vscode from "vscode";
import {
  LanguageClient,
  LanguageClientOptions,
  ServerOptions,
  State,
  TransportKind,
} from "vscode-languageclient/node";
import { findServer } from "./server";
import { StatusItem } from "./status";
import { SCHEME, SyntaxTreeProvider, showSyntaxTree } from "./syntaxTree";

let client: LanguageClient | undefined;
let output: vscode.LogOutputChannel | undefined;
let status: StatusItem | undefined;

/** Returned from `activate` so tests (and other extensions) can reach the client. */
export interface OxeonApi {
  client(): LanguageClient | undefined;
}

export async function activate(context: vscode.ExtensionContext): Promise<OxeonApi> {
  output = vscode.window.createOutputChannel("Oxeon Language Server", { log: true });
  status = new StatusItem();
  const syntaxTree = new SyntaxTreeProvider(() => client);

  context.subscriptions.push(
    output,
    status,
    syntaxTree,
    vscode.workspace.registerTextDocumentContentProvider(SCHEME, syntaxTree),
    vscode.commands.registerCommand("oxeon.restartServer", async () => {
      await stopClient();
      await startClient(context);
    }),
    vscode.commands.registerCommand("oxeon.showOutput", () => output?.show()),
    vscode.commands.registerCommand("oxeon.showSyntaxTree", showSyntaxTree),
    // The language server's "Run" and "Check" lenses above a package's
    // `main`: the CLI, in a terminal in the package's folder.
    vscode.commands.registerCommand("oxeon.run", (folder?: string) => runCli("run", folder)),
    vscode.commands.registerCommand("oxeon.check", (folder?: string) => runCli("check", folder)),
    // "Run test" above a `#[test]` and "Run tests" above a module of them:
    // `oxeon test` with the test's path, in its package.
    vscode.commands.registerCommand(
      "oxeon.test",
      (folder?: string, pkg?: string, filter?: string, exact?: boolean, ignored?: boolean) =>
        runCli("test", folder, testArgs(pkg, filter, exact, ignored)),
    ),
    vscode.window.onDidChangeActiveTextEditor(() => status?.updateVisibility()),
    vscode.workspace.onDidChangeConfiguration(async (event) => {
      if (event.affectsConfiguration("oxeon.server")) {
        await stopClient();
        await startClient(context);
      }
    }),
  );

  await startClient(context);
  return { client: () => client };
}

export async function deactivate(): Promise<void> {
  await stopClient();
}

async function startClient(context: vscode.ExtensionContext): Promise<void> {
  const config = vscode.workspace.getConfiguration("oxeon");
  const server = findServer(context);
  const extraEnv = config.get<Record<string, string>>("server.extraEnv") ?? {};
  output?.info(`Starting ${server.command} (from ${server.source})`);

  const run = {
    command: server.command,
    transport: TransportKind.stdio,
    options: { env: { ...process.env, ...extraEnv } },
  };
  const serverOptions: ServerOptions = { run, debug: run };
  const clientOptions: LanguageClientOptions = {
    // `.ox` files, and packages' settings (`Oxeon.toml`: problems,
    // completion and docs on hover).
    documentSelector: [{ language: "oxeon" }, { scheme: "file", pattern: "**/{Oxeon,oxeon}.toml" }],
    outputChannel: output,
  };

  const newClient = new LanguageClient("oxeon", "Oxeon Language Server", serverOptions, clientOptions);
  newClient.onDidChangeState((event) => {
    if (event.newState === State.Running) status?.update("running", `\`${server.command}\``);
    else if (event.newState === State.Starting) status?.update("starting");
    else status?.update("stopped");
  });

  client = newClient;
  try {
    await newClient.start();
  } catch (error) {
    client = undefined;
    const message = error instanceof Error ? error.message : String(error);
    output?.error(`Failed to start ${server.command}: ${message}`);
    status?.update("error", message);
    await reportStartFailure(server.command);
  }
}

async function reportStartFailure(command: string): Promise<void> {
  const choice = await vscode.window.showErrorMessage(
    `Oxeon: could not start the language server (\`${command}\`). ` +
      "Install it with `cargo install --git https://github.com/kcuwashere/oxeon oxeon-lsp`, " +
        "or set `oxeon.server.path`.",
    "Open Settings",
    "Show Output",
  );
  if (choice === "Open Settings") {
    await vscode.commands.executeCommand("workbench.action.openSettings", "oxeon.server.path");
  } else if (choice === "Show Output") {
    output?.show();
  }
}

async function stopClient(): Promise<void> {
  if (client) {
    const stopping = client;
    client = undefined;
    await stopping.stop();
  }
}

/** Runs `oxeon <command> <args>` in a terminal, in `folder` (a package's). */
function runCli(command: string, folder?: string, args: string[] = []): void {
  const cli = vscode.workspace.getConfiguration("oxeon").get<string>("cli.path") || "oxeon";
  const cwd = folder ?? vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
  const terminal = vscode.window.createTerminal({ name: `oxeon ${command}`, cwd });
  terminal.show();
  terminal.sendText([quoted(cli), command, ...args].join(" "));
}

/**
 * `oxeon test`'s arguments for a lens: the package, the test's path (only
 * names and `::`, so nothing a shell would read), `--exact` for one test,
 * and `--include-ignored` for an `#[ignore]`d one.
 */
export function testArgs(pkg?: string, filter?: string, exact?: boolean, ignored?: boolean): string[] {
  const safe = (s?: string) => s !== undefined && /^[A-Za-z0-9_:-]+$/.test(s);
  const args: string[] = [];
  if (safe(pkg)) {
    args.push("-p", pkg!);
  }
  if (safe(filter)) {
    args.push(filter!);
    if (exact) {
      args.push("--exact");
    }
  }
  if (ignored) {
    args.push("--include-ignored");
  }
  return args;
}

/** `path` quoted for a shell when it has spaces. */
function quoted(path: string): string {
  return /\s/.test(path) ? `"${path}"` : path;
}
