// Runs the book's examples (oxeon.dev/book/): Oxeon's compiler and the
// browser runtime, in a Web Worker, so a long-running example doesn't freeze
// the page. Each message is `{ id, wasm, source, seed }`; the answer is
// `{ id, output, failed }`, what `oxeon run` would show.
import init, { run } from "../../dist/oxeon_playground_runner.js";

let ready;
self.onmessage = async ({ data }) => {
  // The module's URL comes with each message (its name has a content hash).
  ready ??= init({ module_or_path: data.wasm });
  await ready;
  const result = run(data.source, BigInt(data.seed));
  self.postMessage({ id: data.id, output: result.output, failed: result.failed });
  result.free();
};
