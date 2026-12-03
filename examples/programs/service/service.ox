// A long-running service: each tick it takes jobs from its clients, works
// through its queue and reports now and then. It keeps its state between
// ticks, and frees what it drops: jobs move many times its memory through
// it. Reference program 6 (docs/PROGRAMS.md).
//
//     oxeon run service.ox -- 1000 1      # 1000 ticks of 1 ms

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::env;
use std::process;
use std::rc::{Rc, Weak};
use std::thread;
use std::time::{Duration, Instant};

/// Numbers that look random, the same on every run (a linear
/// congruential generator).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, below: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % below
    }
}

/// Totals the service keeps, shared by everything that reports to them.
#[derive(Default)]
struct Stats {
    done: u64,
    bytes: u64,
    checksum: u64,
    /// Jobs whose client had left by the time they were done.
    orphaned: u64,
}

/// A client: it sends jobs for a while, then leaves. Its jobs hold it
/// weakly, so a job outlives a client that's gone.
struct Client {
    id: u32,
    sent: Cell<u32>,
    received: Cell<u32>,
    closed: Rc<Cell<u32>>,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.closed.set(self.closed.get() + 1);
    }
}

/// Work to do: a payload, and who it's for.
struct Job {
    client: Weak<Client>,
    payload: Vec<u8>,
    steps: u32,
}

struct Service {
    queue: VecDeque<Job>,
    clients: HashMap<u32, Rc<Client>>,
    stats: Rc<RefCell<Stats>>,
    closed: Rc<Cell<u32>>,
    next_client: u32,
    rng: Lcg,
}

impl Service {
    fn new(seed: u64) -> Service {
        Service {
            queue: VecDeque::new(),
            clients: HashMap::new(),
            stats: Rc::new(RefCell::new(Stats::default())),
            closed: Rc::new(Cell::new(0)),
            next_client: 1,
            rng: Lcg(seed),
        }
    }

    /// New clients arrive, and each one sends a job now and then.
    fn accept(&mut self) {
        if self.clients.len() < 8 && self.rng.next(3) == 0 {
            let id = self.next_client;
            self.next_client += 1;
            let client = Client {
                id,
                sent: Cell::new(0),
                received: Cell::new(0),
                closed: Rc::clone(&self.closed),
            };
            self.clients.insert(id, Rc::new(client));
        }
        let mut ids: Vec<u32> = self.clients.keys().copied().collect();
        ids.sort();
        for id in ids {
            if self.rng.next(4) != 0 {
                continue;
            }
            let client = &self.clients[&id];
            let size = 512 + self.rng.next(4096) as usize;
            let mut payload = Vec::with_capacity(size);
            for i in 0..size {
                payload.push((i as u64 * 31 + client.id as u64) as u8);
            }
            client.sent.set(client.sent.get() + 1);
            self.queue.push_back(Job {
                client: Rc::downgrade(client),
                payload,
                steps: 1 + self.rng.next(3) as u32,
            });
        }
    }

    /// Works on the first few jobs: each takes a few ticks, and is dropped
    /// when it's done.
    fn work(&mut self) {
        for _ in 0..6 {
            let Some(mut job) = self.queue.pop_front() else {
                return;
            };
            job.steps -= 1;
            if job.steps > 0 {
                self.queue.push_back(job);
                continue;
            }
            let sum = job
                .payload
                .iter()
                .fold(0u64, |acc, b| acc.wrapping_mul(31).wrapping_add(*b as u64));
            let mut stats = self.stats.borrow_mut();
            stats.done += 1;
            stats.bytes += job.payload.len() as u64;
            stats.checksum ^= sum;
            match job.client.upgrade() {
                Some(client) => client.received.set(client.received.get() + 1),
                None => stats.orphaned += 1,
            }
        }
    }

    /// Clients that have sent enough leave.
    fn leave(&mut self) {
        self.clients.retain(|_, c| c.sent.get() < 20);
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let number = |i: usize, default: u64| -> u64 {
        match args.get(i) {
            Some(text) => text.parse().unwrap_or_else(|_| {
                eprintln!("service: `{}` isn't a number", text);
                process::exit(2);
            }),
            None => default,
        }
    };
    let ticks = number(0, 1000);
    let tick = Duration::from_millis(number(1, 1));
    let start = Instant::now();
    let mut service = Service::new(42);
    for t in 1..=ticks {
        service.accept();
        service.work();
        service.leave();
        if t % 250 == 0 {
            let stats = service.stats.borrow();
            println!(
                "tick {}: {} queued, {} clients, {} done ({} bytes), {} closed",
                t,
                service.queue.len(),
                service.clients.len(),
                stats.done,
                stats.bytes,
                service.closed.get()
            );
        }
        thread::sleep(tick);
    }
    // Drain what's left, then let everyone go.
    while !service.queue.is_empty() {
        service.work();
    }
    service.clients.clear();
    let stats = service.stats.borrow();
    println!(
        "done: {} jobs, {} bytes, checksum {:016x}, {} orphaned, {} clients closed",
        stats.done,
        stats.bytes,
        stats.checksum,
        stats.orphaned,
        service.closed.get()
    );
    println!(
        "ran at least {} ticks' time: {}",
        ticks,
        start.elapsed() >= tick * ticks as u32
    );
}
