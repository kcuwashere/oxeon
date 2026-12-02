// A to-do list kept in a JSON file (`data/todo.json`), with a small JSON
// reader and writer of its own.
//
//     oxeon run todo.ox -- add "water the plants" home
//     oxeon run todo.ox -- list
//     oxeon run todo.ox -- done 1
//     oxeon run todo.ox -- tags
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::fmt;
use std::fs;
use std::process;

const FILE: &str = "data/todo.json";

/// A JSON value.
#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

/// Why a JSON text couldn't be read: what was wrong, and where.
#[derive(Debug)]
struct ParseError {
    message: String,
    at: usize,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} at byte {}", self.message, self.at)
    }
}

impl Error for ParseError {}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Parser<'a> {
    fn error<T>(&self, message: &str) -> Result<T, ParseError> {
        Err(ParseError {
            message: message.to_string(),
            at: self.at,
        })
    }

    fn skip_space(&mut self) {
        while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_whitespace() {
            self.at += 1;
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), ParseError> {
        self.skip_space();
        if self.at < self.bytes.len() && self.bytes[self.at] == byte {
            self.at += 1;
            Ok(())
        } else {
            self.error(&format!("expected `{}`", byte as char))
        }
    }

    fn value(&mut self) -> Result<Json, ParseError> {
        self.skip_space();
        let Some(&first) = self.bytes.get(self.at) else {
            return self.error("unexpected end");
        };
        match first {
            b'n' => self.word("null", Json::Null),
            b't' => self.word("true", Json::Bool(true)),
            b'f' => self.word("false", Json::Bool(false)),
            b'"' => Ok(Json::Text(self.text()?)),
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                self.skip_space();
                if self.bytes.get(self.at) == Some(&b']') {
                    self.at += 1;
                    return Ok(Json::List(items));
                }
                loop {
                    items.push(self.value()?);
                    self.skip_space();
                    match self.bytes.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b']') => {
                            self.at += 1;
                            return Ok(Json::List(items));
                        }
                        _ => return self.error("expected `,` or `]`"),
                    }
                }
            }
            b'{' => {
                self.at += 1;
                let mut fields = Vec::new();
                self.skip_space();
                if self.bytes.get(self.at) == Some(&b'}') {
                    self.at += 1;
                    return Ok(Json::Object(fields));
                }
                loop {
                    self.skip_space();
                    let key = self.text()?;
                    self.expect(b':')?;
                    let value = self.value()?;
                    fields.push((key, value));
                    self.skip_space();
                    match self.bytes.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b'}') => {
                            self.at += 1;
                            return Ok(Json::Object(fields));
                        }
                        _ => return self.error("expected `,` or `}`"),
                    }
                }
            }
            b'-' | b'0'..=b'9' => {
                let start = self.at;
                while self.at < self.bytes.len()
                    && matches!(self.bytes[self.at], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    self.at += 1;
                }
                let text = String::from_utf8_lossy(&self.bytes[start..self.at]).to_string();
                match text.parse::<f64>() {
                    Ok(n) => Ok(Json::Number(n)),
                    Err(_) => self.error("bad number"),
                }
            }
            _ => self.error("unexpected character"),
        }
    }

    fn word(&mut self, word: &str, value: Json) -> Result<Json, ParseError> {
        if self.bytes[self.at..].starts_with(word.as_bytes()) {
            self.at += word.len();
            Ok(value)
        } else {
            self.error("unknown word")
        }
    }

    fn text(&mut self) -> Result<String, ParseError> {
        if self.bytes.get(self.at) != Some(&b'"') {
            return self.error("expected text");
        }
        self.at += 1;
        let mut out = Vec::new();
        loop {
            let Some(&b) = self.bytes.get(self.at) else {
                return self.error("unterminated text");
            };
            self.at += 1;
            match b {
                b'"' => break,
                b'\\' => {
                    let Some(&escaped) = self.bytes.get(self.at) else {
                        return self.error("unterminated escape");
                    };
                    self.at += 1;
                    out.push(match escaped {
                        b'n' => b'\n',
                        b't' => b'\t',
                        other => other,
                    });
                }
                other => out.push(other),
            }
        }
        Ok(String::from_utf8_lossy(&out).to_string())
    }
}

fn parse(text: &str) -> Result<Json, ParseError> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        at: 0,
    };
    let value = parser.value()?;
    parser.skip_space();
    if parser.at != text.len() {
        return parser.error("trailing characters");
    }
    Ok(value)
}

/// `text` as a JSON string, quoted and escaped.
fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `value` as JSON text, indented by `depth` levels.
fn write_json(value: &Json, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth + 1);
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Number(n) => out.push_str(&n.to_string()),
        Json::Text(t) => out.push_str(&quote(t)),
        Json::List(items) if items.is_empty() => out.push_str("[]"),
        Json::List(items) => {
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                out.push_str(&pad);
                write_json(item, depth + 1, out);
                out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
            }
            out.push_str(&"  ".repeat(depth));
            out.push(']');
        }
        Json::Object(fields) => {
            out.push_str("{\n");
            for (i, (key, item)) in fields.iter().enumerate() {
                out.push_str(&pad);
                out.push_str(&quote(key));
                out.push_str(": ");
                write_json(item, depth + 1, out);
                out.push_str(if i + 1 < fields.len() { ",\n" } else { "\n" });
            }
            out.push_str(&"  ".repeat(depth));
            out.push('}');
        }
    }
}

/// One thing to do.
#[derive(Debug, Clone, PartialEq)]
struct Task {
    id: u32,
    text: String,
    done: bool,
    tags: Vec<String>,
}

impl Task {
    fn to_json(&self) -> Json {
        Json::Object(vec![
            ("id".to_string(), Json::Number(self.id as f64)),
            ("text".to_string(), Json::Text(self.text.clone())),
            ("done".to_string(), Json::Bool(self.done)),
            (
                "tags".to_string(),
                Json::List(self.tags.iter().map(|t| Json::Text(t.clone())).collect()),
            ),
        ])
    }

    fn from_json(value: &Json) -> Result<Task, Box<dyn Error>> {
        let Json::Object(fields) = value else {
            return Err("a task isn't an object".into());
        };
        let field = |name: &str| -> Result<&Json, Box<dyn Error>> {
            fields
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, v)| v)
                .ok_or_else(|| format!("a task has no `{name}`").into())
        };
        let id = match field("id")? {
            Json::Number(n) => *n as u32,
            _ => return Err("a task's id isn't a number".into()),
        };
        let text = match field("text")? {
            Json::Text(t) => t.clone(),
            _ => return Err("a task's text isn't text".into()),
        };
        let done = matches!(field("done")?, Json::Bool(true));
        let mut tags = Vec::new();
        if let Json::List(items) = field("tags")? {
            for item in items {
                if let Json::Text(t) = item {
                    tags.push(t.clone());
                }
            }
        }
        Ok(Task {
            id,
            text,
            done,
            tags,
        })
    }
}

fn load() -> Result<Vec<Task>, Box<dyn Error>> {
    let text = match fs::read_to_string(FILE) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let Json::List(items) = parse(&text)? else {
        return Err("the file doesn't hold a list".into());
    };
    let mut tasks = Vec::new();
    for item in &items {
        tasks.push(Task::from_json(item)?);
    }
    Ok(tasks)
}

fn save(tasks: &[Task]) -> Result<(), Box<dyn Error>> {
    let list = Json::List(tasks.iter().map(|t| t.to_json()).collect());
    let mut out = String::new();
    write_json(&list, 0, &mut out);
    out.push('\n');
    fs::write(FILE, out)?;
    Ok(())
}

fn find(tasks: &mut [Task], arg: Option<&String>) -> Result<usize, Box<dyn Error>> {
    let id: u32 = arg.ok_or("which task? give its number")?.parse()?;
    tasks
        .iter()
        .position(|t| t.id == id)
        .ok_or_else(|| format!("there's no task {id}").into())
}

fn run(args: &[String]) -> Result<(), Box<dyn Error>> {
    let mut tasks = load()?;
    match args.first().map(|s| s.as_str()) {
        Some("add") => {
            let text = args.get(1).ok_or("what to do? give its text")?;
            let id = tasks.iter().map(|t| t.id).max().unwrap_or(0) + 1;
            tasks.push(Task {
                id,
                text: text.clone(),
                done: false,
                tags: args[2..].to_vec(),
            });
            save(&tasks)?;
            println!("added {id}");
        }
        Some("done") => {
            let i = find(&mut tasks, args.get(1))?;
            tasks[i].done = true;
            save(&tasks)?;
            println!("done: {}", tasks[i].text);
        }
        Some("remove") => {
            let i = find(&mut tasks, args.get(1))?;
            let task = tasks.remove(i);
            save(&tasks)?;
            println!("removed: {}", task.text);
        }
        Some("list") | None => {
            if tasks.is_empty() {
                println!("nothing to do");
            }
            for t in &tasks {
                let mark = if t.done { "x" } else { " " };
                let tags = if t.tags.is_empty() {
                    String::new()
                } else {
                    format!(" #{}", t.tags.join(" #"))
                };
                println!("[{mark}] {}. {}{tags}", t.id, t.text);
            }
        }
        Some("tags") => {
            let mut counts: HashMap<&str, usize> = HashMap::new();
            for t in tasks.iter().filter(|t| !t.done) {
                for tag in &t.tags {
                    *counts.entry(tag.as_str()).or_insert(0) += 1;
                }
            }
            let mut counts: Vec<(&str, usize)> = counts.into_iter().collect();
            counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            for (tag, n) in counts {
                println!("{tag}: {n}");
            }
        }
        Some(other) => return Err(format!("unknown command `{other}`").into()),
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("todo: {e}");
        process::exit(1);
    }
}
