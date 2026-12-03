// Fetches a page over HTTP/1.1 and reports what came back: the status
// line, the headers asked for and the body's size, or the body itself.
//
//     oxeon run fetch.ox -- http://localhost:8000/
//     oxeon run fetch.ox -- -H content-type -b http://localhost:8000/notes.txt
//     oxeon run fetch.ox -- -o out/page.html http://localhost:8000/
//
// Like `curl --fail`, it exits with 22 when the server answers with an
// error (400 and up), 7 when it can't connect, 3 for a URL it can't use
// and 2 for other mistakes in its arguments.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process;

/// What to fetch, and what to show of it.
struct Request {
    host: String,
    port: u16,
    path: String,
    headers: Vec<String>,
    body: bool,
    save: Option<String>,
}

/// A response: its status line, headers and body.
struct Response {
    status: String,
    code: u32,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Response {
    /// The first header named `name`, without regard to case.
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn usage() -> ! {
    eprintln!("usage: fetch [-H header]... [-b] [-o file] http://host[:port]/path");
    process::exit(2)
}

fn fail(code: i32, message: &str) -> ! {
    eprintln!("fetch: {}", message);
    process::exit(code)
}

/// `http://host[:port][/path]`: the host, port and path.
fn parse_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = match url.strip_prefix("http://") {
        Some(rest) => rest,
        None => return Err(format!("only http:// URLs: {}", url)),
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => match port.parse::<u16>() {
            Ok(port) => (host, port),
            Err(_) => return Err(format!("bad port in {}", url)),
        },
        None => (authority, 80),
    };
    if host.is_empty() {
        return Err(format!("no host in {}", url));
    }
    Ok((host.to_string(), port, path.to_string()))
}

fn parse_args(args: &[String]) -> Request {
    let mut headers = Vec::new();
    let mut body = false;
    let mut save = None;
    let mut url = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-H" => {
                i += 1;
                match args.get(i) {
                    Some(name) => headers.push(name.clone()),
                    None => usage(),
                }
            }
            "-b" => body = true,
            "-o" => {
                i += 1;
                match args.get(i) {
                    Some(file) => save = Some(file.clone()),
                    None => usage(),
                }
            }
            arg if arg.starts_with('-') => usage(),
            arg => {
                if url.is_some() {
                    usage();
                }
                url = Some(arg.to_string());
            }
        }
        i += 1;
    }
    let url = match url {
        Some(url) => url,
        None => usage(),
    };
    let (host, port, path) = match parse_url(&url) {
        Ok(parts) => parts,
        Err(e) => fail(3, &e),
    };
    Request {
        host,
        port,
        path,
        headers,
        body,
        save,
    }
}

/// Where `needle` first starts in `bytes`.
fn find(bytes: &[u8], needle: &[u8]) -> Option<usize> {
    bytes.windows(needle.len()).position(|w| w == needle)
}

/// A body sent in chunks: each a size in hexadecimal on a line, then that
/// many bytes, until a chunk of size 0.
fn unchunk(mut bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    loop {
        let end = match find(bytes, b"\r\n") {
            Some(end) => end,
            None => return Err("a chunk without its size".to_string()),
        };
        let line = String::from_utf8_lossy(&bytes[..end]).to_string();
        let size_text = line.split(';').next().unwrap_or("").trim().to_string();
        let size = match usize::from_str_radix(&size_text, 16) {
            Ok(size) => size,
            Err(_) => return Err(format!("a chunk size that isn't one: {:?}", size_text)),
        };
        bytes = &bytes[end + 2..];
        if size == 0 {
            return Ok(body);
        }
        if bytes.len() < size + 2 {
            return Err("the body ended inside a chunk".to_string());
        }
        body.extend_from_slice(&bytes[..size]);
        bytes = &bytes[size + 2..];
    }
}

/// Splits what the server sent into its parts.
fn parse_response(raw: &[u8]) -> Result<Response, String> {
    let end = match find(raw, b"\r\n\r\n") {
        Some(end) => end,
        None => return Err("the response ended inside its headers".to_string()),
    };
    let head = String::from_utf8_lossy(&raw[..end]).to_string();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or("").to_string();
    let mut parts = status.split(' ');
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/") {
        return Err(format!("not an HTTP response: {:?}", status));
    }
    let code = match parts.next().and_then(|c| c.parse::<u32>().ok()) {
        Some(code) => code,
        None => return Err(format!("no status code: {:?}", status)),
    };
    let mut headers = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }
    }
    let mut response = Response {
        status,
        code,
        headers,
        body: Vec::new(),
    };
    let rest = &raw[end + 4..];
    let chunked = response
        .header("transfer-encoding")
        .is_some_and(|t| t.eq_ignore_ascii_case("chunked"));
    response.body = if chunked {
        unchunk(rest)?
    } else {
        match response.header("content-length") {
            Some(length) => {
                let length = match length.parse::<usize>() {
                    Ok(length) => length,
                    Err(_) => return Err(format!("a bad content-length: {}", length)),
                };
                if rest.len() < length {
                    return Err(format!(
                        "the body ended after {} of {} bytes",
                        rest.len(),
                        length
                    ));
                }
                rest[..length].to_vec()
            }
            None => rest.to_vec(),
        }
    };
    Ok(response)
}

fn fetch(request: &Request) -> Result<Response, (i32, String)> {
    let mut stream = match TcpStream::connect((request.host.as_str(), request.port)) {
        Ok(stream) => stream,
        Err(e) => {
            return Err((
                7,
                format!("can't connect to {}:{}: {}", request.host, request.port, e),
            ));
        }
    };
    let host = if request.port == 80 {
        request.host.clone()
    } else {
        format!("{}:{}", request.host, request.port)
    };
    let text = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: fetch/1.0\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        request.path, host
    );
    if let Err(e) = stream.write_all(text.as_bytes()) {
        return Err((7, format!("can't send the request: {}", e)));
    }
    let mut raw = Vec::new();
    if let Err(e) = stream.read_to_end(&mut raw) {
        return Err((7, format!("can't read the response: {}", e)));
    }
    parse_response(&raw).map_err(|e| (8, e))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let request = parse_args(&args);
    let response = match fetch(&request) {
        Ok(response) => response,
        Err((code, message)) => fail(code, &message),
    };
    println!("{}", response.status);
    for name in &request.headers {
        match response.header(name) {
            Some(value) => println!("{}: {}", name, value),
            None => println!("{}: (none)", name),
        }
    }
    if request.body {
        print!("{}", String::from_utf8_lossy(&response.body));
    } else {
        println!("body: {} bytes", response.body.len());
    }
    if let Some(file) = &request.save {
        if let Err(e) = std::fs::write(file, &response.body) {
            fail(23, &format!("can't write {}: {}", file, e));
        }
    }
    if response.code >= 400 {
        process::exit(22);
    }
}
