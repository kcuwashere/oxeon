const assert = require("node:assert/strict");
const path = require("node:path");
const vscode = require("vscode");

const workspace = () => vscode.workspace.workspaceFolders[0].uri;
const file = (name) => vscode.Uri.joinPath(workspace(), name);

/**
 * Polls `check` until it returns a truthy value or the timeout passes. The
 * server analyzes the file again for each request the editor sends after
 * an edit: on CI's machines, diagnostics after a fix took 5.6 to 9.5 s.
 */
async function waitFor(check, what, timeoutMs = 30000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = await check();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

async function open(name) {
  const doc = await vscode.workspace.openTextDocument(file(name));
  await vscode.window.showTextDocument(doc);
  return doc;
}

describe("Oxeon extension", () => {
  let api;

  before(async () => {
    await open("good.ox");
    const extension = vscode.extensions.all.find((e) => e.packageJSON.name === "oxeon");
    assert.ok(extension, "extension is installed");
    api = await extension.activate();
    await waitFor(() => api.client()?.isRunning(), "the language server to start");
  });

  it("recognizes .ox files", async () => {
    const doc = await open("good.ox");
    assert.equal(doc.languageId, "oxeon");
  });

  it("uses the server from the workspace setting", () => {
    const configured = vscode.workspace.getConfiguration("oxeon").get("server.path");
    assert.ok(path.isAbsolute(configured));
  });

  it("shows parser errors as diagnostics", async () => {
    const doc = await open("broken.ox");
    const diagnostics = await waitFor(() => {
      const d = vscode.languages.getDiagnostics(doc.uri);
      return d.length > 0 && d;
    }, "diagnostics");
    assert.equal(diagnostics[0].message, "expected expression, found `}`");
    assert.equal(diagnostics[0].range.start.line, 2);
    assert.equal(diagnostics[0].source, "oxeon");
  });

  it("clears errors once the code is fixed", async () => {
    const doc = await open("broken.ox");
    const editor = vscode.window.activeTextEditor;
    await editor.edit((e) => e.replace(new vscode.Range(1, 0, 1, 12), "    let x = 1;"));
    // The syntax error goes away; `x` is now unused, which is only a warning.
    const diagnostics = await waitFor(() => {
      const d = vscode.languages.getDiagnostics(doc.uri);
      return d.every((x) => x.severity !== vscode.DiagnosticSeverity.Error) && d;
    }, "errors to clear");
    assert.deepEqual(
      diagnostics.map((d) => d.message.split("\n")[0]),
      ["unused variable: `x`"],
    );
    assert.equal(diagnostics[0].severity, vscode.DiagnosticSeverity.Warning);
    assert.ok(diagnostics[0].tags?.includes(vscode.DiagnosticTag.Unnecessary), "shown faded");
    await vscode.commands.executeCommand("workbench.action.files.revert");
  });

  it("provides the document outline", async () => {
    const doc = await open("good.ox");
    const symbols = await waitFor(
      () => vscode.commands.executeCommand("vscode.executeDocumentSymbolProvider", doc.uri),
      "document symbols",
    );
    assert.deepEqual(symbols.map((s) => s.name), ["Health", "regen"]);
  });

  it("goes to definitions", async () => {
    const doc = await open("good.ox");
    // `Health` in `Query<&mut Health>` (line 2) -> `struct Health` (line 0).
    const position = doc.positionAt(doc.getText().indexOf("Health>"));
    const locations = await waitFor(async () => {
      const result = await vscode.commands.executeCommand("vscode.executeDefinitionProvider", doc.uri, position);
      return result.length > 0 && result;
    }, "a definition");
    const target = locations[0].targetRange ?? locations[0].range;
    assert.equal(target.start.line, 0);
    assert.equal(doc.getText(target), "Health");
  });

  it("shows hovers", async () => {
    const doc = await open("good.ox");
    const position = doc.positionAt(doc.getText().indexOf("Health>"));
    const hovers = await waitFor(async () => {
      const result = await vscode.commands.executeCommand("vscode.executeHoverProvider", doc.uri, position);
      return result.length > 0 && result;
    }, "a hover");
    const text = hovers[0].contents.map((c) => (typeof c === "string" ? c : c.value)).join("\n");
    assert.match(text, /struct Health\(f32\)/);
  });

  it("completes names in scope", async () => {
    const doc = await open("good.ox");
    // Inside `regen`'s loop body, after `hp.0 += 1.0;`.
    const position = doc.positionAt(doc.getText().indexOf("hp.0"));
    const list = await vscode.commands.executeCommand("vscode.executeCompletionItemProvider", doc.uri, position);
    const labels = list.items.map((i) => (typeof i.label === "string" ? i.label : i.label.label));
    for (const expected of ["hp", "q", "regen", "Health"]) {
      assert.ok(labels.includes(expected), `${expected} missing from ${labels.join(", ")}`);
    }
  });

  it("renames a variable everywhere", async () => {
    const doc = await open("good.ox");
    const position = doc.positionAt(doc.getText().indexOf("hp in"));
    const edit = await vscode.commands.executeCommand("vscode.executeDocumentRenameProvider", doc.uri, position, "health");
    const edits = edit.get(doc.uri);
    assert.equal(edits.length, 2);
    assert.ok(edits.every((e) => e.newText === "health"));
  });

  it("shows the syntax tree", async () => {
    await open("good.ox");
    await vscode.commands.executeCommand("oxeon.showSyntaxTree");
    const tree = await waitFor(
      () => vscode.workspace.textDocuments.find((d) => d.uri.scheme === "oxeon-syntax-tree"),
      "the syntax tree document",
    );
    assert.match(tree.getText(), /name: "regen"/);
  });

  it("has the commands the server's lenses run", async () => {
    const commands = await vscode.commands.getCommands(true);
    for (const name of ["oxeon.run", "oxeon.check", "oxeon.test"]) {
      assert.ok(commands.includes(name), `${name} is registered`);
    }
  });

  it("provides snippets", async () => {
    // Snippets are offered where a new word starts, as on an empty line.
    const doc = await vscode.workspace.openTextDocument({ language: "oxeon", content: "" });
    await vscode.window.showTextDocument(doc);
    const list = await vscode.commands.executeCommand(
      "vscode.executeCompletionItemProvider",
      doc.uri,
      new vscode.Position(0, 0),
    );
    const labels = list.items.map((i) => (typeof i.label === "string" ? i.label : i.label.label));
    assert.ok(labels.includes("plugin"), `snippets: ${labels.join(", ")}`);
  });
});
