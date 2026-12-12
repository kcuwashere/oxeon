//! What `Oxeon.toml` may contain, with docs: for editors (completion,
//! hover) and for checks beyond its structure (names, capabilities, sizes).

/// A table of `Oxeon.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Table {
    pub name: &'static str,
    pub doc: &'static str,
    /// Its keys. Empty for `[dependencies]`, whose keys are names.
    pub keys: &'static [Key],
}

/// A key of a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub name: &'static str,
    pub doc: &'static str,
    /// What a completion inserts after `name = `.
    pub snippet: &'static str,
}

/// Every table, in the order a file usually has them.
pub const TABLES: &[Table] = &[
    Table {
        name: "package",
        doc: "The package: its name and details. A package has `src/main.ox` (a program), `src/lib.ox` (a library), or both.",
        keys: &[
            Key {
                name: "name",
                doc: "The package's name: letters, digits, `-` and `_`, starting with a letter. Code uses it with `-` as `_` (`my-lib` is `my_lib`).",
                snippet: "\"$1\"",
            },
            Key {
                name: "version",
                doc: "Its version, like `\"0.1.0\"`.",
                snippet: "\"${1:0.1.0}\"",
            },
            Key {
                name: "description",
                doc: "What it is, in a sentence.",
                snippet: "\"$1\"",
            },
            Key {
                name: "authors",
                doc: "Who wrote it.",
                snippet: "[\"$1\"]",
            },
            Key {
                name: "license",
                doc: "Its license, as an SPDX expression: `\"MIT OR Apache-2.0\"`.",
                snippet: "\"$1\"",
            },
            Key {
                name: "kind",
                doc: "What it's compiled as: `\"program\"` (the default) or `\"mod\"`, code a game loads, which can't reach the operating system (`std::fs`, `std::env`, `std::net`, threads, processes, standard input and output, the clock).",
                snippet: "\"$1\"",
            },
            Key {
                name: "experimental",
                doc: "Experimental features its code uses, as `#![feature(..)]` enables them. They also apply to the programs that depend on it.",
                snippet: "[\"$1\"]",
            },
        ],
    },
    Table {
        name: "dependencies",
        doc: "Packages this one uses, by the name its code calls them: `physics = { path = \"../physics\" }`, or from a git repository, `semver = { git = \"https://..\", tag = \"v1.0\" }` (locked to a commit in `Oxeon.lock`). Each is a crate of its own, and must have a `src/lib.ox`.",
        keys: &[],
    },
    Table {
        name: "extensions",
        doc: "Host extensions this package's code uses, by name: `sqlite = { path = \"../oxeon-ext-sqlite\" }`, or from a git repository, `sqlite = { git = \"https://..\", tag = \"v0.1.0\" }` (locked in `Oxeon.lock`). Each is a Rust crate with `[package.metadata.oxeon] extension = \"<name>\"` and its Oxeon source in `oxeon/<name>.ox`. Code uses it as `ext::sqlite`; the sandbox grants it with `allow = [\"ext:sqlite\"]`. Built programs run on a runner with the extensions, which `oxeon` builds with Cargo.",
        keys: &[],
    },
    Table {
        name: "workspace",
        doc: "Packages built together, sharing one `target` folder. In the workspace's folder, commands work on every member.",
        keys: &[
            Key {
                name: "members",
                doc: "The packages' folders, relative to this file. A last `*` stands for every folder with an `Oxeon.toml` in it: `\"crates/*\"`.",
                snippet: "[\"$1\"]",
            },
            Key {
                name: "exclude",
                doc: "Folders `members` matches that aren't members.",
                snippet: "[\"$1\"]",
            },
        ],
    },
    Table {
        name: "sandbox",
        doc: "How `oxeon run` and built programs run: their limits and what they may do. In a workspace, it applies to members without their own.",
        keys: &[
            Key {
                name: "fuel",
                doc: "Roughly, how many instructions a call may run before it's stopped, or `\"unlimited\"` for a program that runs until it's done (a server, a service). Default: 10 000 000.",
                snippet: "${1:10_000_000}",
            },
            Key {
                name: "max_memory",
                doc: "The most memory it may use: bytes, or a size like `\"16MiB\"` (KiB, MiB, GiB), up to 4 GiB. Default: 64 MiB.",
                snippet: "\"${1:16MiB}\"",
            },
            Key {
                name: "seed",
                doc: "Seed for random numbers, so that a run can be repeated. Default: a new one each run.",
                snippet: "${1:42}",
            },
            Key {
                name: "allow",
                doc: "Only these capabilities. The others are denied.",
                snippet: "[\"$1\"]",
            },
            Key {
                name: "deny",
                doc: "These capabilities are denied.",
                snippet: "[\"$1\"]",
            },
            Key {
                name: "env",
                doc: "The environment variables a program can read (`std::env::var`), by name.",
                snippet: "[\"$1\"]",
            },
            Key {
                name: "fs",
                doc: "The directories a program can use (`std::fs`), relative to this file: `read` for reading, `write` for reading and writing.",
                snippet: "{ read = [\"$1\"] }",
            },
            Key {
                name: "net",
                doc: "Where a program can connect or send (`std::net::TcpStream`, `UdpSocket::send_to`) and listen or bind (`std::net::TcpListener`, `UdpSocket::bind`): `connect` and `listen` list `host:port`, or `host:*` for any port. A name is granted as itself, an address only as itself.",
                snippet: "{ connect = [\"${1:example.com:80}\"] }",
            },
            Key {
                name: "threads",
                doc: "How many threads besides `main` a program may run at once (`std::thread::spawn`). None if not given: `spawn` then fails.",
                snippet: "${1:4}",
            },
            Key {
                name: "process",
                doc: "The programs a program can run (`std::process::Command`), by the name it runs them by: a name is found on the `PATH` before it runs, a path (`./tools/build.sh`) from this file; neither may be in a folder `fs` lets it write. There's no shell, and what it runs gets a clean environment (a fixed `PATH` and the `env` variables). What it runs isn't sandboxed: grant only what you'd run yourself with any arguments.",
                snippet: "[\"${1:git}\"]",
            },
            Key {
                name: "editor",
                doc: "What an editor plugin (a mod, `kind = \"mod\"`) may do through the editor: `read` the attached games and the edit log, `edit` them (reading too), attach and detach `sessions`, write the `scene` file, or `full`, everything. None unless given; the editor refuses the rest with `not_granted`.",
                snippet: "[\"${1:read}\"]",
            },
        ],
    },
    Table {
        name: "run",
        doc: "A program that runs frame after frame, as a game does: `function` is called again and again, `fps` times a second, by `oxeon run` and by the executable `oxeon build` makes. Each frame gets the whole fuel budget, and a fresh heap unless fuel is unlimited. A function that takes one integer gets the frame number. Ctrl-C stops it between frames.",
        keys: &[
            Key {
                name: "function",
                doc: "The function called each frame: none, or one integer (the frame number, 0, 1, 2, ..), as parameters. Default: `main`.",
                snippet: "\"${1:frame}\"",
            },
            Key {
                name: "fps",
                doc: "Frames a second, from more than 0 to 1000. Default: as fast as they run.",
                snippet: "${1:30}",
            },
            Key {
                name: "frames",
                doc: "How many frames it runs. Default: until it's stopped (Ctrl-C, or `std::process::exit`).",
                snippet: "${1:100}",
            },
        ],
    },
    Table {
        name: "editor",
        doc: "The package is an editor plugin, a mod (`kind = \"mod\"`) the Oxeon editor loads. What it may do through the editor is `editor = [..]` in `[sandbox]`; the user approves it when installing the plugin.",
        keys: &[Key {
            name: "api",
            doc: "The editor API level it's written for. The editor refuses a plugin for a level it doesn't support.",
            snippet: "${1:0}",
        }],
    },
    Table {
        name: "game",
        doc: "The package is a Bevy game. Its program, `src/main.ox`, is the game's root module: `pub fn plugin(app: &mut App)` adds its systems, as a mod's does, with Bevy's built-ins (`Transform`, `Sprite`, `Camera2d`, `Text2d`, `ButtonInput<KeyCode>`, ...) bound. Its `[sandbox]` grants it what it grants a program (files, the clock, ...); the mods it loads stay sandboxed as mods. `oxeon check` checks it.",
        keys: &[
            Key {
                name: "title",
                doc: "The window's title. Default: the package's name.",
                snippet: "\"$1\"",
            },
            Key {
                name: "width",
                doc: "The window's width, in logical pixels, from 1 to 16384. Default: 1280.",
                snippet: "${1:1280}",
            },
            Key {
                name: "height",
                doc: "The window's height, in logical pixels, from 1 to 16384. Default: 720.",
                snippet: "${1:720}",
            },
            Key {
                name: "assets",
                doc: "The folder in the package that `AssetServer::load` reads from. Default: `assets`.",
                snippet: "\"${1:assets}\"",
            },
        ],
    },
    Table {
        name: "profile",
        doc: "How the package's code is compiled. Oxeon has one profile, Rust's debug one (what `cargo run`, `cargo test` and `cargo build` make); a package's setting, or else its workspace's, applies.",
        keys: &[Key {
            name: "overflow-checks",
            doc: "Whether integer arithmetic that overflows panics (`attempt to add with overflow`), as in Rust's debug builds, or wraps, as in release builds (`false`). Default: `true`.",
            snippet: "${1:false}",
        }],
    },
];

/// A dependency's keys (`name = { path = ".." }`).
pub const DEPENDENCY_KEYS: &[Key] = &[
    Key {
        name: "path",
        doc: "The dependency's folder (with its `Oxeon.toml`), relative to this file.",
        snippet: "\"../$1\"",
    },
    Key {
        name: "version",
        doc: "A version from a registry. Not supported yet: use `path` or `git`.",
        snippet: "\"$1\"",
    },
    Key {
        name: "git",
        doc: "A git repository's URL: the package of the dependency's name in it, at its default branch (or `branch`, `tag` or `rev`). `oxeon` fetches it and locks the commit in `Oxeon.lock`; `oxeon update` moves it.",
        snippet: "\"https://$1\"",
    },
    Key {
        name: "branch",
        doc: "With `git`: the branch to use instead of the default one.",
        snippet: "\"$1\"",
    },
    Key {
        name: "tag",
        doc: "With `git`: the tag to use.",
        snippet: "\"$1\"",
    },
    Key {
        name: "rev",
        doc: "With `git`: the commit to use.",
        snippet: "\"$1\"",
    },
];

/// The capabilities `[sandbox]` can allow or deny, with what each covers.
pub const CAPABILITIES: &[(&str, &str)] = &[
    ("log", "`info!`, `println!` and the other logging macros."),
    ("random", "`rand::random` and the other random numbers."),
    (
        "commands",
        "`Commands`: spawning, inserting and despawning.",
    ),
    ("messages", "Writing messages (`MessageWriter::write`)."),
    (
        "resources",
        "Adding resources (`app.init_resource`, `app.insert_resource`).",
    ),
    ("assets", "Loading the game's assets (`AssetServer::load`)."),
];

/// The table named `name`.
pub fn table(name: &str) -> Option<&'static Table> {
    TABLES.iter().find(|t| t.name == name)
}

/// A size: bytes, or with `KiB`, `MiB` or `GiB` (also `K`, `M`, `G`).
pub fn parse_size(text: &str) -> Result<usize, String> {
    let t = text.trim();
    let split = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
    let (n, unit) = t.split_at(split);
    let n: usize = n
        .parse()
        .map_err(|_| format!("`{text}` isn't a size (like `16MiB`)"))?;
    let scale = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kib" | "kb" => 1 << 10,
        "m" | "mib" | "mb" => 1 << 20,
        "g" | "gib" | "gb" => 1 << 30,
        _ => {
            return Err(format!(
                "`{text}` has an unknown unit (use KiB, MiB or GiB)"
            ));
        }
    };
    n.checked_mul(scale)
        .ok_or_else(|| format!("`{text}` is too big"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The schema lists every key the format accepts, and nothing else.
    #[test]
    fn the_schema_matches_the_format() {
        for t in TABLES {
            for key in t.keys {
                let toml = format!("[{}]\n{} = {}\n", t.name, key.name, sample(key.name));
                let r = crate::Manifest::parse(&toml);
                assert!(
                    r.as_ref()
                        .err()
                        .is_none_or(|e| !e.contains("unknown field")),
                    "{toml}: {r:?}"
                );
            }
        }
        for key in DEPENDENCY_KEYS {
            let toml = format!("[dependencies]\nx = {{ {} = \"a\" }}\n", key.name);
            let r = crate::Manifest::parse(&toml);
            assert!(r.is_ok(), "{toml}: {r:?}");
        }
    }

    fn sample(key: &str) -> &'static str {
        match key {
            "fuel" | "seed" => "1",
            "authors" | "experimental" | "members" | "exclude" | "allow" | "deny" => "[]",
            "name" => "\"x\"",
            _ => "\"x\"",
        }
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("16MiB"), Ok(16 << 20));
        assert_eq!(parse_size("512"), Ok(512));
        assert!(parse_size("16 parsecs").is_err());
    }
}
