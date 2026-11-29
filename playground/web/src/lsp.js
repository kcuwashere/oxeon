// A small LSP client: connects Monaco's providers to the language server
// in a worker (JSON-RPC over postMessage).
import * as monaco from "./monaco.js";

export class LanguageClient {
  constructor(worker) {
    this.worker = worker;
    this.nextId = 1;
    this.pending = new Map();
    this.capabilities = {};
    this.onDiagnostics = () => {};
    this.ready = new Promise((resolve) => {
      worker.onmessage = (event) => {
        if (event.data === "ready") {
          worker.onmessage = (e) => this.receive(JSON.parse(e.data));
          resolve();
        }
      };
    });
  }

  receive(message) {
    if (message.id !== undefined && this.pending.has(message.id)) {
      const { resolve } = this.pending.get(message.id);
      this.pending.delete(message.id);
      resolve(message.error ? null : message.result);
    } else if (message.method === "textDocument/publishDiagnostics") {
      this.onDiagnostics(message.params);
    }
  }

  request(method, params) {
    const id = this.nextId++;
    this.worker.postMessage(JSON.stringify({ jsonrpc: "2.0", id, method, params }));
    return new Promise((resolve) => this.pending.set(id, { resolve }));
  }

  notify(method, params) {
    this.worker.postMessage(JSON.stringify({ jsonrpc: "2.0", method, params }));
  }

  async initialize() {
    await this.ready;
    const result = await this.request("initialize", { capabilities: {}, processId: null, rootUri: null });
    this.capabilities = result?.capabilities ?? {};
    this.notify("initialized", {});
  }
}

const position = (model, p) => ({ textDocument: { uri: model.uri.toString() }, position: { line: p.lineNumber - 1, character: p.column - 1 } });
const range = (r) => new monaco.Range(r.start.line + 1, r.start.character + 1, r.end.line + 1, r.end.character + 1);
const markdown = (contents) => {
  if (!contents) return [];
  const list = Array.isArray(contents) ? contents : [contents];
  return list.map((c) => ({ value: typeof c === "string" ? c : c.value ?? "" }));
};

// LSP CompletionItemKind (1-based) to Monaco's.
const K = monaco.languages.CompletionItemKind;
const completionKinds = [K.Text, K.Text, K.Method, K.Function, K.Constructor, K.Field, K.Variable, K.Class, K.Interface,
  K.Module, K.Property, K.Unit, K.Value, K.Enum, K.Keyword, K.Snippet, K.Color, K.File, K.Reference, K.Folder,
  K.EnumMember, K.Constant, K.Struct, K.Event, K.Operator, K.TypeParameter];

/** Registers Monaco providers for `languageId` that ask `client`. */
export function registerProviders(languageId, client) {
  const L = monaco.languages;
  L.registerCompletionItemProvider(languageId, {
    triggerCharacters: [".", ":"],
    async provideCompletionItems(model, p) {
      const result = await client.request("textDocument/completion", position(model, p));
      const items = Array.isArray(result) ? result : result?.items ?? [];
      const word = model.getWordUntilPosition(p);
      const at = new monaco.Range(p.lineNumber, word.startColumn, p.lineNumber, word.endColumn);
      return {
        suggestions: items.map((item) => ({
          label: item.label,
          kind: completionKinds[item.kind ?? 1] ?? K.Text,
          detail: item.detail,
          documentation: item.documentation ? markdown(item.documentation)[0] : undefined,
          insertText: item.textEdit?.newText ?? item.insertText ?? item.label,
          insertTextRules: item.insertTextFormat === 2 ? L.CompletionItemInsertTextRule.InsertAsSnippet : undefined,
          range: item.textEdit?.range ? range(item.textEdit.range) : at,
          sortText: item.sortText,
        })),
      };
    },
  });
  L.registerDocumentFormattingEditProvider(languageId, {
    displayName: "Oxeon",
    async provideDocumentFormattingEdits(model, options) {
      const result = await client.request("textDocument/formatting", {
        textDocument: { uri: model.uri.toString() },
        options: { tabSize: options.tabSize, insertSpaces: options.insertSpaces },
      });
      return (result ?? []).map((e) => ({ range: range(e.range), text: e.newText }));
    },
  });
  L.registerHoverProvider(languageId, {
    async provideHover(model, p) {
      const result = await client.request("textDocument/hover", position(model, p));
      if (!result) return null;
      return { contents: markdown(result.contents), range: result.range ? range(result.range) : undefined };
    },
  });
  L.registerSignatureHelpProvider(languageId, {
    signatureHelpTriggerCharacters: ["(", ","],
    async provideSignatureHelp(model, p) {
      const result = await client.request("textDocument/signatureHelp", position(model, p));
      if (!result) return null;
      return {
        value: {
          signatures: result.signatures.map((s) => ({
            label: s.label,
            documentation: s.documentation ? markdown(s.documentation)[0] : undefined,
            parameters: (s.parameters ?? []).map((q) => ({ label: q.label, documentation: q.documentation ? markdown(q.documentation)[0] : undefined })),
          })),
          activeSignature: result.activeSignature ?? 0,
          activeParameter: result.activeParameter ?? 0,
        },
        dispose() {},
      };
    },
  });
  L.registerDefinitionProvider(languageId, {
    async provideDefinition(model, p) {
      const result = await client.request("textDocument/definition", position(model, p));
      const list = !result ? [] : Array.isArray(result) ? result : [result];
      return list.map((l) => ({ uri: monaco.Uri.parse(l.uri ?? l.targetUri), range: range(l.range ?? l.targetSelectionRange) }));
    },
  });
  L.registerDocumentHighlightProvider(languageId, {
    async provideDocumentHighlights(model, p) {
      const result = await client.request("textDocument/documentHighlight", position(model, p));
      return (result ?? []).map((h) => ({ range: range(h.range), kind: h.kind ? h.kind - 1 : 0 }));
    },
  });
  L.registerRenameProvider(languageId, {
    async provideRenameEdits(model, p, newName) {
      const result = await client.request("textDocument/rename", { ...position(model, p), newName });
      const edits = [];
      for (const [uri, changes] of Object.entries(result?.changes ?? {})) {
        for (const c of changes) edits.push({ resource: monaco.Uri.parse(uri), textEdit: { range: range(c.range), text: c.newText }, versionId: undefined });
      }
      return { edits };
    },
  });
  L.registerInlayHintsProvider(languageId, {
    async provideInlayHints(model, r) {
      const result = await client.request("textDocument/inlayHint", {
        textDocument: { uri: model.uri.toString() },
        range: { start: { line: r.startLineNumber - 1, character: r.startColumn - 1 }, end: { line: r.endLineNumber - 1, character: r.endColumn - 1 } },
      });
      return {
        hints: (result ?? []).map((h) => ({
          position: { lineNumber: h.position.line + 1, column: h.position.character + 1 },
          label: typeof h.label === "string" ? h.label : h.label.map((part) => part.value).join(""),
          kind: h.kind === 2 ? L.InlayHintKind.Parameter : L.InlayHintKind.Type,
          paddingLeft: h.paddingLeft,
          paddingRight: h.paddingRight,
        })),
        dispose() {},
      };
    },
  });
  const legend = client.capabilities.semanticTokensProvider?.legend;
  if (legend) {
    L.registerDocumentSemanticTokensProvider(languageId, {
      getLegend: () => legend,
      async provideDocumentSemanticTokens(model) {
        const result = await client.request("textDocument/semanticTokens/full", { textDocument: { uri: model.uri.toString() } });
        return result ? { data: new Uint32Array(result.data) } : null;
      },
      releaseDocumentSemanticTokens() {},
    });
  }
}

/** Monaco markers for the server's diagnostics. */
export function markers(diagnostics) {
  const severity = { 1: monaco.MarkerSeverity.Error, 2: monaco.MarkerSeverity.Warning, 3: monaco.MarkerSeverity.Info, 4: monaco.MarkerSeverity.Hint };
  return diagnostics.map((d) => ({
    startLineNumber: d.range.start.line + 1,
    startColumn: d.range.start.character + 1,
    endLineNumber: d.range.end.line + 1,
    endColumn: d.range.end.character + 1,
    message: d.message,
    severity: severity[d.severity] ?? monaco.MarkerSeverity.Error,
    source: "oxeon",
    code: typeof d.code === "string" ? d.code : undefined,
  }));
}
