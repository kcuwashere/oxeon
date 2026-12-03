# oxeon-standalone

The runner `oxeon build` puts Oxeon programs on: the sandbox and Wasmtime, without the compiler. A built executable is this binary with the program appended, its code compiled ahead of time, so it starts without compiling.

```sh
cargo install oxeon-cli oxeon-standalone
oxeon build                 # write target/<name>, on oxeon-standalone
```

`oxeon build` finds it next to `oxeon` (or takes `--runner <path>`) and needs the same version of both. Without it, an executable is a copy of `oxeon`, compiler included.

The compiled code runs on any machine of the platform it was built on. Run by itself, `oxeon-standalone` says what it is and exits.
