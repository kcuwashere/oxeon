//! The extension's functions, called as a program's calls reach them: what
//! a program may do, and what it's refused (docs/PROGRAMS.md, section 7,
//! step 5): a database outside its sandbox, through a link, or below a
//! granted directory; a link in a journal's place; `ATTACH` and `VACUUM
//! INTO` of a file; `load_extension`; temporary files; a runaway query.

use std::path::{Path, PathBuf};

use oxeon_host::{Extension, Memory, Sandbox, SandboxDir, State};

/// A program's memory: a plain buffer.
struct Mem(Vec<u8>);

impl Memory for Mem {
    fn read(&mut self, addr: u32, len: u32) -> Option<Vec<u8>> {
        let end = (addr as usize).checked_add(len as usize)?;
        self.0.get(addr as usize..end).map(<[u8]>::to_vec)
    }
    fn write(&mut self, addr: u32, bytes: &[u8]) -> bool {
        match self.0.get_mut(addr as usize..addr as usize + bytes.len()) {
            Some(place) => {
                place.copy_from_slice(bytes);
                true
            }
            None => false,
        }
    }
}

/// A program on the extension: its state and memory, and where the next
/// text goes in it.
struct Program {
    state: State,
    mem: Mem,
    at: u32,
}

const OUT: u32 = 60_000;

impl Program {
    fn new(sandbox: &Sandbox) -> Program {
        Program {
            state: oxeon_ext_sqlite::extension().state(sandbox),
            mem: Mem(vec![0; 70_000]),
            at: 0,
        }
    }

    /// Puts `bytes` in its memory: their address and length.
    fn put(&mut self, bytes: &[u8]) -> (u64, u64) {
        let addr = self.at;
        self.mem.0[addr as usize..addr as usize + bytes.len()].copy_from_slice(bytes);
        self.at += bytes.len() as u32;
        if self.at > 50_000 {
            self.at = 0;
        }
        (u64::from(addr), bytes.len() as u64)
    }

    fn call(&mut self, name: &str, args: &[u64]) -> i64 {
        let f = oxeon_ext_sqlite::extension()
            .functions()
            .iter()
            .find(|f| f.name == name)
            .unwrap();
        let r = (f.call)(&mut self.state, &mut self.mem, args).unwrap();
        match f.results {
            [oxeon_host::Val::I32] => i64::from(r as u32 as i32),
            _ => r as i64,
        }
    }

    fn open(&mut self, path: &str, read_only: bool) -> Result<i64, String> {
        let (a, n) = self.put(path.as_bytes());
        match self.call("open", &[a, n, u64::from(read_only)]) {
            -1 => Err(self.message()),
            h => Ok(h),
        }
    }

    fn message(&mut self) -> String {
        let n = self.call("error_message", &[u64::from(OUT), 4096]);
        String::from_utf8(self.mem.0[OUT as usize..OUT as usize + n as usize].to_vec()).unwrap()
    }

    fn batch(&mut self, conn: i64, sql: &str) -> Result<(), String> {
        let (a, n) = self.put(sql.as_bytes());
        match self.call("exec_batch", &[conn as u64, a, n]) {
            0 => Ok(()),
            _ => Err(self.message()),
        }
    }

    /// Runs `sql` with integer parameters: the first column of each row,
    /// as text.
    fn query(&mut self, conn: i64, sql: &str, params: &[i64]) -> Result<Vec<String>, String> {
        let (a, n) = self.put(sql.as_bytes());
        let mut encoded = Vec::new();
        for p in params {
            encoded.push(1u8);
            encoded.extend_from_slice(&p.to_le_bytes());
        }
        let (pa, pn) = self.put(&encoded);
        let rows = self.call("query", &[conn as u64, a, n, pa, pn]);
        if rows < 0 {
            return Err(self.message());
        }
        let mut out = Vec::new();
        for r in 0..self.call("row_count", &[rows as u64]) {
            let args = [rows as u64, r as u64, 0];
            out.push(match self.call("cell_type", &args) {
                0 => "NULL".to_owned(),
                1 => self.call("cell_int", &args).to_string(),
                3 => {
                    let n = self.call(
                        "cell_bytes",
                        &[rows as u64, r as u64, 0, u64::from(OUT), 4096],
                    );
                    String::from_utf8(self.mem.0[OUT as usize..OUT as usize + n as usize].to_vec())
                        .unwrap()
                }
                t => format!("type {t}"),
            });
        }
        assert_eq!(self.call("free_rows", &[rows as u64]), 0);
        Ok(out)
    }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxeon-ext-sqlite-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sandbox(dirs: &[(&Path, &str, bool)], fuel_limited: bool) -> Sandbox {
    Sandbox {
        dirs: dirs
            .iter()
            .map(|(h, g, w)| SandboxDir::new(h, g, *w).unwrap())
            .collect(),
        max_memory: 1 << 20,
        fuel_limited,
    }
}

#[test]
fn a_database_in_a_granted_directory() {
    let root = temp("granted");
    std::fs::create_dir_all(root.join("data")).unwrap();
    let mut p = Program::new(&sandbox(&[(&root.join("data"), "data", true)], true));
    let db = p.open("data/notes.db", false).unwrap();
    p.batch(
        db,
        "CREATE TABLE t (n INTEGER, s TEXT); INSERT INTO t VALUES (1, 'one'), (2, 'two');",
    )
    .unwrap();
    assert_eq!(
        p.query(db, "SELECT s FROM t WHERE n >= ?1 ORDER BY n", &[1])
            .unwrap(),
        ["one", "two"]
    );
    assert_eq!(
        p.query(db, "SELECT n FROM t WHERE n = ?1", &[2]).unwrap(),
        ["2"]
    );
    let err = p.query(db, "SELECT nope FROM t", &[]).unwrap_err();
    assert!(err.starts_with("no such column: nope"), "{err}");
    assert_eq!(p.call("close", &[db as u64]), 0);
    assert!(root.join("data/notes.db").exists());
    // An in-memory database needs no grant.
    let mut p = Program::new(&sandbox(&[], true));
    let db = p.open(":memory:", false).unwrap();
    assert_eq!(p.query(db, "SELECT 40 + ?1", &[2]).unwrap(), ["42"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn only_inside_the_sandbox() {
    let root = temp("outside");
    std::fs::create_dir_all(root.join("data/sub")).unwrap();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    let mut p = Program::new(&sandbox(
        &[
            (&root.join("data"), "data", true),
            (&root.join("docs"), "docs", false),
        ],
        true,
    ));
    let refused = |m: String| m.starts_with("unable to open database file");
    assert!(refused(p.open("other.db", false).unwrap_err()));
    assert!(refused(p.open("data/../other.db", false).unwrap_err()));
    assert!(refused(p.open("/tmp/other.db", false).unwrap_err()));
    // Below a granted directory: a folder on the way could be replaced.
    assert!(refused(p.open("data/sub/x.db", false).unwrap_err()));
    // A file URI is a name like any other here: not a URI.
    let uri = format!(
        "file:{}?mode=rwc",
        root.join("x.db").to_string_lossy().replace('\\', "/")
    );
    assert!(refused(p.open(&uri, false).unwrap_err()));
    assert!(!root.join("x.db").exists());
    // In a directory the program may only read: read-only, unchanged.
    {
        let mut w = Program::new(&sandbox(&[(&root.join("docs"), "docs", true)], true));
        let db = w.open("docs/ro.db", false).unwrap();
        w.batch(db, "CREATE TABLE t (n); INSERT INTO t VALUES (7);")
            .unwrap();
    }
    let db = p.open("docs/ro.db", false).unwrap();
    assert_eq!(p.query(db, "SELECT n FROM t", &[]).unwrap(), ["7"]);
    let err = p.batch(db, "INSERT INTO t VALUES (8);").unwrap_err();
    assert!(err.contains("readonly"), "{err}");
    let names: Vec<String> = std::fs::read_dir(root.join("docs"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["ro.db"], "nothing made beside it");
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn links_arent_followed() {
    let root = temp("links");
    let outside = temp("links-outside");
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::write(outside.join("victim"), "keep me").unwrap();
    std::os::unix::fs::symlink(outside.join("victim"), root.join("data/link.db")).unwrap();
    let mut p = Program::new(&sandbox(&[(&root.join("data"), "data", true)], true));
    assert!(p.open("data/link.db", false).is_err());
    // A link in the journal's place, made after the database opened (as
    // the program could, with `std::fs`): SQLite doesn't follow it.
    let db = p.open("data/notes.db", false).unwrap();
    p.batch(db, "CREATE TABLE t (n);").unwrap();
    std::os::unix::fs::symlink(outside.join("victim"), root.join("data/notes.db-journal")).unwrap();
    let err = p.batch(db, "INSERT INTO t VALUES (1);").unwrap_err();
    assert!(
        err.contains("a link in the place of its `-journal` file"),
        "{err}"
    );
    // A query is checked too, and the link SQLite would open as the
    // write-ahead log.
    std::fs::remove_file(root.join("data/notes.db-journal")).unwrap();
    std::os::unix::fs::symlink(outside.join("victim"), root.join("data/notes.db-wal")).unwrap();
    let err = p.query(db, "SELECT n FROM t", &[]).unwrap_err();
    assert!(
        err.contains("a link in the place of its `-wal` file"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(outside.join("victim")).unwrap(),
        "keep me"
    );
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}

#[test]
fn sql_reaches_no_other_file() {
    let root = temp("sql");
    let outside = temp("sql-outside");
    std::fs::create_dir_all(root.join("data")).unwrap();
    let mut p = Program::new(&sandbox(&[(&root.join("data"), "data", true)], true));
    let db = p.open("data/notes.db", false).unwrap();
    p.batch(db, "CREATE TABLE t (n); INSERT INTO t VALUES (1);")
        .unwrap();
    let other = outside.join("other.db").to_string_lossy().into_owned();
    for sql in [
        format!("ATTACH DATABASE '{other}' AS o;"),
        format!("ATTACH DATABASE 'file:{other}?mode=rwc' AS o;"),
        // A name SQLite gives the authorizer no text for: an expression.
        format!("ATTACH DATABASE '{other}' || '' AS o;"),
        format!("ATTACH DATABASE (SELECT '{other}') AS o;"),
        format!(
            "ATTACH DATABASE char({}) AS o;",
            other
                .chars()
                .map(|c| (c as u32).to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        format!("VACUUM INTO '{other}';"),
        "SELECT load_extension('/tmp/evil');".to_owned(),
        "PRAGMA temp_store = FILE;".to_owned(),
        format!("PRAGMA temp_store_directory = '{}';", outside.display()),
    ] {
        let err = p.batch(db, &sql).unwrap_err();
        assert!(
            err.contains("not authorized") || err.contains("authorization denied"),
            "{sql}: {err}"
        );
    }
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    // The in-memory and temporary databases may be attached, and VACUUM
    // (into its temporary database) works.
    p.batch(
        db,
        "ATTACH ':memory:' AS m; CREATE TABLE m.x (n); DETACH m; VACUUM;",
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}

#[test]
fn a_runaway_query_ends_when_fuel_is_limited() {
    let forever =
        "WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c) SELECT count(*) FROM c";
    let mut p = Program::new(&sandbox(&[], true));
    let db = p.open(":memory:", false).unwrap();
    assert_eq!(p.query(db, forever, &[]), Err("interrupted".to_owned()));
    // The bound is per statement: the next one runs.
    assert_eq!(p.query(db, "SELECT 1", &[]).unwrap(), ["1"]);
}

#[test]
fn rows_held_stay_within_the_memory_limit() {
    let mut p = Program::new(&Sandbox {
        max_memory: 64 << 10,
        ..Sandbox::default()
    });
    let db = p.open(":memory:", false).unwrap();
    let big = "WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < 10000) SELECT n FROM c";
    let err = p.query(db, big, &[]).unwrap_err();
    assert!(err.starts_with("out of memory"), "{err}");
    // One value bigger than the program may hold isn't made.
    let err = p
        .query(db, "SELECT length(randomblob(100000))", &[])
        .unwrap_err();
    assert!(err.contains("too big"), "{err}");
    assert_eq!(
        p.query(db, "SELECT length(randomblob(1000))", &[]).unwrap(),
        ["1000"]
    );
    assert_eq!(p.query(db, "SELECT 1", &[]).unwrap(), ["1"]);
}
