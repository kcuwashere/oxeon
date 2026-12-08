// A notes store on SQLite (`data/notes.db`). Built by `oxeon`, it uses the
// host extension `sqlite` (`ext::sqlite`, rusqlite's API); built by Cargo,
// `rusqlite` itself.
//
//     notes add "groceries" "eggs, milk, flour"
//     notes list
//     notes show 1
//     notes find milk
//     notes tag 1 home
//     notes rm 1
#[cfg(oxeon)]
use ext::sqlite as rusqlite;

use rusqlite::{Connection, OptionalExtension};
use std::env;
use std::process;

const DATABASE: &str = "data/notes.db";
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY, title TEXT NOT NULL UNIQUE, body TEXT NOT NULL, tag TEXT)";
const USAGE: &str =
    "usage: notes add <title> <body> | list | show <n> | find <word> | tag <n> <tag> | rm <n>";

#[derive(Debug)]
struct Note {
    id: i64,
    title: String,
    body: String,
    tag: Option<String>,
}

/// Opens the store, making its table the first time.
fn open() -> rusqlite::Result<Connection> {
    let conn = Connection::open(DATABASE)?;
    conn.execute_batch(SCHEMA)?;
    Ok(conn)
}

fn note(row: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
    Ok(Note {
        id: row.get(0)?,
        title: row.get("title")?,
        body: row.get(2)?,
        tag: row.get(3)?,
    })
}

fn all(conn: &Connection) -> rusqlite::Result<Vec<Note>> {
    let mut stmt = conn.prepare("SELECT id, title, body, tag FROM notes ORDER BY id")?;
    let notes = stmt
        .query_map([], note)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(notes)
}

fn find(conn: &Connection, word: &str) -> rusqlite::Result<Vec<Note>> {
    let pattern = format!("%{}%", word);
    let sql =
        "SELECT id, title, body, tag FROM notes WHERE title LIKE ?1 OR body LIKE ?1 ORDER BY id";
    let mut stmt = conn.prepare(sql)?;
    let mut found = Vec::new();
    for n in stmt.query_map((&pattern,), |row| note(row))? {
        found.push(n?);
    }
    Ok(found)
}

fn show(n: &Note) {
    match &n.tag {
        Some(tag) => println!("{:>3}  {} [{}]", n.id, n.title, tag),
        None => println!("{:>3}  {}", n.id, n.title),
    }
}

fn number(arg: Option<&String>) -> Result<i64, String> {
    let arg = arg.ok_or("give a note's number")?;
    arg.parse::<i64>()
        .map_err(|e| format!("`{}` isn't a number: {}", arg, e))
}

fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let conn = open()?;
    match args.first().map(|s| s.as_str()) {
        Some("add") if args.len() == 3 => {
            conn.execute(
                "INSERT INTO notes (title, body) VALUES (?1, ?2)",
                (&args[1], &args[2]),
            )?;
            println!("added note {}", conn.last_insert_rowid());
        }
        Some("list") => {
            let notes = all(&conn)?;
            if notes.is_empty() {
                println!("no notes");
            }
            for n in &notes {
                show(n);
            }
            let count: i64 = conn.query_row("SELECT count(*) FROM notes", [], |row| row.get(0))?;
            let words: i64 = conn.query_row(
                "SELECT coalesce(sum(length(body) - length(replace(body, ' ', '')) + 1), 0) FROM notes",
                [],
                |row| row.get(0),
            )?;
            println!("{} notes, {} words", count, words);
        }
        Some("show") => {
            let id = number(args.get(1))?;
            let found = conn
                .query_row(
                    "SELECT id, title, body, tag FROM notes WHERE id = ?1",
                    (id,),
                    note,
                )
                .optional()?;
            match found {
                Some(n) => {
                    show(&n);
                    println!("     {}", n.body);
                }
                None => return Err(format!("no note {}", id).into()),
            }
        }
        Some("find") if args.len() == 2 => {
            let found = find(&conn, &args[1])?;
            println!("{} found", found.len());
            for n in &found {
                show(n);
            }
        }
        Some("tag") if args.len() == 3 => {
            let id = number(args.get(1))?;
            let n = conn.execute("UPDATE notes SET tag = ?2 WHERE id = ?1", (id, &args[2]))?;
            println!("tagged {} note(s)", n);
        }
        Some("rm") => {
            let id = number(args.get(1))?;
            match conn.execute("DELETE FROM notes WHERE id = ?1", (id,))? {
                0 => return Err(format!("no note {}", id).into()),
                _ => println!("removed note {}", id),
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("notes: {}", e);
        process::exit(1);
    }
}
