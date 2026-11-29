import * as vscode from "vscode";
import {
  LanguageClient,
  LanguageClientOptions,
  ServerOptions,
  TransportKind,
} from "vscode-languageclient/node";

let client: LanguageClient | undefined;
let output: vscode.LogOutputChannel | undefined;

export async function activate(context: vscode.ExtensionContext): Promise<void> {
  output = vscode.window.createOutputChannel("Oxeon Language Server", { log: true });
  context.subscriptions.push(
    output,
    vscode.commands.registerCommand("oxeon.restartServer", async () => {
      await stopClient();
      await startClient();
    }),
    vscode.commands.registerCommand("oxeon.showOutput", () => output?.show()),
    vscode.workspace.onDidChangeConfiguration(async (event) => {
      if (event.affectsConfiguration("oxeon.server")) {
        await stopClient();
        await startClient();
      }
    }),
  );
  await startClient();
}

export async function deactivate(): Promise<void> {
  await stopClient();
}

function serverCommand(): string {
  const configured = vscode.workspace.getConfiguration("oxeon").get<string | null>("server.path");
  return configured && configured.trim() !== "" ? configured : "oxeon-lsp";
}

async function startClient(): Promise<void> {
  const config = vscode.workspace.getConfiguration("oxeon");
  const command = serverCommand();
  const extraEnv = config.get<Record<string, string>>("server.extraEnv") ?? {};

  const run = { command, transport: TransportKind.stdio, options: { env: { ...process.env, ...extraEnv } } };
  const serverOptions: ServerOptions = { run, debug: run };
  const clientOptions: LanguageClientOptions = {
    documentSelector: [{ language: "oxeon" }],
    outputChannel: output,
  };

  client = new LanguageClient("oxeon", "Oxeon Language Server", serverOptions, clientOptions);
  try {
    await client.start();
  } catch (error) {
    client = undefined;
    const message = error instanceof Error ? error.message : String(error);
    output?.error(`Failed to start ${command}: ${message}`);
    const choice = await vscode.window.showErrorMessage(
      `Oxeon: could not start the language server (\`${command}\`). ` +
        "Install it with `cargo install oxeon-lsp`, or set `oxeon.server.path`.",
      "Open Settings",
      "Show Output",
    );
    if (choice === "Open Settings") {
      await vscode.commands.executeCommand("workbench.action.openSettings", "oxeon.server.path");
    } else if (choice === "Show Output") {
      output?.show();
    }
  }
}

async function stopClient(): Promise<void> {
  if (client) {
    const stopping = client;
    client = undefined;
    await stopping.stop();
  }
}
