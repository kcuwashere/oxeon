// Tokenizes Oxeon code with VS Code's TextMate engine and checks scopes.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import textmate from "vscode-textmate";
import oniguruma from "vscode-oniguruma";

const here = dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);
const wasm = readFileSync(join(dirname(require.resolve("vscode-oniguruma")), "onig.wasm"));
await oniguruma.loadWASM(wasm.buffer);

const registry = new textmate.Registry({
  onigLib: Promise.resolve({
    createOnigScanner: (patterns) => new oniguruma.OnigScanner(patterns),
    createOnigString: (s) => new oniguruma.OnigString(s),
  }),
  loadGrammar: async (scopeName) => {
    const files = {
      "source.oxeon": "oxeon.tmLanguage.json",
      "markdown.oxeon.codeblock": "oxeon.markdown.tmLanguage.json",
    };
    if (files[scopeName]) {
      return textmate.parseRawGrammar(readFileSync(join(here, "../syntaxes", files[scopeName]), "utf8"), files[scopeName]);
    }
    if (scopeName === "text.html.markdown") {
      // Stand-in for VS Code's Markdown grammar, which isn't available here:
      // enough to host the injection.
      return textmate.parseRawGrammar(
        JSON.stringify({ scopeName, patterns: [{ match: ".+", name: "meta.paragraph.markdown" }] }),
        "markdown.json",
      );
    }
    return null;
  },
  getInjections: (scopeName) => (scopeName === "text.html.markdown" ? ["markdown.oxeon.codeblock"] : undefined),
});
const grammar = await registry.loadGrammar("source.oxeon");

/** Returns [text, scopes] pairs for every token in `source`. */
function tokenize(source, using = grammar) {
  let state = textmate.INITIAL;
  const tokens = [];
  for (const line of source.split("\n")) {
    const result = using.tokenizeLine(line, state);
    for (const t of result.tokens) {
      const text = line.slice(t.startIndex, t.endIndex);
      if (text.trim() !== "") tokens.push([text, t.scopes]);
    }
    state = result.ruleStack;
  }
  return tokens;
}

/** Asserts that the first token with exactly `text` has `scope` among its scopes. */
function expectScope(source, text, scope) {
  const token = tokenize(source).find(([t]) => t === text);
  assert.ok(token, `no token ${JSON.stringify(text)} in ${JSON.stringify(source)}`);
  assert.ok(
    token[1].includes(scope),
    `${JSON.stringify(text)} has scopes ${token[1].join(" ")}, expected ${scope}`,
  );
}

test("function declarations and calls", () => {
  expectScope("fn regen(time: Res<Time>) {}", "regen", "entity.name.function.oxeon");
  expectScope("fn regen() {}", "fn", "storage.type.function.oxeon");
  expectScope("let r = add_offset(5);", "add_offset", "entity.name.function.oxeon");
  expectScope("x.collect::<Vec<u8>>()", "collect", "entity.name.function.oxeon");
});

test("types, primitives and constants", () => {
  expectScope("struct Vec2 { x: f32 }", "Vec2", "entity.name.type.oxeon");
  expectScope("let q: Query<&Regen>;", "Query", "entity.name.type.oxeon");
  expectScope("let x: u64 = 0;", "u64", "entity.name.type.primitive.oxeon");
  expectScope("const MAX_PLAYERS: usize = 16;", "MAX_PLAYERS", "constant.other.caps.oxeon");
  expectScope("fn f<T>(x: T) {}", "T", "entity.name.type.oxeon");
});

test("chars versus lifetimes", () => {
  expectScope("let c = 'x';", "'x'", "string.quoted.single.char.oxeon");
  expectScope("fn f<'a>(x: &'a str) {}", "a", "storage.modifier.lifetime.oxeon");
  expectScope("'search: loop {}", "search", "storage.modifier.lifetime.oxeon");
});

test("comments nest", () => {
  const tokens = tokenize("/* outer /* inner */ still comment */ fn");
  const still = tokens.find(([t]) => t.includes("still"));
  assert.ok(still[1].includes("comment.block.oxeon"));
  expectScope("/* a /* b */ c */ fn x() {}", "fn", "storage.type.function.oxeon");
  expectScope("/// docs", "/// docs", "comment.line.documentation.oxeon");
});

test("macros and attributes", () => {
  expectScope('format!("{x}")', "format", "entity.name.function.macro.oxeon");
  expectScope('format!("{x} {y:?}")', "{y:?}", "meta.interpolation.oxeon");
  expectScope("#[derive(Component, Reflect)]", "derive", "entity.name.function.attribute.oxeon");
  expectScope("macro_rules! square {}", "square", "entity.name.function.macro.oxeon");
});

test("embedded WAT", () => {
  const src = "unsafe {\n    wat! {\n        (local.get {x})\n        i32.popcnt\n        (local.set {result})\n    }\n}";
  expectScope(src, "local.get", "support.function.instruction.wat");
  expectScope(src, "i32.popcnt", "support.function.instruction.wat");
  expectScope(src, "x", "variable.other.oxeon");
  // The WAT block ends at its own `}`, so Oxeon highlighting resumes after it.
  const tokens = tokenize(src + "\nfn after() {}");
  const after = tokens.find(([t]) => t === "after");
  assert.ok(!after[1].includes("meta.embedded.block.wat"));
});

test("raw strings", () => {
  // A quote inside the raw string doesn't end it; `fn` after it is still code.
  const src = 'let s = r#"say "hi" now"#; fn after() {}';
  const tokens = tokenize(src);
  const inner = tokens.find(([t]) => t.includes("hi"));
  assert.ok(inner[1].includes("string.quoted.double.raw.oxeon"), inner[1].join(" "));
  expectScope(src, "after", "entity.name.function.oxeon");
  expectScope('br##"a "# b"##; fn x() {}', "x", "entity.name.function.oxeon");
});

test("numbers", () => {
  expectScope("1_000u32", "1_000u32", "constant.numeric.integer.decimal.oxeon");
  expectScope("0xFF", "0xFF", "constant.numeric.integer.hexadecimal.oxeon");
  expectScope("2.0e-3f32", "2.0e-3f32", "constant.numeric.float.oxeon");
});

test("every example file tokenizes, and code after it is not stuck in a string or comment", () => {
  const root = join(here, "../../../examples");
  const files = [];
  const walk = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (entry.name.endsWith(".ox")) files.push(path);
    }
  };
  walk(root);
  assert.ok(files.length >= 15);
  for (const file of files) {
    const tokens = tokenize(readFileSync(file, "utf8") + "\nfn sentinel() {}");
    const sentinel = tokens.find(([t]) => t === "sentinel");
    assert.deepEqual(sentinel[1], ["source.oxeon", "entity.name.function.oxeon"], file);
  }
});

test("```oxeon fences in Markdown are highlighted as Oxeon", async () => {
  const markdown = await registry.loadGrammar("text.html.markdown");
  const doc = [
    "Some prose with fn inside.",
    "",
    "```oxeon",
    "fn regen(q: Query<&Regen>) {}",
    "```",
    "",
    "~~~ox",
    "struct Health(f32);",
    "~~~",
    "",
    "```rust",
    "fn not_oxeon() {}",
    "```",
    "fn after_fences() {}",
  ].join("\n");
  const tokens = tokenize(doc, markdown);
  const scopesOf = (text) => tokens.find(([t]) => t === text)?.[1] ?? [];

  assert.ok(scopesOf("regen").includes("entity.name.function.oxeon"), scopesOf("regen").join(" "));
  assert.ok(scopesOf("regen").includes("meta.embedded.block.oxeon"));
  assert.ok(scopesOf("Health").includes("entity.name.type.oxeon"), "~~~ox fences work too");
  // Other languages' fences and text after the fences are left alone.
  assert.ok(!tokens.some(([t, s]) => t.includes("not_oxeon") && s.includes("source.oxeon")));
  assert.ok(!tokens.some(([t, s]) => t.includes("after_fences") && s.includes("source.oxeon")));
  assert.ok(!tokens.some(([t, s]) => t.includes("prose") && s.includes("source.oxeon")));
});
