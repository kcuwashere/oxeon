# oxeon-runtime notes

Short map of the parts that changed most; read the module docs for the rest.

## `process.rs` (`std::process::Command`, the `oxeon_process` host module)

- Grants: `resolve_grants` (called by `native.rs` `instantiate_program`, before anything runs) finds each bare name on the host's `PATH` once (absolute folders only) and refuses a program in, or reached through, a writable `fs` folder (links followed), and any `process` grant with a writable folder holding `oxeon_host::child::child_path_dirs()`. `ProcessState::new` takes the resolved list; `program` only matches names, never looks anything up.
- Children's environment: `spawn` clears it, then the granted `env` variables, `child_base_env` (Windows' `SystemRoot`) and the fixed `PATH`, then the program's changes. What a program may not set is `oxeon_host::child::variable_refused` (one list for the runtime and the docs); errno `DENIED_VARIABLE` (1002), explained in `std.ox`'s `process::error`.
- `current_dir`: `host_dir` uses `Sandbox::resolve_followed` (as `std::fs` names it: no absolute path, `..` or `\`), canonicalizes, and checks the result is still in a granted folder (links out refused, `DENIED_DIR` 1003).
- Output: `Held` counts every `Entry::Read` against one allowance (`room_held`, the program's memory) until `take` drops it; `read_all` stops the child when it's used up (ENOMEM).
- Editor plugins (`OsGrants::plugin`, `PluginBounds`): `ProcessState.plugin`; `spawn` defaults `current_dir` to the plugin's folder, never inherits input, sets `GIT_TERMINAL_PROMPT=0`; `wait` polls (`wait_within`), pipe reads/writes and `wait_output`'s reads run on a thread (`within`) and on timeout kill the child (`owners`: pipe handle to child, weak) and return ETIMEDOUT (73, `TimedOut`). `net.rs` does the same for sockets: `timeout` caps every socket timeout, `connect_within`/`accept_within` (plugin listeners are non-blocking), `to_addrs` bounds lookups, `reachable` drops non-public addresses a name resolved to (`plugin_may_reach`, `is_public_ip` in `lib.rs`), `reserved` refuses the editor's ports.
- Tests: unit tests in `process.rs` (grants, `current_dir`, held output, plugin bounds) and `net.rs` (plugin bounds); `oxeon-cli/tests/process.rs` runs `oxeon` itself as the child, granted by its path (a bare `oxeon` isn't on the host's `PATH` in tests); std_survey rows grant `rustc` by its sysroot path.
- Adding a refused variable: `REFUSED_VARIABLES`/`REFUSED_PREFIXES` in `oxeon-host/src/child.rs`, a case in its test, and `website/content/docs/capabilities.md` if it's one worth naming.
