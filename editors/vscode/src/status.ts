import * as vscode from "vscode";

export type ServerStatus = "starting" | "running" | "stopped" | "error";

/** Status bar item showing the language server's state; click to open its output. */
export class StatusItem implements vscode.Disposable {
  private readonly item: vscode.StatusBarItem;

  constructor() {
    this.item = vscode.window.createStatusBarItem("oxeon.status", vscode.StatusBarAlignment.Left, 0);
    this.item.name = "Oxeon";
    this.item.command = "oxeon.showOutput";
    this.update("starting");
    this.updateVisibility();
  }

  update(status: ServerStatus, detail?: string): void {
    const icons: Record<ServerStatus, string> = {
      starting: "$(sync~spin)",
      running: "$(check)",
      stopped: "$(circle-slash)",
      error: "$(error)",
    };
    this.item.text = `${icons[status]} Oxeon`;
    this.item.tooltip = new vscode.MarkdownString(
      `**Oxeon language server:** ${status}${detail ? `\n\n${detail}` : ""}\n\nClick to show the server output.`,
    );
    this.item.backgroundColor =
      status === "error" ? new vscode.ThemeColor("statusBarItem.errorBackground") : undefined;
  }

  /** Shows the item only while an Oxeon file is the active editor. */
  updateVisibility(): void {
    if (vscode.window.activeTextEditor?.document.languageId === "oxeon") {
      this.item.show();
    } else {
      this.item.hide();
    }
  }

  dispose(): void {
    this.item.dispose();
  }
}
