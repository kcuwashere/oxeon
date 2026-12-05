# Diagnostics: plan

How Oxeon's errors and warnings become as useful as Rust's: every mistake reported, once, at its cause, with what to do about it, in Rust's words and with Rust's codes. This is a plan; the roadmap tracks it in M2 (what the compiler checks) and M6 (how it's shown).

## Where things stand

`oxeon_diagnostics::Diagnostic` already has what good diagnostics need: a primary span, secondary labels, notes, help, an error code and machine-applicable fixes. The CLI renders them as rustc does, and the language server sends them, with fixes as quick fixes. What's missing is mostly in how the compiler uses them.

A survey of common mistakes (December 2026) found:

**Mistakes that aren't reported.**

- **Borrow errors are hidden by anything else.**
  - Any type error anywhere in the program suppresses all borrow checking.
  - A function code generation can't compile yet (an unknown method, an unsupported construct) isn't borrow-checked at all.
  - So `v.push(3)` on a `v` that isn't `mut`, a use after a move, and a conflicting borrow all go unreported in a file with an unrelated mistake.
- **Unknown names and methods in a single file are only notes.** A mod may name what its game provides, so `undefined_name + 1` and `"a".foo()` aren't errors: the function is just "not compiled to WebAssembly yet", which stops `oxeon run` later with a less clear message. That holds even for methods on `str` or `Vec`, which no game can add.
- **Missing checks:**
  - calling something that isn't a function (`let b = 5; b();`, E0618);
  - integer literals out of range (`let d: u8 = 300;`, Rust's deny-by-default `overflowing_literals`);
  - a function returning a reference without saying from which parameter (E0106, with lifetimes).

**Errors that don't point at the cause.**

- **Few secondary labels.** Labels appear once in the type checker and twice in the borrow checker. Rust's messages tell more:
  - a mismatched type shows where the expected type came from (the annotation, the first `if` branch, the parameter in the function's signature);
  - a wrong number of arguments shows the function's definition;
  - a borrow error shows where the value was borrowed or moved, and where it's used later.
- **Parse errors land after the mistake.**
  - A missing `;` is reported at the next line's first token, not right after the expression.
  - An unclosed `{` is reported at the end of the file, not at the brace.

**Errors that cascade or mislead.**

- **Cascades:** an `if` without `else` where a value is expected gives two mismatched-type errors, where Rust gives one (E0317).
- **Wrong advice:** `r + 1` on a `Result` suggests implementing `Add` for `Result`, which can't be done (a foreign trait for a foreign type). The fix is `r? + 1` or handling the `Err`.
- **Suggestions are rare:**
  - Typos in methods and fields get "a similar name" help, which works well.
  - Rust's common conversions don't: `.to_string()` for a `&str` where a `String` is expected, `2.0` for an integer in float arithmetic, `mut`, `.clone()` after a move, `&`.

**Presentation.**

- **Error codes in the CLI** (done): `error[E0308]: ..`, rustc's codes for every mistake Oxeon had its own name for when rustc has one (mismatched types, moves, the borrow conflicts, `mut`, fields, argument counts, ..); Oxeon's own (`os_in_mod`, `system_wont_run`, `overflowing_literals`) aren't shown.
- **Rust's summary** (done): ``error: could not compile `app` (bin "app") due to 4 previous errors; 1 warning emitted`` for a package, `error: aborting due to 4 previous errors` for a file.
- **Codes are explained** (done): `oxeon explain E0308` prints a code's explanation (what's wrong, an example, the fix), `oxeon check` ends by pointing to it as rustc does, and the site's error index lists them all, from one source per code in `crates/oxeon-diagnostics/errors/`. A test checks that every code the compiler gives has one, that its example gives that code, and that the fixed example checks.
- **The editor gets what the terminal shows** (done but for the first):
  - The language server folds notes and help into the message.
  - It sends labels as related information (in another of the program's files, there).
  - It links each code it can explain to its section of the error index (`codeDescription`).

**Tests of what a user sees** (done): `crates/oxeon-cli/tests/ui/` holds files whose whole rendered `oxeon check` output is compared exactly with the `.stderr` beside each (`OXEON_BLESS=1` rewrites them). Labels are drawn as rustc draws them, beside the underline or hanging below it; similar names are found as rustc finds them; and a borrow by a format macro (`println!("{:?}", v)`) points at the argument, as rustc's do (done).

## Principles

1. **Never silent.** A mistake is reported, whatever else is wrong. Checking goes as far as it can: a function that type-checks is borrow-checked even when another doesn't, and code generation's limits never hide the language's errors.
2. **Once, at the cause.** One error per mistake, at the place to change, with labels for the places that explain it. Errors that only follow from an earlier one are dropped.
3. **Say what to do.** Help that names the fix, and a machine-applicable fix (an edit) where there's one obvious change. Never advice that can't be followed.
4. **Rust's words and codes.** The same message, code and suggestion as rustc where the mistake is the same, so Rust's documentation, search results and habits apply. Oxeon's own codes (sandbox, mods, capabilities) are named and explained the same way.
5. **The same everywhere.** The CLI, the language server, the playground and the game's `ModReport` show the same diagnostics, with everything the terminal shows.
6. **Tested as seen.** Each diagnostic has a test of its whole rendered output.

## 1. Report every mistake

- **Per-function stages, as rustc does.**
  - Type checking goes on past an error in another item.
  - The borrow checker runs on every function that type-checked, whatever other functions have.
  - Errors in one function never hide another's.
- **Borrow-check what can't be compiled yet.** MIR is built for the borrow checker even where code generation will then refuse a construct. Only constructs MIR itself can't represent skip it, and they say so as an error naming the construct, not a note about the function.
- **Unknown methods on the prelude's types are errors everywhere** (E0599): a game can't add methods to `str`, `Vec` or numbers. Unknown names in a lone file stay notes only when there are no game bindings to check against. `oxeon check` looks for `oxeon-bindings.ox` as the language server does, and is strict when it finds it.
- **New checks:**
  - E0618, calling something that isn't a function;
  - `overflowing_literals`, a deny lint;
  - E0317, `if` without `else` in a value position, as one error;
  - E0106, a missing lifetime specifier (done).

## 2. Point at the cause

- **Mismatched types (E0308):**
  - a label on what made the type expected: the annotation, the first branch, the signature's parameter or return type;
  - "arguments to this function are incorrect" on the call.
- **Argument count (E0061):** a label on the function's definition, and which argument is missing or extra.
- **Borrow errors:** Rust's three labels.
  - E0382: where the value moved, why (into a call, a variable, a closure), and where it's used again;
  - E0502/E0499: where the other borrow starts and where it's used later;
  - E0596: the binding to make `mut`.
- **Parsing:**
  - "expected `;`" right after the expression, with a fix inserting it;
  - an unclosed delimiter labelled at its opening, and a mismatched closing one at both ends (rustc's "unclosed delimiter" / "mismatched closing delimiter").
- **Unsupported constructs:** a note about something code generation can't do yet points at the construct (the method call, the pattern), not just the function's name.

## 3. Say what to do

Each becomes help with a fix, as rustc's:

- `"text"` where a `String` is expected: `.to_string()`;
- an integer literal in float arithmetic: `2.0`;
- a numeric mismatch: `as`, or `.into()` where lossless;
- `&`/`*` for a reference mismatch;
- `mut` for E0596 and E0384;
- `.clone()` after a move, where the type is `Clone`;
- missing match arms (E0004), inserted;
- missing struct fields (E0063), inserted with placeholders;
- `?` or a `match` for a `Result` or `Option` used as its value, instead of the operator-trait note;
- imports for names defined elsewhere (done in packages; also for the prelude's `std` paths).

Notes that can't be followed are removed: an operator note only suggests implementing the trait for a type of the program's own.

## 4. Fewer cascades

- **An error type.** An expression whose type is already wrong gets an "error" type that unifies with everything, so mistakes it causes further on aren't reported.
- **One error per span**, keeping the first.
- **Parser recovery** at statement and item boundaries, so one missing token doesn't turn the rest of the file into errors (and the rest still gets checked).

## 5. Presentation

- **Codes in the CLI:** `error[E0308]: mismatched types`, with ``error: could not compile `app` (bin) due to 4 previous errors; 1 warning emitted``. Colors as rustc's.
- **Explanations.**
  - `oxeon explain E0308` prints the code's explanation.
  - An error index on oxeon.dev lists every code with an example and the fix.
  - Both come from one source per code, under `crates/oxeon-diagnostics/errors/` (in a crate, so an installed `oxeon` has them), which the tests check each code against (done).
- **Language server:**
  - labels as `relatedInformation`;
  - each code with a `codeDescription` link to its page;
  - notes and help as rust-analyzer shows them;
  - every fix as a quick fix (fixes already are).
- **Mods:** `ModReport::CompileFailed` carries the diagnostics, not just rendered text, so a game's own UI can show them (done: `diagnostics`, with the `source` their spans are in).

## 6. Tests

- **UI tests, as rustc's.**
  - `tests/ui/*.ox` with the expected rendered output in `.stderr` files, compared exactly.
  - `cargo test` checks them, and an environment variable rewrites them after an intended change.
  - Each diagnostic gets one.
- **A corpus of common mistakes.** The survey above, and mistakes from the book's readers and the playground, checked against what rustc says for the same Rust code. The test notes where Oxeon's message differs, until it doesn't.

## Order

1. UI tests, so each step after it is tested as seen; error codes and Rust's summary in the CLI (done).
2. Per-function stages, and borrow-checking what can't be compiled yet (done: what the file doesn't define is opaque to the borrow checker; MIR that can't be built at all still skips its function).
3. Labels for mismatched types, argument counts and the three borrow errors (done: the annotation, return type, parameter, field and first branch; the function's definition; where a value is borrowed or moved, and where a borrow is used later).
4. The error type, and one error per span.
5. Parser: missing `;`, unclosed and mismatched delimiters, recovery (done: recovery at item boundaries was there).
6. Fixes for the common conversions, `mut`, `.clone()`, match arms and struct fields; removing advice that can't be followed (done, each fix tested by compiling what it makes).
7. Unknown methods on the prelude's types as errors (done, `str`'s included); strict lone files when bindings are found.
8. E0618, `overflowing_literals`, E0317 (done; `overflowing_literals` only for a literal whose type something decided, not one defaulted to `i32`).
9. `oxeon explain` and the error index; the language server's related information and links (done).
10. Diagnostics in `ModReport` (done).
