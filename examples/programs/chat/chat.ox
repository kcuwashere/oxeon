//! A chat server: everyone connected sees what everyone says.
//!
//! `chat <port> <clients>` listens on 127.0.0.1 (port 0: one the system
//! picks, which it prints), and serves until `clients` clients have come
//! and gone. Each client's first line is its name; then each line it sends
//! goes to everyone, and everyone hears when it joins and leaves.
//!
//! A thread per client reads what it says; one more, the broadcaster,
//! takes what happens from a channel, logs it and writes it to every
//! client, whose writing halves the threads share behind a `Mutex`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

/// What happens in the room.
enum Event {
    Joined(u64, String),
    Said(u64, String, String),
    Left(u64, String),
}

/// The clients' writing halves, by id.
type Clients = Arc<Mutex<HashMap<u64, TcpStream>>>;

/// Writes `line` to every client; one that's gone is skipped (its reader
/// sees it leave).
fn broadcast(clients: &Clients, line: &str) {
    let mut clients = clients.lock().unwrap();
    let mut ids: Vec<u64> = clients.keys().copied().collect();
    ids.sort();
    for id in ids {
        if let Some(stream) = clients.get_mut(&id) {
            let _ = stream.write_all(line.as_bytes());
            let _ = stream.write_all(b"\n");
        }
    }
}

/// Takes events until every sender is gone: logs each and tells everyone.
/// Returns how many messages there were.
fn broadcaster(events: Receiver<Event>, clients: Clients) -> usize {
    let mut said = 0;
    for event in events {
        let line = match event {
            Event::Joined(id, name) => {
                println!("join {id} {name}");
                format!("* {name} joined")
            }
            Event::Said(id, name, text) => {
                said += 1;
                println!("message {id} {name}: {text}");
                format!("{name}: {text}")
            }
            Event::Left(id, name) => {
                println!("leave {id} {name}");
                format!("* {name} left")
            }
        };
        broadcast(&clients, &line);
    }
    said
}

/// One client's life: its name, then what it says, until it goes.
fn serve(id: u64, stream: TcpStream, clients: Clients, events: Sender<Event>) {
    let writer = match stream.try_clone() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("client {id}: {e}");
            return;
        }
    };
    let mut lines = BufReader::new(stream).lines();
    let name = match lines.next() {
        Some(Ok(name)) if !name.trim().is_empty() => name.trim().to_string(),
        _ => return,
    };
    clients.lock().unwrap().insert(id, writer);
    events.send(Event::Joined(id, name.clone())).unwrap();
    for line in lines {
        match line {
            Ok(text) => events.send(Event::Said(id, name.clone(), text)).unwrap(),
            Err(_) => break,
        }
    }
    clients.lock().unwrap().remove(&id);
    events.send(Event::Left(id, name)).unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: chat <port> <clients>");
        std::process::exit(2);
    }
    let port: u16 = args[1].parse().expect("a port");
    let expected: u64 = args[2].parse().expect("a number of clients");
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("listening");
    println!("listening on {}", listener.local_addr().unwrap());
    std::io::stdout().flush().unwrap();

    let clients: Clients = Arc::new(Mutex::new(HashMap::new()));
    let (events, inbox) = mpsc::channel();
    let room = {
        let clients = Arc::clone(&clients);
        thread::spawn(move || broadcaster(inbox, clients))
    };
    let mut served = Vec::new();
    for id in 1..=expected {
        let (stream, _) = listener.accept().expect("a client");
        let clients = Arc::clone(&clients);
        let events = events.clone();
        served.push(thread::spawn(move || serve(id, stream, clients, events)));
    }
    for client in served {
        client.join().unwrap();
    }
    drop(events);
    let said = room.join().unwrap();
    println!("done: {expected} clients, {said} messages");
}
