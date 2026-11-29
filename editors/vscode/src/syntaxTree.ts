import * as vscode from "vscode";
import type { LanguageClient } from "vscode-languageclient/node";

export const SCHEME = "oxeon-syntax-tree";

/**
 * Read-only virtual documents showing the parsed syntax tree of an Oxeon
 * file. The view refreshes as the source file is edited.
 */
export class SyntaxTreeProvider implements vscode.TextDocumentContentProvider, vscode.Disposable {
  private readonly changed = new vscode.EventEmitter<vscode.Uri>();
  readonly onDidChange = this.changed.event;
  private readonly subscriptions: vscode.Disposable[] = [];
  private timer: NodeJS.Timeout | undefined;

  constructor(private readonly getClient: () => LanguageClient | undefined) {
    this.subscriptions.push(
      this.changed,
      vscode.workspace.onDidChangeTextDocument((event) => {
        if (event.document.languageId !== "oxeon") return;
        const tree = treeUri(event.document.uri);
        const isOpen = vscode.workspace.textDocuments.some((doc) => doc.uri.toString() === tree.toString());
        if (!isOpen) return;
        clearTimeout(this.timer);
        this.timer = setTimeout(() => this.changed.fire(tree), 250);
      }),
    );
  }

  async provideTextDocumentContent(uri: vscode.Uri): Promise<string> {
    const client = this.getClient();
    if (!client || !client.isRunning()) {
      return "// The Oxeon language server is not running.";
    }
    const tree = await client.sendRequest<string | null>("oxeon/syntaxTree", {
      textDocument: { uri: uri.query },
    });
    return tree ?? "// The source file is not open in the language server.";
  }

  dispose(): void {
    clearTimeout(this.timer);
    for (const subscription of this.subscriptions) subscription.dispose();
  }
}

/** The syntax tree document for a source file: `oxeon-syntax-tree:/name.ox.ast?<source uri>`. */
export function treeUri(source: vscode.Uri): vscode.Uri {
  const name = source.path.split("/").pop() ?? "file.ox";
  return vscode.Uri.from({ scheme: SCHEME, path: `/${name}.ast`, query: source.toString() });
}

export async function showSyntaxTree(): Promise<void> {
  const editor = vscode.window.activeTextEditor;
  if (!editor || editor.document.languageId !== "oxeon") {
    void vscode.window.showInformationMessage("Oxeon: open an .ox file to show its syntax tree.");
    return;
  }
  const doc = await vscode.workspace.openTextDocument(treeUri(editor.document.uri));
  await vscode.window.showTextDocument(doc, { viewColumn: vscode.ViewColumn.Beside, preserveFocus: true });
}
