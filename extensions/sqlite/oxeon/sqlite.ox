//! SQLite, as `rusqlite` gives it: `Connection`, `Statement`, `Row`,
//! `ToSql` and `FromSql`, `Error`. With `#[cfg(oxeon)] use ext::sqlite as
//! rusqlite;`, a program that uses this much of `rusqlite` builds with
//! both. A database opens only where the program's sandbox lets it: in a
//! directory it's granted (read-write where it may write, read-only where
//! it may only read), directly in it.

#[ext = "sqlite"]
fn open(path: usize, len: usize, read_only: i32) -> i32;
#[ext = "sqlite"]
fn close(conn: i32) -> i32;
#[ext = "sqlite"]
fn exec_batch(conn: i32, sql: usize, len: usize) -> i32;
#[ext = "sqlite"]
fn execute(conn: i32, sql: usize, len: usize, params: usize, params_len: usize) -> i64;
#[ext = "sqlite"]
fn prepare(conn: i32, sql: usize, len: usize) -> i32;
#[ext = "sqlite"]
fn query(conn: i32, sql: usize, len: usize, params: usize, params_len: usize) -> i32;
#[ext = "sqlite"]
fn free_rows(rows: i32) -> i32;
#[ext = "sqlite"]
fn row_count(rows: i32) -> i32;
#[ext = "sqlite"]
fn column_count(rows: i32) -> i32;
#[ext = "sqlite"]
fn column_name(rows: i32, i: i32, out: usize, cap: usize) -> i32;
#[ext = "sqlite"]
fn cell_type(rows: i32, row: i32, column: i32) -> i32;
#[ext = "sqlite"]
fn cell_int(rows: i32, row: i32, column: i32) -> i64;
#[ext = "sqlite"]
fn cell_len(rows: i32, row: i32, column: i32) -> i32;
#[ext = "sqlite"]
fn cell_bytes(rows: i32, row: i32, column: i32, out: usize, cap: usize) -> i32;
#[ext = "sqlite"]
fn last_insert_rowid(conn: i32) -> i64;
#[ext = "sqlite"]
fn changes(conn: i32) -> i64;
#[ext = "sqlite"]
fn error_kind() -> i32;
#[ext = "sqlite"]
fn error_code(which: i32) -> i64;
#[ext = "sqlite"]
fn error_message(out: usize, cap: usize) -> i32;

use std::fmt;

/// SQLite's error codes, as `rusqlite::ffi` names the ones a program
/// compares.
pub mod ffi {
    use std::fmt;

    pub const SQLITE_ERROR: i32 = 1;
    pub const SQLITE_BUSY: i32 = 5;
    pub const SQLITE_NOMEM: i32 = 7;
    pub const SQLITE_READONLY: i32 = 8;
    pub const SQLITE_INTERRUPT: i32 = 9;
    pub const SQLITE_CANTOPEN: i32 = 14;
    pub const SQLITE_CONSTRAINT: i32 = 19;
    pub const SQLITE_MISUSE: i32 = 21;
    pub const SQLITE_AUTH: i32 = 23;

    /// What a failure's code is about, by its primary code.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ErrorCode {
        InternalMalfunction,
        PermissionDenied,
        OperationAborted,
        DatabaseBusy,
        DatabaseLocked,
        OutOfMemory,
        ReadOnly,
        OperationInterrupted,
        SystemIoFailure,
        DatabaseCorrupt,
        NotFound,
        DiskFull,
        CannotOpen,
        FileLockingProtocolFailed,
        SchemaChanged,
        TooBig,
        ConstraintViolation,
        TypeMismatch,
        ApiMisuse,
        NoLargeFileSupport,
        AuthorizationForStatementDenied,
        ParameterOutOfRange,
        NotADatabase,
        Unknown,
    }

    /// A failure SQLite gave: its kind and its extended code.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Error {
        pub code: ErrorCode,
        pub extended_code: i32,
    }

    impl Error {
        pub fn new(result_code: i32) -> Error {
            let code = match result_code & 0xff {
                2 => ErrorCode::InternalMalfunction,
                3 => ErrorCode::PermissionDenied,
                4 => ErrorCode::OperationAborted,
                5 => ErrorCode::DatabaseBusy,
                6 => ErrorCode::DatabaseLocked,
                7 => ErrorCode::OutOfMemory,
                8 => ErrorCode::ReadOnly,
                9 => ErrorCode::OperationInterrupted,
                10 => ErrorCode::SystemIoFailure,
                11 => ErrorCode::DatabaseCorrupt,
                12 => ErrorCode::NotFound,
                13 => ErrorCode::DiskFull,
                14 => ErrorCode::CannotOpen,
                15 => ErrorCode::FileLockingProtocolFailed,
                17 => ErrorCode::SchemaChanged,
                18 => ErrorCode::TooBig,
                19 => ErrorCode::ConstraintViolation,
                20 => ErrorCode::TypeMismatch,
                21 => ErrorCode::ApiMisuse,
                22 => ErrorCode::NoLargeFileSupport,
                23 => ErrorCode::AuthorizationForStatementDenied,
                25 => ErrorCode::ParameterOutOfRange,
                26 => ErrorCode::NotADatabase,
                _ => ErrorCode::Unknown,
            };
            Error {
                code,
                extended_code: result_code,
            }
        }
    }

    impl fmt::Display for Error {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "Error code {}: {:?}", self.extended_code, self.code)
        }
    }

    impl std::error::Error for Error {}
}

/// A value's type in SQLite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    Null,
    Integer,
    Real,
    Text,
    Blob,
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Type::Null => "Null",
            Type::Integer => "Integer",
            Type::Real => "Real",
            Type::Text => "Text",
            Type::Blob => "Blob",
        };
        f.write_str(name)
    }
}

/// What can go wrong.
#[derive(Debug)]
pub enum Error {
    /// SQLite's failure, and its message.
    SqliteFailure(ffi::Error, Option<String>),
    /// A column's value can't be the type asked for (`FromSql`).
    FromSqlConversionFailure(usize, Type, String),
    IntegralValueOutOfRange(usize, i64),
    QueryReturnedNoRows,
    InvalidColumnIndex(usize),
    InvalidColumnName(String),
    InvalidColumnType(usize, String, Type),
    InvalidParameterCount(usize, usize),
    ExecuteReturnedResults,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::SqliteFailure(err, None) => write!(f, "{}", err),
            Error::SqliteFailure(_, Some(s)) => write!(f, "{}", s),
            Error::FromSqlConversionFailure(i, t, err) => {
                write!(
                    f,
                    "Conversion error from type {} at index: {}, {}",
                    t, i, err
                )
            }
            Error::IntegralValueOutOfRange(col, val) => {
                write!(f, "Integer {} out of range at index {}", val, col)
            }
            Error::QueryReturnedNoRows => write!(f, "Query returned no rows"),
            Error::InvalidColumnIndex(i) => write!(f, "Invalid column index: {}", i),
            Error::InvalidColumnName(name) => write!(f, "Invalid column name: {}", name),
            Error::InvalidColumnType(i, name, t) => {
                write!(
                    f,
                    "Invalid column type {} at index: {}, name: {}",
                    t, i, name
                )
            }
            Error::InvalidParameterCount(i1, n1) => write!(
                f,
                "Wrong number of parameters passed to query. Got {}, needed {}",
                i1, n1
            ),
            Error::ExecuteReturnedResults => {
                write!(f, "Execute returned results - did you mean to call query?")
            }
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// The last failure the extension kept, as an `Error`.
fn last_error() -> Error {
    let mut buf = vec![0u8; 512];
    let n = error_message(buf.as_mut_ptr() as usize, buf.len());
    buf.truncate(n.max(0) as usize);
    let message = String::from_utf8(buf).unwrap_or_default();
    match error_kind() {
        2 => Error::ExecuteReturnedResults,
        3 => Error::InvalidParameterCount(error_code(0) as usize, error_code(1) as usize),
        _ => Error::SqliteFailure(ffi::Error::new(error_code(0) as i32), Some(message)),
    }
}

pub mod types {
    use super::Type;

    /// An owned value.
    #[derive(Clone, Debug, PartialEq)]
    pub enum Value {
        Null,
        Integer(i64),
        Real(f64),
        Text(String),
        Blob(Vec<u8>),
    }

    impl Value {
        pub fn data_type(&self) -> Type {
            match self {
                Value::Null => Type::Null,
                Value::Integer(_) => Type::Integer,
                Value::Real(_) => Type::Real,
                Value::Text(_) => Type::Text,
                Value::Blob(_) => Type::Blob,
            }
        }
    }

    /// Why a value isn't the type asked for.
    #[derive(Debug, PartialEq)]
    pub enum FromSqlError {
        InvalidType,
        OutOfRange(i64),
        Other(String),
    }

    pub type FromSqlResult<T> = Result<T, FromSqlError>;

    /// A type a column's value can be read as (`row.get::<_, T>(i)`).
    pub trait FromSql: Sized {
        fn column_result(value: &Value) -> FromSqlResult<Self>;
    }

    impl FromSql for i64 {
        fn column_result(value: &Value) -> FromSqlResult<Self> {
            match value {
                Value::Integer(i) => Ok(*i),
                _ => Err(FromSqlError::InvalidType),
            }
        }
    }

    impl FromSql for i32 {
        fn column_result(value: &Value) -> FromSqlResult<Self> {
            match value {
                Value::Integer(i) => {
                    if *i < i32::MIN as i64 || *i > i32::MAX as i64 {
                        Err(FromSqlError::OutOfRange(*i))
                    } else {
                        Ok(*i as i32)
                    }
                }
                _ => Err(FromSqlError::InvalidType),
            }
        }
    }

    impl FromSql for u32 {
        fn column_result(value: &Value) -> FromSqlResult<Self> {
            match value {
                Value::Integer(i) => {
                    if *i < 0 || *i > u32::MAX as i64 {
                        Err(FromSqlError::OutOfRange(*i))
                    } else {
                        Ok(*i as u32)
                    }
                }
                _ => Err(FromSqlError::InvalidType),
            }
        }
    }

    impl FromSql for usize {
        fn column_result(value: &Value) -> FromSqlResult<Self> {
            match value {
                Value::Integer(i) => {
                    if *i < 0 {
                        Err(FromSqlError::OutOfRange(*i))
                    } else {
                        Ok(*i as usize)
                    }
                }
                _ => Err(FromSqlError::InvalidType),
            }
        }
    }

    impl FromSql for f64 {
        fn column_result(value: &Value) -> FromSqlResult<Self> {
            match value {
                Value::Integer(i) => Ok(*i as f64),
                Value::Real(r) => Ok(*r),
                _ => Err(FromSqlError::InvalidType),
            }
        }
    }

    impl FromSql for bool {
        fn column_result(value: &Value) -> FromSqlResult<Self> {
            match value {
                Value::Integer(i) => Ok(*i != 0),
                _ => Err(FromSqlError::InvalidType),
            }
        }
    }

    impl FromSql for String {
        fn column_result(value: &Value) -> FromSqlResult<Self> {
            match value {
                Value::Text(t) => Ok(t.clone()),
                _ => Err(FromSqlError::InvalidType),
            }
        }
    }

    impl FromSql for Vec<u8> {
        fn column_result(value: &Value) -> FromSqlResult<Self> {
            match value {
                Value::Blob(b) => Ok(b.clone()),
                _ => Err(FromSqlError::InvalidType),
            }
        }
    }

    impl FromSql for Value {
        fn column_result(value: &Value) -> FromSqlResult<Self> {
            Ok(value.clone())
        }
    }

    impl<T: FromSql> FromSql for Option<T> {
        fn column_result(value: &Value) -> FromSqlResult<Self> {
            match value {
                Value::Null => Ok(None),
                v => T::column_result(v).map(Some),
            }
        }
    }

    /// A value a statement's parameter can take.
    pub trait ToSql {
        fn to_sql(&self) -> super::Result<Value>;
    }

    impl ToSql for i64 {
        fn to_sql(&self) -> super::Result<Value> {
            Ok(Value::Integer(*self))
        }
    }
    impl ToSql for i32 {
        fn to_sql(&self) -> super::Result<Value> {
            Ok(Value::Integer(*self as i64))
        }
    }
    impl ToSql for u32 {
        fn to_sql(&self) -> super::Result<Value> {
            Ok(Value::Integer(*self as i64))
        }
    }
    impl ToSql for usize {
        fn to_sql(&self) -> super::Result<Value> {
            Ok(Value::Integer(*self as i64))
        }
    }
    impl ToSql for f64 {
        fn to_sql(&self) -> super::Result<Value> {
            Ok(Value::Real(*self))
        }
    }
    impl ToSql for bool {
        fn to_sql(&self) -> super::Result<Value> {
            Ok(Value::Integer(*self as i64))
        }
    }
    impl ToSql for str {
        fn to_sql(&self) -> super::Result<Value> {
            Ok(Value::Text(self.to_string()))
        }
    }
    impl ToSql for String {
        fn to_sql(&self) -> super::Result<Value> {
            Ok(Value::Text(self.clone()))
        }
    }
    impl ToSql for [u8] {
        fn to_sql(&self) -> super::Result<Value> {
            Ok(Value::Blob(self.to_vec()))
        }
    }
    impl ToSql for Vec<u8> {
        fn to_sql(&self) -> super::Result<Value> {
            Ok(Value::Blob(self.clone()))
        }
    }
    impl ToSql for Value {
        fn to_sql(&self) -> super::Result<Value> {
            Ok(self.clone())
        }
    }
    impl<T: ToSql> ToSql for Option<T> {
        fn to_sql(&self) -> super::Result<Value> {
            match self {
                Some(v) => v.to_sql(),
                None => Ok(Value::Null),
            }
        }
    }
    impl<T: ToSql + ?Sized> ToSql for &T {
        fn to_sql(&self) -> super::Result<Value> {
            (**self).to_sql()
        }
    }
}

pub use types::{FromSql, ToSql};
use types::{FromSqlError, Value};

/// The parameters of a statement: `()`, `[]`, a tuple of `ToSql`s, or
/// `&[&dyn ToSql]` (what `params!` makes).
pub trait Params {
    fn values(self) -> Result<Vec<Value>>;
}

impl Params for () {
    fn values(self) -> Result<Vec<Value>> {
        Ok(Vec::new())
    }
}

impl Params for [&dyn ToSql; 0] {
    fn values(self) -> Result<Vec<Value>> {
        Ok(Vec::new())
    }
}

impl Params for &[&dyn ToSql] {
    fn values(self) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        for p in self.iter() {
            out.push(p.to_sql()?);
        }
        Ok(out)
    }
}

impl<A: ToSql> Params for (A,) {
    fn values(self) -> Result<Vec<Value>> {
        Ok(vec![self.0.to_sql()?])
    }
}
impl<A: ToSql, B: ToSql> Params for (A, B) {
    fn values(self) -> Result<Vec<Value>> {
        Ok(vec![self.0.to_sql()?, self.1.to_sql()?])
    }
}
impl<A: ToSql, B: ToSql, C: ToSql> Params for (A, B, C) {
    fn values(self) -> Result<Vec<Value>> {
        Ok(vec![self.0.to_sql()?, self.1.to_sql()?, self.2.to_sql()?])
    }
}
impl<A: ToSql, B: ToSql, C: ToSql, D: ToSql> Params for (A, B, C, D) {
    fn values(self) -> Result<Vec<Value>> {
        Ok(vec![
            self.0.to_sql()?,
            self.1.to_sql()?,
            self.2.to_sql()?,
            self.3.to_sql()?,
        ])
    }
}
impl<A: ToSql, B: ToSql, C: ToSql, D: ToSql, E: ToSql> Params for (A, B, C, D, E) {
    fn values(self) -> Result<Vec<Value>> {
        Ok(vec![
            self.0.to_sql()?,
            self.1.to_sql()?,
            self.2.to_sql()?,
            self.3.to_sql()?,
            self.4.to_sql()?,
        ])
    }
}
impl<A: ToSql, B: ToSql, C: ToSql, D: ToSql, E: ToSql, F: ToSql> Params for (A, B, C, D, E, F) {
    fn values(self) -> Result<Vec<Value>> {
        Ok(vec![
            self.0.to_sql()?,
            self.1.to_sql()?,
            self.2.to_sql()?,
            self.3.to_sql()?,
            self.4.to_sql()?,
            self.5.to_sql()?,
        ])
    }
}
impl<A: ToSql, B: ToSql, C: ToSql, D: ToSql, E: ToSql, F: ToSql, G: ToSql> Params
    for (A, B, C, D, E, F, G)
{
    fn values(self) -> Result<Vec<Value>> {
        Ok(vec![
            self.0.to_sql()?,
            self.1.to_sql()?,
            self.2.to_sql()?,
            self.3.to_sql()?,
            self.4.to_sql()?,
            self.5.to_sql()?,
            self.6.to_sql()?,
        ])
    }
}
impl<A: ToSql, B: ToSql, C: ToSql, D: ToSql, E: ToSql, F: ToSql, G: ToSql, H: ToSql> Params
    for (A, B, C, D, E, F, G, H)
{
    fn values(self) -> Result<Vec<Value>> {
        Ok(vec![
            self.0.to_sql()?,
            self.1.to_sql()?,
            self.2.to_sql()?,
            self.3.to_sql()?,
            self.4.to_sql()?,
            self.5.to_sql()?,
            self.6.to_sql()?,
            self.7.to_sql()?,
        ])
    }
}

/// Parameters as the host reads them: a tag and the value, for each.
fn encode(values: &[Value]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in values {
        match v {
            Value::Null => out.push(0u8),
            Value::Integer(i) => {
                out.push(1u8);
                out.extend_from_slice(&i.to_le_bytes());
            }
            Value::Real(r) => {
                out.push(2u8);
                out.extend_from_slice(&r.to_bits().to_le_bytes());
            }
            Value::Text(t) => {
                out.push(3u8);
                out.extend_from_slice(&(t.len() as u32).to_le_bytes());
                out.extend_from_slice(t.as_bytes());
            }
            Value::Blob(b) => {
                out.push(4u8);
                out.extend_from_slice(&(b.len() as u32).to_le_bytes());
                out.extend_from_slice(b);
            }
        }
    }
    out
}

/// How to open a database: `OpenFlags::SQLITE_OPEN_READ_ONLY`, or the
/// default (read-write, made if it's missing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenFlags {
    bits: i32,
}

impl OpenFlags {
    pub const SQLITE_OPEN_READ_ONLY: OpenFlags = OpenFlags { bits: 0x1 };
    pub const SQLITE_OPEN_READ_WRITE: OpenFlags = OpenFlags { bits: 0x2 };
    pub const SQLITE_OPEN_CREATE: OpenFlags = OpenFlags { bits: 0x4 };
    pub const SQLITE_OPEN_URI: OpenFlags = OpenFlags { bits: 0x40 };
    pub const SQLITE_OPEN_NO_MUTEX: OpenFlags = OpenFlags { bits: 0x8000 };

    pub fn contains(&self, other: OpenFlags) -> bool {
        self.bits & other.bits == other.bits
    }
}

impl std::ops::BitOr for OpenFlags {
    type Output = OpenFlags;
    fn bitor(self, other: OpenFlags) -> OpenFlags {
        OpenFlags {
            bits: self.bits | other.bits,
        }
    }
}

impl Default for OpenFlags {
    fn default() -> OpenFlags {
        OpenFlags {
            bits: 0x2 | 0x4 | 0x40 | 0x8000,
        }
    }
}

/// A connection to a database.
pub struct Connection {
    handle: i32,
}

impl Connection {
    /// Opens the database `path` names, in a directory the program's
    /// sandbox grants (made if it's missing, where it may write).
    pub fn open<P: AsRef<std::path::Path>>(path: P) -> Result<Connection> {
        Connection::open_with_flags(path, OpenFlags::default())
    }

    pub fn open_with_flags<P: AsRef<std::path::Path>>(
        path: P,
        flags: OpenFlags,
    ) -> Result<Connection> {
        let path = path.as_ref().to_string_lossy().to_string();
        let read_only = flags.contains(OpenFlags::SQLITE_OPEN_READ_ONLY) as i32;
        let handle = open(path.as_ptr() as usize, path.len(), read_only);
        if handle < 0 {
            return Err(last_error());
        }
        Ok(Connection { handle })
    }

    /// A database in memory, gone when it closes.
    pub fn open_in_memory() -> Result<Connection> {
        Connection::open(":memory:")
    }

    /// Runs the statements in `sql`, which take no parameters.
    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        if exec_batch(self.handle, sql.as_ptr() as usize, sql.len()) < 0 {
            return Err(last_error());
        }
        Ok(())
    }

    /// Runs one statement with `params`: the number of rows it changed.
    pub fn execute<P: Params>(&self, sql: &str, params: P) -> Result<usize> {
        let encoded = encode(&params.values()?);
        let n = execute(
            self.handle,
            sql.as_ptr() as usize,
            sql.len(),
            encoded.as_ptr() as usize,
            encoded.len(),
        );
        if n < 0 {
            return Err(last_error());
        }
        Ok(n as usize)
    }

    /// A statement, checked now and run by `query_map`, `query_row` or
    /// `execute`.
    pub fn prepare(&self, sql: &str) -> Result<Statement<'_>> {
        let columns = prepare(self.handle, sql.as_ptr() as usize, sql.len());
        if columns < 0 {
            return Err(last_error());
        }
        Ok(Statement {
            conn: self,
            sql: sql.to_string(),
        })
    }

    /// Runs a query and gives `f`'s value for its first row
    /// (`Error::QueryReturnedNoRows` if it has none).
    pub fn query_row<T, P, F>(&self, sql: &str, params: P, f: F) -> Result<T>
    where
        P: Params,
        F: FnOnce(&Row<'_>) -> Result<T>,
    {
        let mut stmt = self.prepare(sql)?;
        stmt.query_row(params, f)
    }

    /// The rowid of the last row inserted.
    pub fn last_insert_rowid(&self) -> i64 {
        last_insert_rowid(self.handle)
    }

    /// How many rows the last statement changed.
    pub fn changes(&self) -> u64 {
        changes(self.handle) as u64
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        close(self.handle);
    }
}

/// A query's rows as the host kept them; freed when dropped.
struct RowSet {
    handle: i32,
    names: Vec<String>,
    len: usize,
}

impl RowSet {
    fn run(conn: i32, sql: &str, values: &[Value]) -> Result<RowSet> {
        let encoded = encode(values);
        let handle = query(
            conn,
            sql.as_ptr() as usize,
            sql.len(),
            encoded.as_ptr() as usize,
            encoded.len(),
        );
        if handle < 0 {
            return Err(last_error());
        }
        let mut names = Vec::new();
        let columns = column_count(handle);
        for i in 0..columns {
            let mut buf = vec![0u8; 256];
            let mut n = column_name(handle, i, buf.as_mut_ptr() as usize, buf.len());
            if n == -2 {
                buf = vec![0u8; 65536];
                n = column_name(handle, i, buf.as_mut_ptr() as usize, buf.len());
            }
            buf.truncate(n.max(0) as usize);
            names.push(String::from_utf8(buf).unwrap_or_default());
        }
        let len = row_count(handle) as usize;
        Ok(RowSet { handle, names, len })
    }

    fn value(&self, row: usize, column: usize) -> Value {
        let (r, c) = (row as i32, column as i32);
        match cell_type(self.handle, r, c) {
            1 => Value::Integer(cell_int(self.handle, r, c)),
            2 => Value::Real(f64::from_bits(cell_int(self.handle, r, c) as u64)),
            3 | 4 => {
                let mut buf = vec![0u8; cell_len(self.handle, r, c) as usize];
                let n = cell_bytes(self.handle, r, c, buf.as_mut_ptr() as usize, buf.len());
                buf.truncate(n.max(0) as usize);
                if cell_type(self.handle, r, c) == 3 {
                    Value::Text(String::from_utf8(buf).unwrap_or_default())
                } else {
                    Value::Blob(buf)
                }
            }
            _ => Value::Null,
        }
    }
}

impl Drop for RowSet {
    fn drop(&mut self) {
        free_rows(self.handle);
    }
}

/// A prepared statement.
pub struct Statement<'conn> {
    conn: &'conn Connection,
    sql: String,
}

impl<'conn> Statement<'conn> {
    /// Runs it with `params`, mapping each row with `f`.
    pub fn query_map<T, P, F>(&mut self, params: P, f: F) -> Result<MappedRows<'_, F, T>>
    where
        P: Params,
        F: FnMut(&Row<'_>) -> Result<T>,
    {
        let rows = RowSet::run(self.conn.handle, &self.sql, &params.values()?)?;
        Ok(MappedRows {
            rows,
            at: 0,
            map: f,
            _stmt: std::marker::PhantomData,
            _t: std::marker::PhantomData,
        })
    }

    /// Runs it and gives `f`'s value for the first row.
    pub fn query_row<T, P, F>(&mut self, params: P, f: F) -> Result<T>
    where
        P: Params,
        F: FnOnce(&Row<'_>) -> Result<T>,
    {
        let rows = RowSet::run(self.conn.handle, &self.sql, &params.values()?)?;
        if rows.len == 0 {
            return Err(Error::QueryReturnedNoRows);
        }
        let row = Row {
            rows: &rows,
            index: 0,
        };
        f(&row)
    }

    /// Runs it with `params`: the number of rows it changed.
    pub fn execute<P: Params>(&mut self, params: P) -> Result<usize> {
        self.conn.execute(&self.sql, params)
    }
}

/// A row of a query.
pub struct Row<'stmt> {
    rows: &'stmt RowSet,
    index: usize,
}

/// A column, by its index or its name (`row.get(0)`, `row.get("id")`).
pub trait RowIndex {
    fn idx(&self, names: &[String]) -> Result<usize>;
}

impl RowIndex for usize {
    fn idx(&self, names: &[String]) -> Result<usize> {
        if *self >= names.len() {
            Err(Error::InvalidColumnIndex(*self))
        } else {
            Ok(*self)
        }
    }
}

impl RowIndex for &str {
    fn idx(&self, names: &[String]) -> Result<usize> {
        for (i, n) in names.iter().enumerate() {
            if n.eq_ignore_ascii_case(self) {
                return Ok(i);
            }
        }
        Err(Error::InvalidColumnName(self.to_string()))
    }
}

impl<'stmt> Row<'stmt> {
    /// Column `idx`'s value as a `T`.
    pub fn get<I: RowIndex, T: FromSql>(&self, idx: I) -> Result<T> {
        let i = idx.idx(&self.rows.names)?;
        let value = self.rows.value(self.index, i);
        match T::column_result(&value) {
            Ok(v) => Ok(v),
            Err(FromSqlError::InvalidType) => Err(Error::InvalidColumnType(
                i,
                self.rows.names[i].clone(),
                value.data_type(),
            )),
            Err(FromSqlError::OutOfRange(n)) => Err(Error::IntegralValueOutOfRange(i, n)),
            Err(FromSqlError::Other(m)) => {
                Err(Error::FromSqlConversionFailure(i, value.data_type(), m))
            }
        }
    }
}

/// A query's rows, each mapped by a closure: an iterator of `Result<T>`.
pub struct MappedRows<'stmt, F, T> {
    rows: RowSet,
    at: usize,
    map: F,
    _stmt: std::marker::PhantomData<&'stmt ()>,
    _t: std::marker::PhantomData<T>,
}

impl<'stmt, T, F> Iterator for MappedRows<'stmt, F, T>
where
    F: FnMut(&Row<'_>) -> Result<T>,
{
    type Item = Result<T>;
    fn next(&mut self) -> Option<Result<T>> {
        if self.at >= self.rows.len {
            return None;
        }
        let row = Row {
            rows: &self.rows,
            index: self.at,
        };
        self.at += 1;
        Some((self.map)(&row))
    }
}

/// `query_row(..).optional()`: `None` for no row.
pub trait OptionalExtension<T> {
    fn optional(self) -> Result<Option<T>>;
}

impl<T> OptionalExtension<T> for Result<T> {
    fn optional(self) -> Result<Option<T>> {
        match self {
            Ok(v) => Ok(Some(v)),
            Err(Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }
}
