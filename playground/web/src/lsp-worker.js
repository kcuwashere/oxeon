// Oxeon's language server, in a Web Worker: JSON-RPC messages in (from the
// page), JSON-RPC messages out.
import init, { WebLanguageServer } from "../../dist/oxeon_playground_lsp.js";

// The module's URL, given by the page (the file name has a content hash).
const ready = new Promise((resolve) => {
  self.onmessage = async (event) => {
    await init({ module_or_path: event.data.wasm });
    const server = new WebLanguageServer();
    self.onmessage = (e) => {
      for (const out of server.handle(e.data)) self.postMessage(out);
    };
    resolve();
    self.postMessage("ready");
  };
});
void ready;
