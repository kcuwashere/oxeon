//! What a program's children (`std::process::Command`) get of the host's
//! environment: nothing of it but the variables the program was granted
//! (`env`), a fixed `PATH` ([`child_path`]) that the program can't change,
//! and on Windows `SystemRoot`, without which much of Windows fails. The
//! variables a program may not set for a child ([`variable_refused`]) are
//! here too, so the runtime and the docs read one list.
//!
//! A child runs outside the sandbox, so none of this is the boundary:
//! a granted tool that runs commands of its own (`make`, `git`, `cargo`)
//! with a folder the program may write can be made to run the program's
//! code through files in it (a `Makefile`, `.git/config`, `build.rs`). The
//! list keeps a program from turning a tool it was granted into one that
//! loads code it chooses by variables alone.

/// The folders a child's `PATH` lists, for the commands a granted tool runs
/// in turn: the system's own, which the program can't write (a `process`
/// grant is refused with an `fs` grant that could). Not the host's `PATH`,
/// which often lists folders of the user's own (`~/.cargo/bin`, `~/bin`, a
/// project's `node_modules/.bin`) that a program granted one of them could
/// fill. (A command granted by name is found on the host's `PATH`, once,
/// before the program runs, and refused if it's in such a folder.)
pub fn child_path_dirs() -> Vec<std::path::PathBuf> {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        vec![
            root.join("System32"),
            root.clone(),
            root.join(r"System32\Wbem"),
            root.join(r"System32\WindowsPowerShell\v1.0"),
        ]
    } else {
        // Not `/usr/local/bin` or `/opt/homebrew/bin`: their entries are
        // often links into folders of the user's own (Homebrew's cellar,
        // `~/.local`), which no check here follows.
        ["/usr/bin", "/bin"].map(std::path::PathBuf::from).to_vec()
    }
}

/// [`child_path_dirs`] as a `PATH` value.
pub fn child_path() -> std::ffi::OsString {
    std::env::join_paths(child_path_dirs()).unwrap_or_default()
}

/// The variables a child is given besides those granted and `PATH`: on
/// Windows `SystemRoot` (the host's), which sockets and much else need.
pub fn child_base_env() -> Vec<(String, std::ffi::OsString)> {
    if cfg!(windows) {
        std::env::var_os("SystemRoot")
            .map(|v| vec![("SystemRoot".to_owned(), v)])
            .unwrap_or_default()
    } else {
        Vec::new()
    }
}

/// Variables a program may not set for a child, by name (without case):
/// each has the child, or a program it runs, load or run code it names, or
/// read configuration that can, from a place the program chooses.
pub const REFUSED_VARIABLES: &[&str] = &[
    // Where programs are found.
    "PATH",
    "PATHEXT",
    "COMSPEC",
    // Shells.
    "BASH_ENV",
    "ENV",
    "SHELL",
    "SHELLOPTS",
    "BASHOPTS",
    "PS4",
    "PROMPT_COMMAND",
    "IFS",
    // Configuration read from the home folder (`.gitconfig`, `.ssh/config`,
    // `.npmrc`, `.cargo/config.toml`).
    "HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "XDG_CONFIG_HOME",
    "XDG_CONFIG_DIRS",
    // Commands that tools run.
    "EDITOR",
    "VISUAL",
    "PAGER",
    "MANPAGER",
    "LESSOPEN",
    "LESSCLOSE",
    "BROWSER",
    "SSH_ASKPASS",
    "SUDO_ASKPASS",
    "MAKEFILES",
    "MAKEFLAGS",
    "MFLAGS",
    // Interpreters.
    "NODE_OPTIONS",
    "NODE_PATH",
    "PYTHONPATH",
    "PYTHONHOME",
    "PYTHONSTARTUP",
    "PYTHONUSERBASE",
    "PYTHONBREAKPOINT",
    "PYTHONPYCACHEPREFIX",
    "PYTHONINSPECT",
    "PERL5OPT",
    "PERL5LIB",
    "PERLLIB",
    "PERL5DB",
    "RUBYOPT",
    "RUBYLIB",
    "LUA_INIT",
    "LUA_PATH",
    "LUA_CPATH",
    "JAVA_TOOL_OPTIONS",
    "_JAVA_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "CLASSPATH",
    // Rust's tools.
    "RUSTC",
    "RUSTDOC",
    "RUSTC_WRAPPER",
    "RUSTC_WORKSPACE_WRAPPER",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "CARGO_HOME",
    // Libraries loaded by name (glibc's converters, OpenSSL's engines,
    // toolkits' modules).
    "GCONV_PATH",
    "OPENSSL_CONF",
    "OPENSSL_ENGINES",
    "OPENSSL_MODULES",
    "GIO_EXTRA_MODULES",
    "GTK_PATH",
    "GTK_MODULES",
    "QT_PLUGIN_PATH",
    "GST_PLUGIN_PATH",
    "GST_PLUGIN_SYSTEM_PATH",
];

/// Families refused by how their names start: the dynamic loader's
/// (`LD_PRELOAD`, `DYLD_INSERT_LIBRARIES`), Git's (`GIT_CONFIG_*`,
/// `GIT_SSH_COMMAND`, `GIT_EXEC_PATH`), Bash's exported functions, npm's
/// configuration (`script-shell`), and Cargo's that name programs
/// (`CARGO_BUILD_RUSTC_WRAPPER`, `CARGO_TARGET_<triple>_LINKER`).
pub const REFUSED_PREFIXES: &[&str] = &[
    "LD_",
    "DYLD_",
    "GIT_",
    "BASH_FUNC_",
    "NPM_CONFIG_",
    "CARGO_BUILD_",
    "CARGO_TARGET_",
];

/// Whether `key` can't name a variable: empty, or with `=` or NUL in it
/// (as `std::env::set_var` refuses). `A=B` set to `c` would give the child
/// `A=B=c`, a variable `A` that no check saw.
pub fn key_invalid(key: &str) -> bool {
    key.is_empty() || key.contains(['=', '\0'])
}

/// Whether a program may not remove `key` from a child's environment: the
/// fixed `PATH` and Windows' `SystemRoot`, which it always gets (a shell
/// with no `PATH` looks in a default one ending in `.`).
pub fn removal_refused(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    key == "PATH" || key == "SYSTEMROOT"
}

/// Whether a program may not set `key` for a child (see
/// [`REFUSED_VARIABLES`]). `CARGO_TARGET_DIR` is allowed: where Cargo
/// builds, not what it runs.
pub fn variable_refused(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    if key == "CARGO_TARGET_DIR" {
        return false;
    }
    REFUSED_VARIABLES.contains(&key.as_str()) || REFUSED_PREFIXES.iter().any(|p| key.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refused_variables() {
        for key in [
            "LD_PRELOAD",
            "ld_preload",
            "DYLD_INSERT_LIBRARIES",
            "PATH",
            "Path",
            "BASH_ENV",
            "ENV",
            "NODE_OPTIONS",
            "PYTHONSTARTUP",
            "GIT_CONFIG_COUNT",
            "GIT_SSH_COMMAND",
            "PERL5OPT",
            "PYTHONPATH",
            "EDITOR",
            "PAGER",
            "RUBYOPT",
            "HOME",
            "RUSTC_WRAPPER",
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER",
            "BASH_FUNC_ls%%",
        ] {
            assert!(variable_refused(key), "{key}");
        }
        for key in ["LANG", "TERM", "CARGO_TARGET_DIR", "RUST_LOG", "NO_COLOR"] {
            assert!(!variable_refused(key), "{key}");
        }
    }

    #[test]
    fn invalid_keys() {
        for key in ["", "NODE_OPTIONS=--require=x.js", "A\0B", "=C:"] {
            assert!(key_invalid(key), "{key:?}");
        }
        assert!(!key_invalid("LANG"));
        assert!(removal_refused("Path") && removal_refused("SystemRoot"));
        assert!(!removal_refused("HOME"));
    }

    #[test]
    fn child_path_is_absolute() {
        let dirs = child_path_dirs();
        assert!(!dirs.is_empty() && dirs.iter().all(|d| d.is_absolute()));
    }
}
