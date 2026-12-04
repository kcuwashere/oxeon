//! Programs' threads (`std::thread`, `std::sync`), behind the `threads`
//! grant: what they print is what `rustc`'s build of the same program
//! prints. What Rust leaves to chance or hangs on (a deadlock, more threads
//! than the grant allows) ends or fails the same way each run.

use std::path::PathBuf;
use std::process::Command;

/// Writes `src` to a file of its own and runs it with `args`: whether it
/// succeeded, its status, its output and its errors.
fn run(name: &str, src: &str, args: &[&str]) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("oxeon-threads-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file: PathBuf = dir.join(format!("{name}.ox"));
    std::fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .arg("run")
        .args(args)
        .arg(&file)
        .output()
        .expect("oxeon runs");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const BASIC: &str = r#"use std::sync::{Arc, Mutex};
use std::thread;

fn main() {
    let counter = Arc::new(Mutex::new(0u64));
    let mut handles = Vec::new();
    for i in 0..4 {
        let c = Arc::clone(&counter);
        handles.push(thread::spawn(move || {
            for _ in 0..500 {
                *c.lock().unwrap() += 1;
            }
            i * 10
        }));
    }
    let sum: i32 = handles.into_iter().map(|h| h.join().unwrap()).sum();
    println!("count {} sum {} owners {}", *counter.lock().unwrap(), sum, Arc::strong_count(&counter));

    let h = thread::Builder::new()
        .name("worker".to_string())
        .spawn(|| {
            let me = thread::current();
            format!("{:?} {}", me.name(), me.id() == thread::current().id())
        })
        .unwrap();
    println!("{} {:?}", h.join().unwrap(), thread::current().name());

    let r = thread::spawn(|| {
        if true {
            panic!("oops");
        }
        5
    })
    .join();
    match r {
        Ok(v) => println!("ok {}", v),
        Err(e) => println!("err {:?}", e.downcast_ref::<&str>()),
    }

    let data = vec![1, 2, 3, 4];
    let mut out = Vec::new();
    let total = thread::scope(|s| {
        let h1 = s.spawn(|| data[0..2].iter().sum::<i32>());
        let h2 = s.spawn(|| data[2..].iter().sum::<i32>());
        s.spawn(|| out.push(data.len()));
        h1.join().unwrap() + h2.join().unwrap()
    });
    println!("{:?} {} {:?}", data, total, out);

    let m = Arc::new(Mutex::new(vec![1]));
    let m2 = Arc::clone(&m);
    let _ = thread::spawn(move || {
        let mut g = m2.lock().unwrap();
        g.push(2);
        panic!("poison it");
    })
    .join();
    let recovered = match m.lock() {
        Ok(g) => g.clone(),
        Err(e) => e.into_inner().clone(),
    };
    println!("poisoned {} {:?} owners {}", m.is_poisoned(), recovered, Arc::strong_count(&m));

    let shared = Arc::new(String::from("shared"));
    let handles: Vec<thread::JoinHandle<String>> = (0..3)
        .map(|i| {
            let s = Arc::clone(&shared);
            thread::spawn(move || format!("{}{}", s, i))
        })
        .collect();
    let mut names: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    names.sort();
    println!("{:?} {}", names, Arc::strong_count(&shared));
}
"#;

/// Spawning and joining, `Arc<Mutex<..>>`, names and ids, a panic in a
/// thread, scoped threads that borrow, poisoning, and the `Arc`s threads
/// drop when they end: as `rustc`'s build prints them.
#[test]
fn threads_as_rust_runs_them() {
    let (status, out, err) = run("basic", BASIC, &["--threads", "4"]);
    assert_eq!(
        (status, out.as_str()),
        (
            0,
            "count 2000 sum 60 owners 1\nSome(\"worker\") true Some(\"main\")\nerr Some(\"oops\")\n[1, 2, 3, 4] 10 [4]\npoisoned true [1, 2] owners 1\n[\"shared0\", \"shared1\", \"shared2\"] 1\n"
        ),
        "{err}"
    );
    assert!(err.contains("oops"), "a thread's panic is shown: {err}");
}

/// Without the grant, a program that starts threads is refused before it
/// runs; one that only locks a `Mutex` needs none.
#[test]
fn threads_need_the_grant() {
    let (status, out, err) = run("ungranted", BASIC, &[]);
    assert_eq!((status, out.as_str()), (1, ""));
    assert!(err.contains("`threads`"), "{err}");
    let (status, out, err) = run(
        "lock",
        "use std::sync::Mutex;\nfn main() { let m = Mutex::new(1); *m.lock().unwrap() += 1; println!(\"{:?}\", m); }\n",
        &[],
    );
    assert_eq!(
        (status, out.as_str()),
        (0, "Mutex { data: 2, poisoned: false, .. }\n"),
        "{err}"
    );
}

/// A deadlock, which Rust would hang on, ends the program with an error:
/// between threads (each waits for the other), and in one (a lock taken
/// twice).
#[test]
fn deadlocks_end_the_program() {
    let (status, out, err) = run(
        "deadlock",
        r#"use std::sync::{Arc, Mutex};
use std::thread;
fn main() {
    let m = Arc::new(Mutex::new(0));
    let g = m.lock().unwrap();
    let m2 = Arc::clone(&m);
    let h = thread::spawn(move || {
        *m2.lock().unwrap() += 1;
    });
    println!("waiting");
    h.join().unwrap();
    drop(g);
}
"#,
        &["--threads", "2"],
    );
    assert_eq!((status, out.as_str()), (1, "waiting\n"));
    assert!(err.contains("deadlock: every thread is waiting"), "{err}");
    let (status, out, err) = run(
        "relock",
        r#"use std::sync::Mutex;
fn main() {
    let m = Mutex::new(1);
    let _a = m.lock().unwrap();
    println!("locked once");
    let _b = m.lock().unwrap();
    println!("never");
}
"#,
        &[],
    );
    assert_eq!((status, out.as_str()), (1, "locked once\n"));
    assert!(
        err.contains("deadlock: the thread waits for itself"),
        "{err}"
    );
}

/// More threads at once than the grant allows: `Builder::spawn` gives the
/// error (`spawn` would panic with it), and once one ends, another starts.
#[test]
fn the_grant_limits_threads_at_once() {
    let (status, out, err) = run(
        "limit",
        r#"use std::sync::{Arc, Mutex};
use std::thread;
fn main() {
    let gate = Arc::new(Mutex::new(()));
    let held = gate.lock().unwrap();
    let g = Arc::clone(&gate);
    let first = thread::spawn(move || {
        let _ = g.lock();
    });
    match thread::Builder::new().spawn(|| 1) {
        Ok(_) => println!("second started"),
        Err(e) => println!("second refused: {} ({:?})", e, e.kind()),
    }
    drop(held);
    first.join().unwrap();
    println!("{}", thread::spawn(|| 2).join().unwrap());
}
"#,
        &["--threads", "1"],
    );
    assert_eq!(
        (status, out.as_str()),
        (
            0,
            "second refused: Resource temporarily unavailable (os error 11) (WouldBlock)\n2\n"
        ),
        "{err}"
    );
}

/// What aborts a Rust program ends it from any thread: running out of the
/// fuel the threads share, a thread's stack overflowing, `exit`.
#[test]
fn a_thread_can_end_the_program() {
    let (status, _, err) = run(
        "fuel",
        r#"use std::thread;
fn main() {
    let h = thread::spawn(|| {
        let mut n = 0u64;
        loop {
            n = n.wrapping_add(1);
        }
    });
    let _ = h.join();
}
"#,
        &["--threads", "1", "--fuel", "1000000"],
    );
    assert_eq!(status, 1);
    assert!(err.contains("ran out of fuel"), "{err}");
    let (status, _, err) = run(
        "stack",
        r#"use std::thread;
fn deep(n: u64) -> u64 {
    let pad = [n; 64];
    if n == 0 { 0 } else { deep(n - 1) + pad[3] }
}
fn main() {
    let h = thread::Builder::new().stack_size(64 * 1024).spawn(|| deep(100000)).unwrap();
    println!("{:?}", h.join().is_ok());
}
"#,
        &["--threads", "1"],
    );
    assert_eq!(status, 1);
    assert!(err.contains("stack overflow"), "{err}");
    let (status, out, _) = run(
        "exit",
        r#"use std::thread;
fn main() {
    println!("start");
    let h = thread::spawn(|| std::process::exit(7));
    let _ = h.join();
    loop {}
}
"#,
        &["--threads", "1"],
    );
    assert_eq!((status, out.as_str()), (7, "start\n"));
}

const SYNC: &str = r#"use std::sync::mpsc;
use std::sync::{Arc, Barrier, Condvar, Mutex, Once, OnceLock, RwLock};
use std::thread;
use std::time::Duration;

fn main() {
    // RwLock: readers at once, a writer alone.
    let lock = Arc::new(RwLock::new(vec![1, 2, 3]));
    let readers: Vec<thread::JoinHandle<i32>> = (0..3)
        .map(|_| {
            let l = Arc::clone(&lock);
            thread::spawn(move || l.read().unwrap().iter().sum::<i32>())
        })
        .collect();
    let sums: Vec<i32> = readers.into_iter().map(|h| h.join().unwrap()).collect();
    lock.write().unwrap().push(4);
    println!("{:?} {:?} {:?}", sums, *lock.read().unwrap(), lock);
    {
        let r = lock.read().unwrap();
        println!("try_write while reading: {} {}", lock.try_write().is_err(), r.len());
    }

    // Condvar: a flag one thread sets and another waits for.
    let pair = Arc::new((Mutex::new(false), Condvar::new()));
    let pair2 = Arc::clone(&pair);
    let h = thread::spawn(move || {
        let (m, c) = &*pair2;
        *m.lock().unwrap() = true;
        c.notify_one();
    });
    let (m, c) = &*pair;
    let ready = c.wait_while(m.lock().unwrap(), |r| !*r).unwrap();
    println!("ready {}", *ready);
    drop(ready);
    h.join().unwrap();
    let (g, t) = c.wait_timeout(m.lock().unwrap(), Duration::from_millis(10)).unwrap();
    println!("timed out {} {}", t.timed_out(), *g);
    drop(g);

    // Channels: several senders, one receiver.
    let (tx, rx) = mpsc::channel();
    let mut senders = Vec::new();
    for id in 0..3 {
        let tx = tx.clone();
        senders.push(thread::spawn(move || {
            for j in 0..3 {
                tx.send(id * 10 + j).unwrap();
            }
        }));
    }
    drop(tx);
    for s in senders {
        s.join().unwrap();
    }
    let mut got: Vec<i32> = rx.iter().collect();
    got.sort();
    println!("{:?} {:?}", got, rx.try_recv());
    let (stx, srx) = mpsc::sync_channel::<String>(1);
    stx.send(String::from("a")).unwrap();
    println!("{:?}", stx.try_send(String::from("b")).is_err());
    let consumer = thread::spawn(move || srx.recv().unwrap() + &srx.recv().unwrap());
    stx.send(String::from("c")).unwrap();
    println!("{}", consumer.join().unwrap());
    println!("{}", stx.send(String::from("d")).is_err());
    let (etx, erx) = mpsc::channel::<u8>();
    println!("{:?}", erx.recv_timeout(Duration::from_millis(5)));
    drop(etx);
    println!("{:?} {}", erx.recv(), mpsc::RecvError);

    // Once, OnceLock, Barrier.
    let once = Once::new();
    let mut runs = 0;
    once.call_once(|| runs += 1);
    once.call_once(|| runs += 1);
    println!("once {} {}", runs, once.is_completed());
    let cell: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
    let firsts: Vec<thread::JoinHandle<String>> = (0..3)
        .map(|i| {
            let c = Arc::clone(&cell);
            thread::spawn(move || c.get_or_init(|| format!("first {}", i * 0)).clone())
        })
        .collect();
    for h in firsts {
        println!("{}", h.join().unwrap());
    }
    println!("{:?} {:?}", cell.set(String::from("late")), cell);
    let barrier = Arc::new(Barrier::new(3));
    let leaders: Vec<thread::JoinHandle<bool>> = (0..3)
        .map(|_| {
            let b = Arc::clone(&barrier);
            thread::spawn(move || b.wait().is_leader())
        })
        .collect();
    let n = leaders.into_iter().filter_map(|h| h.join().ok()).filter(|l| *l).count();
    println!("leaders {}", n);
}
"#;

/// `RwLock`, `Condvar` (`wait_while`, `wait_timeout`), channels (`channel`,
/// `sync_channel`, `recv_timeout`, closing), `Once`, `OnceLock` and
/// `Barrier`, between threads: as `rustc`'s build prints them.
#[test]
fn the_sync_types_as_rust_runs_them() {
    let (status, out, err) = run("sync", SYNC, &["--threads", "4", "--allow", "log,clock"]);
    assert_eq!(
        (status, out.as_str()),
        (
            0,
            "[6, 6, 6] [1, 2, 3, 4] RwLock { data: [1, 2, 3, 4], poisoned: false, .. }\ntry_write while reading: true 4\nready true\ntimed out true true\n[0, 1, 2, 10, 11, 12, 20, 21, 22] Err(Disconnected)\ntrue\nac\ntrue\nErr(Timeout)\nErr(RecvError) receiving on a closed channel\nonce 1 true\nfirst 0\nfirst 0\nfirst 0\nErr(\"late\") OnceLock(\"first 0\")\nleaders 1\n"
        ),
        "{err}"
    );
}

/// `main` waiting for good before any thread is left to wake it (a
/// channel's `recv` with a sender kept by `main` itself) is a deadlock too.
#[test]
fn main_alone_waiting_is_a_deadlock() {
    let (status, out, err) = run(
        "lonely",
        r#"use std::sync::mpsc;
use std::thread;
fn main() {
    let (tx, rx) = mpsc::channel::<i32>();
    let keep = tx.clone();
    let h = thread::spawn(move || drop(tx));
    h.join().unwrap();
    println!("waiting");
    let _ = rx.recv();
    drop(keep);
}
"#,
        &["--threads", "2"],
    );
    assert_eq!((status, out.as_str()), (1, "waiting\n"));
    assert!(err.contains("deadlock: every thread is waiting"), "{err}");
}
