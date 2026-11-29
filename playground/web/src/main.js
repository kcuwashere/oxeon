// The playground: mods in an editor (Monaco, with Oxeon's language server
// in a worker), and the game they run in (Bevy, built for the web).
import * as monaco from "./monaco.js";
import { LanguageClient, registerProviders, markers } from "./lsp.js";
import initGame, { start, load_mod, unload_mod, set_listener } from "../../dist/oxeon_playground.js";

// Asset URLs, filled in by the build (their names have content hashes).
const ASSETS = __ASSETS__;
const TEMPLATES = ["ship.ox", "orbit.ox", "rain.ox"];
const STORAGE = "oxeon-play:v1:";
const NEW_MOD = `// A new mod. Spawn things with a Transform and a Shape, and move them.

fn spawn(mut commands: Commands) {
    commands.spawn((
        Transform::from_xyz(0.0, 0.0, 0.0),
        Shape { kind: 1, size: 40.0, r: 1.0, g: 0.6, b: 0.2 },
    ));
}

fn spin(time: Res<Time>, mut q: Query<&mut Transform, With<Shape>>) {
    for mut t in &mut q {
        t.rotate_z(time.delta_secs());
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn);
    app.add_systems(Update, spin);
}
`;

self.MonacoEnvironment = {
  getWorker: () => new Worker(ASSETS.editorWorker, { type: "module" }),
};

// ---- Language: a simple highlighter; the server's semantic tokens refine it.

monaco.languages.register({ id: "oxeon", extensions: [".ox"] });
monaco.languages.setLanguageConfiguration("oxeon", {
  comments: { lineComment: "//", blockComment: ["/*", "*/"] },
  brackets: [["{", "}"], ["[", "]"], ["(", ")"]],
  autoClosingPairs: [
    { open: "{", close: "}" }, { open: "[", close: "]" }, { open: "(", close: ")" },
    { open: '"', close: '"', notIn: ["string"] },
  ],
  surroundingPairs: [{ open: "{", close: "}" }, { open: "(", close: ")" }, { open: '"', close: '"' }],
});
monaco.languages.setMonarchTokensProvider("oxeon", {
  keywords: ["as", "break", "const", "continue", "crate", "dyn", "else", "enum", "false", "fn", "for", "if", "impl", "in",
    "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
    "trait", "true", "type", "unsafe", "use", "where", "while"],
  tokenizer: {
    root: [
      [/#!?\[[^\]]*\]/, "annotation"],
      [/[a-z_][\w]*!/, "keyword.macro"],
      [/[A-Z][\w]*/, "type.identifier"],
      [/[a-z_][\w]*/, { cases: { "@keywords": "keyword", "@default": "identifier" } }],
      [/\d[\d_]*(\.\d[\d_]*)?([eE][-+]?\d+)?(_?(u|i)(8|16|32|64|size)|_?f(32|64))?/, "number"],
      [/"([^"\\]|\\.)*"/, "string"],
      [/'([^'\\]|\\.)'/, "string"],
      [/\/\/.*$/, "comment"],
      [/\/\*/, "comment", "@comment"],
    ],
    comment: [[/[^/*]+/, "comment"], [/\*\//, "comment", "@pop"], [/[/*]/, "comment"]],
  },
});
monaco.editor.defineTheme("oxeon", {
  base: "vs-dark",
  inherit: true,
  rules: [
    { token: "keyword", foreground: "c4b5fd" },
    { token: "keyword.macro", foreground: "5eead4" },
    { token: "type.identifier", foreground: "5eead4" },
    { token: "number", foreground: "fbbf24" },
    { token: "string", foreground: "a7f3d0" },
    { token: "comment", foreground: "7d7896", fontStyle: "italic" },
    { token: "annotation", foreground: "a9a4c0" },
    { token: "function", foreground: "93c5fd" },
    { token: "method", foreground: "93c5fd" },
    { token: "struct", foreground: "5eead4" },
    { token: "enum", foreground: "5eead4" },
    { token: "interface", foreground: "5eead4" },
    { token: "typeParameter", foreground: "5eead4" },
    { token: "enumMember", foreground: "fda4af" },
    { token: "property", foreground: "e2e8f0" },
    { token: "parameter", foreground: "fde68a" },
  ],
  colors: {
    "editor.background": "#110f19",
    "editorGutter.background": "#110f19",
    "editor.lineHighlightBackground": "#1c1a28",
    "editorLineNumber.foreground": "#4b4668",
  },
});

// ---- Mods: one editor model per file, saved in this browser.

const editor = monaco.editor.create(document.getElementById("editor"), {
  theme: "oxeon",
  automaticLayout: true,
  fontSize: 14,
  minimap: { enabled: false },
  scrollBeyondLastLine: false,
  "semanticHighlighting.enabled": true,
  tabSize: 4,
});

const consoleEl = document.getElementById("console");
// A mod that logs every frame would fill the page: keep the newest lines.
const MAX_CONSOLE_LINES = 500;
function log(text, kind = "") {
  const atBottom = consoleEl.scrollHeight - consoleEl.scrollTop - consoleEl.clientHeight < 8;
  const line = document.createElement("div");
  line.textContent = text;
  if (kind) line.className = kind;
  consoleEl.append(line);
  while (consoleEl.childElementCount > MAX_CONSOLE_LINES) consoleEl.firstElementChild.remove();
  if (atBottom) consoleEl.scrollTop = consoleEl.scrollHeight;
}
document.getElementById("clear-console").addEventListener("click", () => consoleEl.replaceChildren());

// How each logging macro's lines look.
const LOG_STYLES = {
  trace: ["trace", "dim"],
  debug: ["debug", "dim"],
  info: ["info", ""],
  warn: ["warn", "warn"],
  error: ["error", "error"],
  print: ["", ""],
  eprint: ["", "error"],
};

const files = new Map(); // name -> { model, template, status }
let current = null;
let gameReady = false;

function savedNames() {
  try {
    return JSON.parse(localStorage.getItem(STORAGE + "files")) ?? TEMPLATES;
  } catch {
    return TEMPLATES;
  }
}

function saveNames() {
  localStorage.setItem(STORAGE + "files", JSON.stringify([...files.keys()]));
}

function addFile(name, text, template) {
  const model = monaco.editor.createModel(text, "oxeon", monaco.Uri.parse(`file:///mods/${name}`));
  files.set(name, { model, template, status: "" });
  let timer;
  model.onDidChangeContent(() => {
    localStorage.setItem(STORAGE + name, model.getValue());
    client.notify("textDocument/didChange", {
      textDocument: { uri: model.uri.toString(), version: model.getVersionId() },
      contentChanges: [{ text: model.getValue() }],
    });
    clearTimeout(timer);
    timer = setTimeout(() => sendToGame(name), 600);
  });
  client.notify("textDocument/didOpen", {
    textDocument: { uri: model.uri.toString(), languageId: "oxeon", version: model.getVersionId(), text },
  });
  if (gameReady) sendToGame(name);
}

const runAll = document.getElementById("run-all");
runAll.checked = localStorage.getItem(STORAGE + "run-all") === "true";
const running = new Set();

/** Whether the mod in `name` should be in the game: the open one, or all. */
function shouldRun(name) {
  return runAll.checked || name === current;
}

function sendToGame(name) {
  const file = files.get(name);
  if (!file || !gameReady || !shouldRun(name)) return;
  load_mod(name, file.model.getValue());
  running.add(name);
}

/** Starts the mods that should run and stops the others. */
function syncGame() {
  if (!gameReady) return;
  for (const name of [...running]) {
    if (!shouldRun(name) || !files.has(name)) {
      unload_mod(name);
      running.delete(name);
      const file = files.get(name);
      if (file) file.status = "";
    }
  }
  for (const name of files.keys()) {
    if (shouldRun(name) && !running.has(name)) sendToGame(name);
  }
  renderTabs();
}

runAll.addEventListener("change", () => {
  localStorage.setItem(STORAGE + "run-all", String(runAll.checked));
  syncGame();
});

function renderTabs() {
  const tabs = document.querySelector(".play-tabs");
  tabs.replaceChildren();
  for (const [name, file] of files) {
    const tab = document.createElement("button");
    tab.type = "button";
    tab.className = "play-tab";
    tab.setAttribute("role", "tab");
    tab.setAttribute("aria-selected", String(name === current));
    const dot = document.createElement("span");
    dot.className = "dot " + file.status;
    tab.append(dot, name);
    if (!TEMPLATES.includes(name)) {
      const close = document.createElement("span");
      close.className = "close";
      close.textContent = "×";
      close.title = "Remove this mod";
      close.addEventListener("click", (e) => {
        e.stopPropagation();
        removeFile(name);
      });
      tab.append(close);
    }
    tab.addEventListener("click", () => select(name));
    tabs.append(tab);
  }
}

function select(name) {
  current = name;
  editor.setModel(files.get(name).model);
  syncGame();
  renderTabs();
}

function removeFile(name) {
  const file = files.get(name);
  if (!file) return;
  if (running.delete(name)) unload_mod(name);
  client.notify("textDocument/didClose", { textDocument: { uri: file.model.uri.toString() } });
  file.model.dispose();
  files.delete(name);
  localStorage.removeItem(STORAGE + name);
  saveNames();
  log(`${name} removed`);
  select(files.keys().next().value);
}

document.getElementById("new-mod").addEventListener("click", () => {
  let n = 1;
  while (files.has(`mod${n}.ox`)) n++;
  const name = `mod${n}.ox`;
  addFile(name, NEW_MOD, NEW_MOD);
  saveNames();
  select(name);
});

document.getElementById("reset-mod").addEventListener("click", () => {
  const file = files.get(current);
  if (file && file.model.getValue() !== file.template) file.model.setValue(file.template);
});

// ---- The game.

function onGameEvent(json) {
  const event = JSON.parse(json);
  if (event.type === "bindings") {
    client.notify("oxeon/setBindings", { text: event.text });
    return;
  }
  if (event.type === "log") {
    const [label, kind] = LOG_STYLES[event.level] ?? ["", ""];
    const many = runAll.checked && files.size > 1 ? `${event.name}: ` : "";
    log(`${label ? `${label} ` : ""}${many}${event.text}`, kind);
    return;
  }
  const file = files.get(event.name);
  if (event.type === "loaded") {
    log(`✓ ${event.name} running (${event.systems.join(", ") || "no systems"})`, "ok");
    if (file) file.status = "ok";
  } else if (event.type === "compile_failed") {
    const kept = event.kept_previous ? " (the previous version keeps running)" : "";
    log(`✗ ${event.name} doesn't compile${kept}:\n  ${event.errors.join("\n  ")}`, "error");
    if (file) file.status = "error";
  } else if (event.type === "disabled") {
    log(`✗ ${event.name} stopped: \`${event.system}\` ${event.error}`, "error");
    if (file) file.status = "error";
  }
  renderTabs();
}

const client = new LanguageClient(new Worker(ASSETS.lspWorker, { type: "module" }));
client.worker.postMessage({ wasm: ASSETS.lspWasm });
client.onDiagnostics = ({ uri, diagnostics }) => {
  const model = monaco.editor.getModel(monaco.Uri.parse(uri));
  if (model) monaco.editor.setModelMarkers(model, "oxeon", markers(diagnostics));
};
await client.initialize();
registerProviders("oxeon", client);

for (const name of savedNames()) {
  let template = NEW_MOD;
  if (TEMPLATES.includes(name)) template = await (await fetch(ASSETS.templates[name])).text();
  addFile(name, localStorage.getItem(STORAGE + name) ?? template, template);
}
if (files.size === 0) {
  for (const name of TEMPLATES) addFile(name, await (await fetch(ASSETS.templates[name])).text(), "");
}
select(files.keys().next().value);

log("Loading the game…");
await initGame({ module_or_path: ASSETS.gameWasm });
set_listener(onGameEvent);
try {
  start("#game");
} catch (e) {
  // winit stops the call with an exception once the event loop runs.
  if (!String(e).includes("Using exceptions for control flow")) throw e;
}
gameReady = true;
document.getElementById("loading").hidden = true;
syncGame();
