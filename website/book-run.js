// The book's examples run in the page. Each program block gets a Run button:
// it compiles and runs the code, as `oxeon run` would, in a Web Worker that
// loads Oxeon's compiler and sandbox (as WebAssembly) the first time. The
// code can be edited first; Reset brings the book's version back.
//
// The worker comes with the playground (scripts/build-playground.sh), which
// says where it is in /play/runner.json. Without it, the blocks stay as they
// are.

const blocks = document.querySelectorAll(".runnable");
if (blocks.length) setup();

async function setup() {
  let urls;
  try {
    const response = await fetch("/play/runner.json");
    if (!response.ok) return;
    urls = await response.json();
  } catch {
    return;
  }

  let worker = null;
  let next = 0;
  const waiting = new Map();
  const start = () => {
    worker = new Worker(urls.worker, { type: "module" });
    worker.onmessage = ({ data }) => {
      waiting.get(data.id)?.(data);
      waiting.delete(data.id);
    };
    worker.onerror = (event) => {
      // The worker is gone (it couldn't load, say): answer everyone, and
      // start a new one next time.
      for (const resolve of waiting.values()) {
        resolve({ output: `error: the runner stopped: ${event.message || "it couldn't load"}\n`, failed: true });
      }
      waiting.clear();
      worker = null;
    };
  };
  const runCode = (source, seed) =>
    new Promise((resolve) => {
      if (!worker) start();
      const id = next++;
      waiting.set(id, resolve);
      worker.postMessage({ id, wasm: urls.wasm, source, seed });
    });

  const button = (label, title) => {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "run-btn";
    b.textContent = label;
    b.title = title;
    return b;
  };

  for (const block of blocks) {
    const code = block.querySelector("pre code");
    const bar = block.querySelector(".code-bar");
    if (!code || !bar) continue;
    const original = code.innerHTML;
    code.setAttribute("contenteditable", "plaintext-only");
    // Browsers without plaintext-only editing fall back to plain editing.
    if (code.contentEditable !== "plaintext-only") code.contentEditable = "true";
    code.spellcheck = false;
    code.setAttribute("role", "textbox");
    code.setAttribute("aria-multiline", "true");
    code.setAttribute("aria-label", "Example code (editable)");

    const actions = document.createElement("span");
    actions.className = "run-actions";
    const reset = button("Reset", "Back to the book's code");
    reset.hidden = true;
    const run = button("Run", "Compile and run it (Ctrl+Enter)");
    run.classList.add("run-primary");
    actions.append(reset, run);
    bar.append(actions);

    const output = document.createElement("pre");
    output.className = "run-output";
    output.hidden = true;
    output.setAttribute("aria-live", "polite");
    block.append(output);

    code.addEventListener("input", () => {
      reset.hidden = false;
    });
    reset.addEventListener("click", () => {
      code.innerHTML = original;
      reset.hidden = true;
      output.hidden = true;
    });
    const go = async () => {
      run.disabled = true;
      output.hidden = false;
      output.classList.remove("run-failed");
      output.textContent = worker ? "Running…" : "Loading the compiler…";
      const result = await runCode(code.textContent, Number(block.dataset.seed || 42));
      output.textContent = result.output || "(it printed nothing)";
      output.classList.toggle("run-failed", result.failed);
      run.disabled = false;
    };
    run.addEventListener("click", go);
    code.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
        event.preventDefault();
        go();
      }
    });
  }
}
