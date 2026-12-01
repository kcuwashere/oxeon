// The playground: mods in an editor (Monaco, with Oxeon's language server
// in a worker), and the game they run in (Bevy, built for the web).
import * as monaco from "./monaco.js";
import { LanguageClient, registerProviders, markers } from "./lsp.js";
import initGame, {
  start, load_mod, unload_mod, set_listener, set_paused, set_muted, reset_game,
} from "../../dist/oxeon_playground.js";

// Asset URLs, filled in by the build (their names have content hashes).
const ASSETS = __ASSETS__;
// The examples, in the order a new visitor sees them.
const TEMPLATES = ["stack.ox", "breakout.ox", "ship.ox", "orbit.ox", "rain.ox"];
const DESCRIPTIONS = {
  "breakout.ox": "Bricks, a paddle and a ball",
  "stack.ox": "3D: drop blocks to build a tower",
  "ship.ox": "A ship that flies and shoots",
  "orbit.ox": "Circles in orbit, changing color",
  "rain.ox": "Catch the rain with the mouse",
};
const STORAGE = "oxeon-play:v1:";
// "Empty mod": nothing but the entry point.
const EMPTY_MOD = `// An empty mod. Add systems in \`plugin\`: see the other examples, or the
// docs at https://oxeon.dev/docs/latest/.

pub fn plugin(app: &mut App) {
}
`;

// "Starter mod": something on screen to change.
const NEW_MOD = `// A starter mod: a square you move with the arrow keys (or WASD), that turns
// and beeps when you press space. See the other examples for more.

#[derive(Component)]
struct Player {
    speed: f32,
}

fn spawn(mut commands: Commands) {
    commands.spawn((
        Transform::from_xyz(0.0, 0.0, 0.0),
        Draw::square(40.0).color(1.0, 0.6, 0.2),
        Player { speed: 300.0 },
    ));
}

fn play(
    time: Res<Time>,
    keyboard: Res<Keyboard>,
    mut sounds: MessageWriter<Sound>,
    mut q: Query<(&mut Transform, &Player)>,
) {
    let dt = time.delta_secs();
    for (mut t, player) in &mut q {
        t.translation.x += keyboard.horizontal() * player.speed * dt;
        t.translation.y += keyboard.vertical() * player.speed * dt;
        if keyboard.just_pressed(Key::Space) {
            t.rotate_z(0.5);
            sounds.write(Sound::tone(660.0, 0.1));
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn);
    app.add_systems(Update, play);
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
  "bracketPairColorization.enabled": true,
  guides: { bracketPairs: "active", indentation: true },
  stickyScroll: { enabled: true },
  inlayHints: { enabled: "on" },
  fixedOverflowWidgets: true,
  tabSize: 4,
});

// ---- The console.

const consoleEl = document.getElementById("console");
// A mod that logs every frame would fill the page: keep the newest lines.
const MAX_CONSOLE_LINES = 500;

/** Adds a line: text, or nodes (links and buttons). */
function log(content, kind = "") {
  const atBottom = consoleEl.scrollHeight - consoleEl.scrollTop - consoleEl.clientHeight < 8;
  const line = document.createElement("div");
  if (typeof content === "string") line.textContent = content;
  else line.append(...content);
  if (kind) line.className = kind;
  consoleEl.append(line);
  while (consoleEl.childElementCount > MAX_CONSOLE_LINES) consoleEl.firstElementChild.remove();
  if (atBottom) consoleEl.scrollTop = consoleEl.scrollHeight;
  return line;
}
document.getElementById("clear-console").addEventListener("click", () => consoleEl.replaceChildren());

/** A button that looks like a link, for the console. */
function consoleButton(text, onClick) {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "play-link";
  b.textContent = text;
  b.addEventListener("click", onClick);
  return b;
}

/** Compiler output, with each `--> file:line:col` a link to that place. */
function withLocations(text) {
  const nodes = [];
  let last = 0;
  for (const m of text.matchAll(/([\w.-]+\.ox):(\d+):(\d+)/g)) {
    nodes.push(text.slice(last, m.index));
    const [, name, line, column] = m;
    nodes.push(consoleButton(m[0], () => reveal(name, Number(line), Number(column))));
    last = m.index + m[0].length;
  }
  nodes.push(text.slice(last));
  return nodes;
}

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

// ---- Mods: one editor model per file, saved in this browser.

const files = new Map(); // name -> { model, template, status }
let current = null;
let gameReady = false;

function stored(key, fallback) {
  try {
    return JSON.parse(localStorage.getItem(STORAGE + key)) ?? fallback;
  } catch {
    return fallback;
  }
}

function saveNames() {
  localStorage.setItem(STORAGE + "files", JSON.stringify([...files.keys()]));
}

async function templateText(name) {
  return (await fetch(ASSETS.templates[name])).text();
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
  files.get(name).runNow = () => {
    clearTimeout(timer);
    sendToGame(name);
  };
  localStorage.setItem(STORAGE + name, text);
  client.notify("textDocument/didOpen", {
    textDocument: { uri: model.uri.toString(), languageId: "oxeon", version: model.getVersionId(), text },
  });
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
    const tab = document.createElement("div");
    tab.className = "play-tab";
    tab.setAttribute("role", "tab");
    tab.setAttribute("aria-selected", String(name === current));
    tab.tabIndex = name === current ? 0 : -1;
    tab.title = `${name}: double-click to rename`;
    const dot = document.createElement("span");
    dot.className = "dot " + file.status;
    const label = document.createElement("span");
    label.textContent = name;
    const close = document.createElement("button");
    close.type = "button";
    close.className = "close";
    close.textContent = "×";
    close.title = `Remove ${name}`;
    close.setAttribute("aria-label", `Remove ${name}`);
    close.addEventListener("click", (e) => {
      e.stopPropagation();
      removeFile(name);
    });
    tab.append(dot, label, close);
    tab.addEventListener("click", () => select(name));
    tab.addEventListener("dblclick", () => rename(name));
    tab.addEventListener("keydown", (e) => {
      const names = [...files.keys()];
      const i = names.indexOf(name);
      if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
        const next = names[(i + (e.key === "ArrowRight" ? 1 : names.length - 1)) % names.length];
        select(next);
        document.querySelector('.play-tab[aria-selected="true"]')?.focus();
      } else if (e.key === "F2") {
        rename(name);
      } else if (e.key === "Delete") {
        removeFile(name);
      }
    });
    tabs.append(tab);
  }
  document.getElementById("empty").hidden = files.size > 0;
  for (const id of ["reset-mod", "download-mod", "share-mod", "format-mod"]) {
    document.getElementById(id).disabled = current === null;
  }
}

function select(name) {
  // Another mod takes over the game: the camera, background and score
  // start over.
  if (gameReady && !runAll.checked && name !== current) reset_game();
  current = name ?? null;
  if (current !== null) editor.setModel(files.get(current).model);
  else editor.setModel(null);
  syncGame();
  renderTabs();
}

/** Jumps to a place in a mod (from an error in the console). */
function reveal(name, line, column) {
  if (!files.has(name)) return;
  if (name !== current) select(name);
  editor.revealPositionInCenter({ lineNumber: line, column });
  editor.setPosition({ lineNumber: line, column });
  editor.focus();
}

function closeFile(name) {
  const file = files.get(name);
  if (running.delete(name)) unload_mod(name);
  client.notify("textDocument/didClose", { textDocument: { uri: file.model.uri.toString() } });
  file.model.dispose();
  files.delete(name);
  localStorage.removeItem(STORAGE + name);
  saveNames();
}

function removeFile(name) {
  const file = files.get(name);
  if (!file) return;
  const text = file.model.getValue();
  const { template } = file;
  const names = [...files.keys()];
  const index = names.indexOf(name);
  closeFile(name);
  if (current === name) select(names[index + 1] ?? names[index - 1] ?? null);
  else renderTabs();
  const line = log([
    `${name} removed. `,
    consoleButton("Undo", () => {
      line.remove();
      if (files.has(name)) return;
      addFile(name, text, template);
      moveTo(name, index);
      saveNames();
      select(name);
    }),
  ]);
}

/** Moves the tab `name` to position `index`. */
function moveTo(name, index) {
  const entries = [...files.entries()].filter(([n]) => n !== name);
  entries.splice(index, 0, [name, files.get(name)]);
  files.clear();
  for (const [n, f] of entries) files.set(n, f);
}

/** A name for a new mod that isn't taken: `base.ox`, `base2.ox`, ... */
function freeName(base) {
  const stem = base.replace(/\.ox$/, "");
  let name = `${stem}.ox`;
  for (let n = 2; files.has(name); n++) name = `${stem}${n}.ox`;
  return name;
}

function rename(name) {
  const file = files.get(name);
  if (!file) return;
  let next = prompt("Rename the mod", name)?.trim();
  if (!next || next === name) return;
  if (!next.endsWith(".ox")) next += ".ox";
  if (!/^[\w.-]+\.ox$/.test(next)) {
    log(`✗ "${next}" isn't a valid name: use letters, digits, "_", "-" and "."`, "error");
    return;
  }
  if (files.has(next)) {
    log(`✗ There's already a mod named ${next}`, "error");
    return;
  }
  // Keep the tab where it is.
  const index = [...files.keys()].indexOf(name);
  const text = file.model.getValue();
  closeFile(name);
  addFile(next, text, file.template);
  moveTo(next, index);
  saveNames();
  select(next);
}

function newFile(name, text, template) {
  const fresh = freeName(name);
  addFile(fresh, text, template);
  saveNames();
  select(fresh);
}

// The "+ Add" menu: an empty mod, or one of the examples.
const addButton = document.getElementById("add-mod");
const addMenu = document.getElementById("add-menu");
function closeMenu() {
  addMenu.hidden = true;
  addButton.setAttribute("aria-expanded", "false");
}
function openMenu() {
  addMenu.replaceChildren();
  const item = (title, detail, onClick) => {
    const b = document.createElement("button");
    b.type = "button";
    b.setAttribute("role", "menuitem");
    const strong = document.createElement("strong");
    strong.textContent = title;
    const small = document.createElement("small");
    small.textContent = detail;
    b.append(strong, small);
    b.addEventListener("click", () => {
      closeMenu();
      onClick();
    });
    addMenu.append(b);
  };
  item("Empty mod", "Just the plugin function", () => newFile("mod.ox", EMPTY_MOD, EMPTY_MOD));
  item("Starter mod", "A square you move with the arrow keys", () => newFile("starter.ox", NEW_MOD, NEW_MOD));
  for (const name of TEMPLATES) {
    item(name, DESCRIPTIONS[name] + (files.has(name) ? " (a fresh copy)" : ""), async () => {
      const text = await templateText(name);
      newFile(name, text, text);
    });
  }
  addMenu.hidden = false;
  addButton.setAttribute("aria-expanded", "true");
  addMenu.querySelector("button")?.focus();
}
addButton.addEventListener("click", () => (addMenu.hidden ? openMenu() : closeMenu()));
addMenu.addEventListener("keydown", (e) => {
  const items = [...addMenu.querySelectorAll("button")];
  const i = items.indexOf(document.activeElement);
  if (e.key === "Escape") {
    closeMenu();
    addButton.focus();
  } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    items[(i + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length].focus();
  }
});
document.addEventListener("click", (e) => {
  if (!addMenu.hidden && !e.target.closest(".play-menu")) closeMenu();
});

document.getElementById("reset-mod").addEventListener("click", () => {
  const file = files.get(current);
  if (file && file.model.getValue() !== file.template) {
    // An edit, so Ctrl+Z brings the changes back.
    file.model.pushEditOperations([], [{ range: file.model.getFullModelRange(), text: file.template }], () => null);
  }
});

document.getElementById("download-mod").addEventListener("click", () => {
  const file = files.get(current);
  if (!file) return;
  const url = URL.createObjectURL(new Blob([file.model.getValue()], { type: "text/plain" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = current;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
});

// ---- Share links: the mod, compressed, after `#mod=`.

const toBase64Url = (bytes) =>
  btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
const fromBase64Url = (text) =>
  Uint8Array.from(atob(text.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));

async function compress(text) {
  const stream = new Blob([text]).stream().pipeThrough(new CompressionStream("deflate-raw"));
  return toBase64Url(new Uint8Array(await new Response(stream).arrayBuffer()));
}

async function decompress(data) {
  const stream = new Blob([fromBase64Url(data)]).stream().pipeThrough(new DecompressionStream("deflate-raw"));
  return new Response(stream).text();
}

document.getElementById("share-mod").addEventListener("click", async () => {
  const file = files.get(current);
  if (!file) return;
  const data = await compress(file.model.getValue());
  const url = `${location.origin}${location.pathname}#mod=${encodeURIComponent(current)}:${data}`;
  try {
    await navigator.clipboard.writeText(url);
    log(`Copied a link to ${current}. Whoever opens it gets their own copy.`, "ok");
  } catch {
    log([`A link to ${current}: `, Object.assign(document.createElement("a"), { href: url, textContent: "share link" })]);
  }
});

/** Opens a mod from a share link, as a new tab. */
async function openShared() {
  const m = /^#mod=([^:]+):(.+)$/.exec(location.hash);
  if (!m) return false;
  history.replaceState(null, "", location.pathname);
  try {
    const name = decodeURIComponent(m[1]).replace(/[^\w.-]/g, "_");
    const text = await decompress(m[2]);
    // The same mod again (a link opened twice) isn't added twice.
    for (const [n, f] of files) {
      if (f.model.getValue() === text) {
        select(n);
        return true;
      }
    }
    newFile(name.endsWith(".ox") ? name : `${name}.ox`, text, text);
    log(`Opened ${current} from a link.`, "ok");
    return true;
  } catch {
    log("✗ That link's mod couldn't be read: the link may be cut short.", "error");
    return false;
  }
}

// ---- Keys.

// Formatting: the language server's (only whitespace changes; a mod with
// syntax errors is left alone).
const formatOnSave = document.getElementById("format-on-save");
formatOnSave.checked = localStorage.getItem(STORAGE + "format-on-save") !== "false";
function showSaveAction() {
  document.getElementById("save-does").textContent = formatOnSave.checked ? "formats and runs" : "runs now";
}
showSaveAction();
formatOnSave.addEventListener("change", () => {
  localStorage.setItem(STORAGE + "format-on-save", String(formatOnSave.checked));
  showSaveAction();
});
const formatDocument = () => editor.getAction("editor.action.formatDocument")?.run();
document.getElementById("format-mod").addEventListener("click", async () => {
  await formatDocument();
  editor.focus();
});

// Ctrl+S (or Cmd+S) formats (if on) and runs the mod now, instead of the
// browser saving the page.
editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, async () => {
  const file = files.get(current);
  if (!file) return;
  if (formatOnSave.checked) await formatDocument();
  file.runNow();
});
window.addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key === "s") e.preventDefault();
});

// ---- The game.

const pauseButton = document.getElementById("pause");
const paused = () => pauseButton.getAttribute("aria-pressed") === "true";
function setPaused(p) {
  pauseButton.setAttribute("aria-pressed", String(p));
  pauseButton.textContent = p ? "Resume" : "Pause";
  document.getElementById("paused").hidden = !p;
  if (gameReady) set_paused(p);
}
pauseButton.addEventListener("click", () => setPaused(!paused()));
document.getElementById("paused").addEventListener("click", () => setPaused(false));

document.getElementById("restart").addEventListener("click", () => {
  if (!gameReady) return;
  // Sending a mod again restarts it: what it spawned goes, and it starts
  // over from its `Startup` systems.
  reset_game();
  for (const name of running) load_mod(name, files.get(name).model.getValue());
  setPaused(false);
  document.getElementById("game").focus();
});

const muteButton = document.getElementById("mute");
function setMuted(m) {
  muteButton.setAttribute("aria-pressed", String(!m));
  muteButton.textContent = m ? "Sound off" : "Sound on";
  localStorage.setItem(STORAGE + "muted", String(m));
  if (gameReady) set_muted(m);
}
const muted = () => muteButton.getAttribute("aria-pressed") !== "true";
setMuted(localStorage.getItem(STORAGE + "muted") === "true");
muteButton.addEventListener("click", () => setMuted(!muted()));

document.getElementById("fullscreen").addEventListener("click", () => {
  const box = document.querySelector(".play-canvas");
  if (document.fullscreenElement) document.exitFullscreen();
  else box.requestFullscreen?.().then(() => document.getElementById("game").focus());
});

// The split between the editor and the game, dragged or moved with the
// arrow keys; remembered.
const play = document.querySelector(".play");
const split = document.getElementById("split");
function setSplit(fraction) {
  const f = Math.min(0.8, Math.max(0.2, fraction));
  play.style.setProperty("--left", `${f}fr`);
  play.style.setProperty("--right", `${1 - f}fr`);
  split.setAttribute("aria-valuenow", String(Math.round(f * 100)));
  localStorage.setItem(STORAGE + "split", String(f));
}
setSplit(Number(localStorage.getItem(STORAGE + "split")) || 0.5);
split.addEventListener("pointerdown", (e) => {
  split.setPointerCapture(e.pointerId);
  const move = (ev) => {
    const box = play.getBoundingClientRect();
    setSplit((ev.clientX - box.left) / box.width);
  };
  split.addEventListener("pointermove", move);
  split.addEventListener("pointerup", () => split.removeEventListener("pointermove", move), { once: true });
});
split.addEventListener("keydown", (e) => {
  const now = Number(split.getAttribute("aria-valuenow")) / 100;
  if (e.key === "ArrowLeft") setSplit(now - 0.05);
  if (e.key === "ArrowRight") setSplit(now + 0.05);
});

function onGameEvent(json) {
  const event = JSON.parse(json);
  if (event.type === "bindings") {
    client.notify("oxeon/setBindings", { text: event.text });
    return;
  }
  if (event.type === "log") {
    const [label, kind] = LOG_STYLES[event.level] ?? ["", ""];
    const many = running.size > 1 ? `${event.name}: ` : "";
    log(`${label ? `${label} ` : ""}${many}${event.text}`, kind);
    return;
  }
  const file = files.get(event.name);
  if (event.type === "loaded") {
    log(`✓ ${event.name} running (${event.systems.join(", ") || "no systems"})`, "ok");
    // Functions the compiler skipped (the rest runs without them).
    for (const note of event.notes ?? []) log(withLocations(note), "warn");
    if (file) file.status = "ok";
  } else if (event.type === "compile_failed") {
    const kept = event.kept_previous ? " (the previous version keeps running)" : "";
    log(withLocations(`✗ ${event.name} doesn't compile${kept}:\n  ${event.errors.join("\n  ")}`), "error");
    if (file) file.status = "error";
  } else if (event.type === "failed") {
    // A system failing every frame is shown once, and when it stops.
    const system = `\`${event.system}\``;
    if (event.action === "skip" && event.in_a_row === 1) {
      log(`✗ ${event.name}: ${system} failed: ${event.error}`, "error");
    } else if (event.action === "disable_system") {
      log(`✗ ${event.name}: ${system} stopped after failing ${event.in_a_row} times in a row: ${event.error}`, "error");
    } else if (event.action === "disable_mod") {
      log(`✗ ${event.name} stopped: ${system} ${event.error}`, "error");
    }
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

// The mods from last time; examples added since then join them once.
// (Visitors from before this list was kept had the first three.)
const seen = stored("examples-seen", stored("files", null) ? ["ship.ox", "orbit.ox", "rain.ox"] : null);
const names = stored("files", null) ?? TEMPLATES;
for (const name of TEMPLATES) {
  if (seen !== null && !seen.includes(name) && !names.includes(name)) names.unshift(name);
}
localStorage.setItem(STORAGE + "examples-seen", JSON.stringify(TEMPLATES));
for (const name of names) {
  const template = TEMPLATES.includes(name) ? await templateText(name) : NEW_MOD;
  addFile(name, localStorage.getItem(STORAGE + name) ?? template, template);
}
saveNames();
const shared = await openShared();
if (!shared) select(files.keys().next().value ?? null);
// A link opened while the page is open only changes the hash.
window.addEventListener("hashchange", () => openShared());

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
set_paused(paused());
set_muted(muted());
document.getElementById("loading").hidden = true;
syncGame();
