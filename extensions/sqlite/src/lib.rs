//! `oxeon-ext-sqlite`: SQLite for Oxeon programs, as a host extension
//! (docs/PROGRAMS.md, section 7, step 5). Programs use it as `ext::sqlite`,
//! a part of `rusqlite`'s API with its names, so one source builds with
//! `rustc` and `rusqlite` too (`#[cfg(oxeon)] use ext::sqlite as rusqlite;`).
//!
//! The host side is `rusqlite`, with no `unsafe` of its own. A program
//! reaches a database only where its sandbox lets it write or read
//! ([`Sandbox::resolve_top`]), and what SQLite could reach by itself is
//! closed when a connection opens ([`harden`]): no `ATTACH` or `VACUUM INTO`
//! of a file, no `load_extension`, no temporary files, defensive mode, and
//! a bound on a statement's work when the program's fuel is limited.
//!
//! Across the boundary: connections and a query's rows are handles (their
//! index in this program's state, plus one); text and parameters are byte
//! ranges in the program's memory, read through [`Memory`]'s checks. A
//! failure is `-1` (a handle) or a status, and its error is kept for
//! [`error_kind`], [`error_code`] and [`error_message`] to read.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use oxeon_host::{ExtFunction, Extension, Memory, Refused, Sandbox, State, Val};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags};

/// The extension, as a runner gets it.
pub fn extension() -> Sqlite {
    Sqlite
}

/// The extension `sqlite`.
pub struct Sqlite;

/// How many connections and row sets a program may hold at once.
const MAX_HANDLES: usize = 4096;

/// How many of SQLite's virtual machine steps a statement may take when
/// the program's fuel is limited, counted in [`STEP_BATCH`]es.
const MAX_STEPS: u64 = 1 << 28;
const STEP_BATCH: i32 = 1000;

/// A connection, with the steps its current statement has taken.
struct Conn {
    db: Connection,
    steps: Arc<AtomicU64>,
    /// Where the database is, for one in a file.
    place: Option<std::path::PathBuf>,
}

/// The files SQLite makes beside a database, by the suffix of its name.
const SIDE_FILES: [&str; 3] = ["-journal", "-wal", "-shm"];

impl Conn {
    /// Before a statement: its step count from zero, and no link where
    /// SQLite makes a file beside the database. On Unix SQLite opens those
    /// with `O_NOFOLLOW` anyway; on Windows it has nothing like it, so this
    /// is what keeps a link the program made there from being followed
    /// (where it can make links), short of a race with the program's own
    /// threads.
    fn begin(&mut self) -> Result<(), rusqlite::Error> {
        self.steps.store(0, Ordering::Relaxed);
        let Some(place) = &self.place else {
            return Ok(());
        };
        for suffix in SIDE_FILES {
            let mut side = place.clone().into_os_string();
            side.push(suffix);
            let link = std::fs::symlink_metadata(&side).is_ok_and(|m| m.file_type().is_symlink());
            if link {
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                    Some(format!(
                        "unable to open database file: a link in the place of its `{suffix}` file"
                    )),
                ));
            }
        }
        Ok(())
    }
}

/// A query's rows, read when it ran.
struct Rows {
    names: Vec<String>,
    rows: Vec<Vec<Value>>,
    /// The bytes they hold, counted against the program's memory limit.
    size: usize,
}

/// The last failure, as `rusqlite::Error` would say it.
#[derive(Default)]
struct Failure {
    /// [`KIND_SQLITE`] and the others.
    kind: i32,
    /// For `SqliteFailure`, SQLite's extended code; for
    /// `InvalidParameterCount`, the count given.
    code: i64,
    /// For `InvalidParameterCount`, the count needed.
    other: i64,
    message: String,
}

/// `Error::SqliteFailure(code, Some(message))`.
const KIND_SQLITE: i32 = 1;
/// `Error::ExecuteReturnedResults`.
const KIND_EXECUTE_RETURNED_RESULTS: i32 = 2;
/// `Error::InvalidParameterCount(given, needed)`.
const KIND_PARAMETER_COUNT: i32 = 3;

/// SQLite's codes the extension gives failures of its own.
const SQLITE_CANTOPEN: i64 = 14;
const SQLITE_NOMEM: i64 = 7;
const SQLITE_MISUSE: i64 = 21;

/// Its state for a program.
struct Programs {
    sandbox: Sandbox,
    conns: Vec<Option<Conn>>,
    rows: Vec<Option<Rows>>,
    /// The bytes all its row sets hold.
    held: usize,
    failure: Failure,
}

/// A handle's slot: `handle - 1`, if it's one.
fn slot(handle: u64) -> Option<usize> {
    (handle as u32 as usize).checked_sub(1)
}

/// Puts `value` in the first free slot: its handle, or `None` when there
/// are too many.
fn insert<T>(slots: &mut Vec<Option<T>>, value: T) -> Option<u64> {
    let i = match slots.iter().position(Option::is_none) {
        Some(i) => i,
        None if slots.len() < MAX_HANDLES => {
            slots.push(None);
            slots.len() - 1
        }
        None => return None,
    };
    slots[i] = Some(value);
    Some(i as u64 + 1)
}

impl Programs {
    fn fail(&mut self, kind: i32, code: i64, message: impl Into<String>) -> u64 {
        self.failure = Failure {
            kind,
            code,
            other: 0,
            message: message.into(),
        };
        u64::from(u32::MAX) // -1
    }

    /// Keeps `e` as the last failure; gives `-1`.
    fn error(&mut self, e: rusqlite::Error) -> u64 {
        match e {
            rusqlite::Error::SqliteFailure(err, message) => {
                let message = message.unwrap_or_else(|| err.to_string());
                self.fail(KIND_SQLITE, i64::from(err.extended_code), message)
            }
            rusqlite::Error::ExecuteReturnedResults => {
                self.fail(KIND_EXECUTE_RETURNED_RESULTS, 0, e.to_string())
            }
            rusqlite::Error::InvalidParameterCount(given, needed) => {
                let r = self.fail(KIND_PARAMETER_COUNT, given as i64, e.to_string());
                self.failure.other = needed as i64;
                r
            }
            other => self.fail(KIND_SQLITE, SQLITE_MISUSE, other.to_string()),
        }
    }

    fn conn(&mut self, handle: u64) -> Result<&mut Conn, String> {
        slot(handle)
            .and_then(|i| self.conns.get_mut(i))
            .and_then(Option::as_mut)
            .ok_or_else(|| "a connection that isn't open".to_owned())
    }

    fn rows(&self, handle: u64) -> Result<&Rows, String> {
        slot(handle)
            .and_then(|i| self.rows.get(i))
            .and_then(Option::as_ref)
            .ok_or_else(|| "rows that were freed".to_owned())
    }
}

fn programs(state: &mut State) -> Result<&mut Programs, String> {
    state
        .downcast_mut::<Programs>()
        .ok_or_else(|| "not the sqlite extension's state".to_owned())
}

/// The text at `(addr, len)` in the program's memory.
fn text(memory: &mut dyn Memory, addr: u64, len: u64) -> Result<String, String> {
    let bytes = memory
        .read(addr as u32, len as u32)
        .ok_or("text outside the program's memory")?;
    String::from_utf8(bytes).map_err(|_| "text that isn't UTF-8".to_owned())
}

/// Parameters as the Oxeon side encodes them: for each, a tag (0 null, 1
/// integer, 2 real, 3 text, 4 blob), then 8 bytes (little-endian) for a
/// number, or a 4-byte length and the bytes.
fn decode(bytes: &[u8]) -> Result<Vec<Value>, String> {
    let bad = || "parameters the extension's source didn't encode".to_owned();
    let mut out = Vec::new();
    let mut rest = bytes;
    let take = |rest: &mut &[u8], n: usize| -> Result<Vec<u8>, String> {
        if rest.len() < n {
            return Err(bad());
        }
        let (a, b) = rest.split_at(n);
        *rest = b;
        Ok(a.to_vec())
    };
    while let Some((&tag, after)) = rest.split_first() {
        rest = after;
        let value = match tag {
            0 => Value::Null,
            1 => Value::Integer(i64::from_le_bytes(
                take(&mut rest, 8)?.try_into().map_err(|_| bad())?,
            )),
            2 => Value::Real(f64::from_bits(u64::from_le_bytes(
                take(&mut rest, 8)?.try_into().map_err(|_| bad())?,
            ))),
            3 | 4 => {
                let len = u32::from_le_bytes(take(&mut rest, 4)?.try_into().map_err(|_| bad())?);
                let data = take(&mut rest, len as usize)?;
                if tag == 3 {
                    Value::Text(String::from_utf8(data).map_err(|_| bad())?)
                } else {
                    Value::Blob(data)
                }
            }
            _ => return Err(bad()),
        };
        out.push(value);
    }
    Ok(out)
}

/// Closes what SQLite could reach by itself (docs/PROGRAMS.md, section 7,
/// step 5): `ATTACH` and `VACUUM INTO` of a file, temporary files and
/// their directory, `load_extension`; defensive mode on and the schema not
/// trusted; no value bigger than the program's memory limit; and, when the
/// program's fuel is limited, a statement ended after [`MAX_STEPS`] of
/// SQLite's steps.
fn harden(db: &mut Connection, steps: &Arc<AtomicU64>, sandbox: &Sandbox) -> rusqlite::Result<()> {
    use rusqlite::config::DbConfig;
    use rusqlite::limits::Limit;
    // No string or blob (or SQL text) bigger than the program may hold.
    let longest = i32::try_from(sandbox.max_memory).unwrap_or(i32::MAX).max(1);
    let length = db.limit(Limit::SQLITE_LIMIT_LENGTH)?.min(longest);
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, length)?;
    let sql = db.limit(Limit::SQLITE_LIMIT_SQL_LENGTH)?.min(longest);
    db.set_limit(Limit::SQLITE_LIMIT_SQL_LENGTH, sql)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    db.execute_batch("PRAGMA temp_store = MEMORY;")?;
    db.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
        // The temporary and in-memory databases only (`VACUUM` attaches
        // the one, a program may attach the other).
        AuthAction::Attach { filename } if !filename.is_empty() && filename != ":memory:" => {
            Authorization::Deny
        }
        // A name that's an expression (`'/x' || ''`, `?1`): SQLite gives
        // the authorizer no text for it, so it can't be checked.
        AuthAction::Unknown {
            code: rusqlite::ffi::SQLITE_ATTACH,
            ..
        } => Authorization::Deny,
        AuthAction::Pragma { pragma_name, .. }
            if ["temp_store", "temp_store_directory", "data_store_directory"]
                .iter()
                .any(|p| pragma_name.eq_ignore_ascii_case(p)) =>
        {
            Authorization::Deny
        }
        AuthAction::Function { function_name }
            if function_name.eq_ignore_ascii_case("load_extension") =>
        {
            Authorization::Deny
        }
        _ => Authorization::Allow,
    }))?;
    if sandbox.fuel_limited {
        let steps = Arc::clone(steps);
        db.progress_handler(
            STEP_BATCH,
            Some(move || {
                steps.fetch_add(STEP_BATCH as u64, Ordering::Relaxed) + STEP_BATCH as u64
                    > MAX_STEPS
            }),
        )?;
    }
    Ok(())
}

/// A file URI for `path` (`file:` and the path, each byte outside the
/// unreserved ones escaped) with `query`: a path given whole, so nothing in
/// it is read as a parameter. A Windows path made canonical
/// (`\\?\C:\data\notes.db`) is given as its drive path (`file:/C:/data/..`):
/// SQLite would read `?` as the URI's host.
fn file_uri(path: &std::path::Path, query: &str) -> String {
    let mut text = path.to_string_lossy().replace('\\', "/");
    if let Some(rest) = text.strip_prefix("//?/")
        && rest.as_bytes().get(1) == Some(&b':')
    {
        text = rest.to_owned();
    }
    let mut uri = String::from("file:");
    if !text.starts_with('/') {
        uri.push('/');
    }
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri.push('?');
    uri.push_str(query);
    uri
}

/// `open(path, len, read_only) -> i32`: a connection to the database the
/// program's `path` names (`:memory:` for one in memory), or `-1`.
/// Read-write, made if it's missing, in a directory the program may
/// write; read-only and unchanging (`immutable`, so SQLite makes no file
/// beside it) in one it may only read, or when `read_only` asks.
fn open(state: &mut State, memory: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let p = programs(state)?;
    let path = text(memory, args[0], args[1])?;
    let read_only = args[2] != 0;
    let base = OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let opened = if path == ":memory:" {
        Connection::open_in_memory_with_flags(
            base | OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )
    } else {
        let place = match p.sandbox.resolve_top(&path, !read_only) {
            Ok(place) => Ok((place, true)),
            Err(Refused::ReadOnly) => p
                .sandbox
                .resolve_top(&path, false)
                .map(|place| (place, false)),
            Err(e) => Err(e),
        };
        let (place, write) = match place {
            Ok(found) => found,
            Err(e) => {
                return Ok(p.fail(
                    KIND_SQLITE,
                    SQLITE_CANTOPEN,
                    format!("unable to open database file: {path}: {e}"),
                ));
            }
        };
        if write {
            Connection::open_with_flags(
                &place,
                base | OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
            )
        } else {
            Connection::open_with_flags(
                file_uri(&place, "immutable=1"),
                base | OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
            )
        }
    };
    let mut db = match opened {
        Ok(db) => db,
        Err(e) => return Ok(p.error(e)),
    };
    let place = (path != ":memory:")
        .then(|| db.path().map(std::path::PathBuf::from))
        .flatten();
    let steps = Arc::new(AtomicU64::new(0));
    if let Err(e) = harden(&mut db, &steps, &p.sandbox) {
        return Ok(p.error(e));
    }
    match insert(&mut p.conns, Conn { db, steps, place }) {
        Some(handle) => Ok(handle),
        None => Ok(p.fail(KIND_SQLITE, SQLITE_CANTOPEN, "too many open connections")),
    }
}

/// `close(conn) -> i32`: closes it (and frees nothing else).
fn close(state: &mut State, _: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let p = programs(state)?;
    let i = slot(args[0]).filter(|&i| p.conns.get(i).is_some_and(Option::is_some));
    let i = i.ok_or("a connection that isn't open")?;
    p.conns[i] = None;
    Ok(0)
}

/// `exec_batch(conn, sql, len) -> i32`: runs each statement in `sql`; `0`
/// or `-1`.
fn exec_batch(state: &mut State, memory: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let sql = text(memory, args[1], args[2])?;
    let p = programs(state)?;
    if let Err(e) = p.conn(args[0])?.begin() {
        return Ok(p.error(e));
    }
    let conn = p.conn(args[0])?;
    match conn.db.execute_batch(&sql) {
        Ok(()) => Ok(0),
        Err(e) => Ok(p.error(e)),
    }
}

/// The SQL at `(args[1], args[2])` and the parameters at `(args[3],
/// args[4])`.
fn statement(memory: &mut dyn Memory, args: &[u64]) -> Result<(String, Vec<Value>), String> {
    let sql = text(memory, args[1], args[2])?;
    let params = memory
        .read(args[3] as u32, args[4] as u32)
        .ok_or("parameters outside the program's memory")?;
    Ok((sql, decode(&params)?))
}

/// `execute(conn, sql, len, params, params_len) -> i64`: runs one
/// statement, which mustn't give rows (`Error::ExecuteReturnedResults`);
/// the rows it changed, or `-1`.
fn execute(state: &mut State, memory: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let (sql, params) = statement(memory, args)?;
    let p = programs(state)?;
    if let Err(e) = p.conn(args[0])?.begin() {
        p.error(e);
        return Ok(u64::MAX); // -1
    }
    let conn = p.conn(args[0])?;
    match conn.db.execute(&sql, rusqlite::params_from_iter(params)) {
        Ok(n) => Ok(n as u64),
        Err(e) => {
            p.error(e);
            Ok(u64::MAX) // -1
        }
    }
}

/// `prepare(conn, sql, len) -> i32`: whether `sql` is one statement
/// SQLite takes: its number of columns, or `-1`.
fn prepare(state: &mut State, memory: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let sql = text(memory, args[1], args[2])?;
    let p = programs(state)?;
    let conn = p.conn(args[0])?;
    let columns = conn.db.prepare_cached(&sql).map(|s| s.column_count());
    match columns {
        Ok(n) => Ok(n as u64),
        Err(e) => Ok(p.error(e)),
    }
}

/// `query(conn, sql, len, params, params_len) -> i32`: runs one statement
/// to its end, and keeps its rows for the program: their handle, or `-1`.
fn query(state: &mut State, memory: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let (sql, params) = statement(memory, args)?;
    let p = programs(state)?;
    let room = p.sandbox.max_memory.saturating_sub(p.held);
    if let Err(e) = p.conn(args[0])?.begin() {
        return Ok(p.error(e));
    }
    let conn = p.conn(args[0])?;
    let read = (|| -> Result<Rows, rusqlite::Error> {
        let mut stmt = conn.db.prepare_cached(&sql)?;
        let names: Vec<String> = stmt.column_names().map(|n| n.to_string()).collect();
        let n = names.len();
        let mut size = names.iter().map(String::len).sum::<usize>();
        let mut out = Vec::new();
        let mut rows = stmt.query(rusqlite::params_from_iter(params))?;
        while let Some(row) = rows.next()? {
            let mut values = Vec::with_capacity(n);
            for i in 0..n {
                let v: Value = row.get(i)?;
                size += 16
                    + match &v {
                        Value::Text(t) => t.len(),
                        Value::Blob(b) => b.len(),
                        _ => 0,
                    };
                values.push(v);
            }
            if size > room {
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(SQLITE_NOMEM as i32),
                    Some("out of memory: the rows are more than the program may hold".to_owned()),
                ));
            }
            out.push(values);
        }
        Ok(Rows {
            names,
            rows: out,
            size,
        })
    })();
    match read {
        Ok(rows) => {
            let size = rows.size;
            match insert(&mut p.rows, rows) {
                Some(handle) => {
                    p.held += size;
                    Ok(handle)
                }
                None => Ok(p.fail(KIND_SQLITE, SQLITE_NOMEM, "too many queries' rows held")),
            }
        }
        Err(e) => Ok(p.error(e)),
    }
}

/// `free_rows(rows) -> i32`.
fn free_rows(state: &mut State, _: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let p = programs(state)?;
    let i = slot(args[0]).filter(|&i| p.rows.get(i).is_some_and(Option::is_some));
    let i = i.ok_or("rows that were freed")?;
    if let Some(rows) = p.rows[i].take() {
        p.held -= rows.size;
    }
    Ok(0)
}

/// `row_count(rows) -> i32`.
fn row_count(state: &mut State, _: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    Ok(programs(state)?.rows(args[0])?.rows.len() as u64)
}

/// `column_count(rows) -> i32`.
fn column_count(state: &mut State, _: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    Ok(programs(state)?.rows(args[0])?.names.len() as u64)
}

/// Writes `bytes` at `out` if they fit in `cap`: their length; `-2` when
/// they don't fit (nothing written).
fn give(memory: &mut dyn Memory, bytes: &[u8], out: u64, cap: u64) -> Result<u64, String> {
    if bytes.len() as u64 > cap {
        return Ok(u64::from(-2i32 as u32));
    }
    if !memory.write(out as u32, bytes) {
        return Err("a buffer outside the program's memory".to_owned());
    }
    Ok(bytes.len() as u64)
}

/// `column_name(rows, i, out, cap) -> i32`: its length, or `-2` (too long
/// for `cap`), `-1` (no such column).
fn column_name(state: &mut State, memory: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let rows = programs(state)?.rows(args[0])?;
    match rows.names.get(args[1] as usize) {
        Some(name) => {
            let name = name.clone();
            give(memory, name.as_bytes(), args[2], args[3])
        }
        None => Ok(u64::from(u32::MAX)),
    }
}

/// The value in row `args[1]`, column `args[2]`.
fn cell<'a>(rows: &'a Rows, args: &[u64]) -> Result<&'a Value, String> {
    rows.rows
        .get(args[1] as usize)
        .and_then(|r| r.get(args[2] as usize))
        .ok_or_else(|| "a cell outside the rows".to_owned())
}

/// `cell_type(rows, row, column) -> i32`: 0 null, 1 integer, 2 real, 3
/// text, 4 blob.
fn cell_type(state: &mut State, _: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    Ok(match cell(programs(state)?.rows(args[0])?, args)? {
        Value::Null => 0,
        Value::Integer(_) => 1,
        Value::Real(_) => 2,
        Value::Text(_) => 3,
        Value::Blob(_) => 4,
    })
}

/// `cell_int(rows, row, column) -> i64`, and a real's bits for
/// `cell_real`.
fn cell_int(state: &mut State, _: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    Ok(match cell(programs(state)?.rows(args[0])?, args)? {
        Value::Integer(i) => *i as u64,
        Value::Real(r) => r.to_bits(),
        _ => 0,
    })
}

/// `cell_len(rows, row, column) -> i32`: a text's or a blob's length.
fn cell_len(state: &mut State, _: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    Ok(match cell(programs(state)?.rows(args[0])?, args)? {
        Value::Text(t) => t.len() as u64,
        Value::Blob(b) => b.len() as u64,
        _ => 0,
    })
}

/// `cell_bytes(rows, row, column, out, cap) -> i32`: a text's or a blob's
/// bytes written at `out`: their length, or `-2`.
fn cell_bytes(state: &mut State, memory: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let bytes = match cell(programs(state)?.rows(args[0])?, args)? {
        Value::Text(t) => t.as_bytes().to_vec(),
        Value::Blob(b) => b.clone(),
        _ => Vec::new(),
    };
    give(memory, &bytes, args[3], args[4])
}

/// `last_insert_rowid(conn) -> i64`.
fn last_insert_rowid(state: &mut State, _: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    Ok(programs(state)?.conn(args[0])?.db.last_insert_rowid() as u64)
}

/// `changes(conn) -> i64`.
fn changes(state: &mut State, _: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    Ok(programs(state)?.conn(args[0])?.db.changes())
}

/// `error_kind() -> i32`: the last failure's kind (1 `SqliteFailure`, 2
/// `ExecuteReturnedResults`, 3 `InvalidParameterCount`).
fn error_kind(state: &mut State, _: &mut dyn Memory, _: &[u64]) -> Result<u64, String> {
    Ok(programs(state)?.failure.kind as u32 as u64)
}

/// `error_code(which) -> i64`: the last failure's code (`which` 0) or its
/// second number (1).
fn error_code(state: &mut State, _: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let f = &programs(state)?.failure;
    Ok(if args[0] == 0 { f.code } else { f.other } as u64)
}

/// `error_message(out, cap) -> i32`: the last failure's message.
fn error_message(state: &mut State, memory: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let message = programs(state)?.failure.message.clone();
    give(memory, message.as_bytes(), args[0], args[1])
}

macro_rules! functions {
    ($($name:ident($($p:ident),*) -> $r:ident;)*) => {
        &[$(ExtFunction {
            name: stringify!($name),
            params: &[$(Val::$p),*],
            results: &[Val::$r],
            call: $name,
        }),*]
    };
}

impl Extension for Sqlite {
    fn name(&self) -> &'static str {
        "sqlite"
    }
    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
    fn source(&self) -> &'static str {
        include_str!("../oxeon/sqlite.ox")
    }
    fn functions(&self) -> &'static [ExtFunction] {
        functions! {
            open(I32, I32, I32) -> I32;
            close(I32) -> I32;
            exec_batch(I32, I32, I32) -> I32;
            execute(I32, I32, I32, I32, I32) -> I64;
            prepare(I32, I32, I32) -> I32;
            query(I32, I32, I32, I32, I32) -> I32;
            free_rows(I32) -> I32;
            row_count(I32) -> I32;
            column_count(I32) -> I32;
            column_name(I32, I32, I32, I32) -> I32;
            cell_type(I32, I32, I32) -> I32;
            cell_int(I32, I32, I32) -> I64;
            cell_len(I32, I32, I32) -> I32;
            cell_bytes(I32, I32, I32, I32, I32) -> I32;
            last_insert_rowid(I32) -> I64;
            changes(I32) -> I64;
            error_kind() -> I32;
            error_code(I32) -> I64;
            error_message(I32, I32) -> I32;
        }
    }
    fn state(&self, sandbox: &Sandbox) -> State {
        Box::new(Programs {
            sandbox: sandbox.clone(),
            conns: Vec::new(),
            rows: Vec::new(),
            held: 0,
            failure: Failure::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn file_uris_give_the_path_whole() {
        assert_eq!(
            super::file_uri(Path::new("/srv/my data/notes?.db"), "immutable=1"),
            "file:/srv/my%20data/notes%3F.db?immutable=1"
        );
        assert_eq!(
            super::file_uri(Path::new(r"\\?\C:\data\notes.db"), "immutable=1"),
            "file:/C%3A/data/notes.db?immutable=1"
        );
    }
}
