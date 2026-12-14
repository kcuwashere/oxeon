//! An editor plugin's machine thread: where its calls that wait on the
//! machine (a child's end, its pipes, a sleep) wait, so the editor's frame
//! doesn't. The plugin's call suspends meanwhile (its instance runs on a
//! fiber, `ModInstance::call_async`) and is polled once a frame until the
//! wait ends; each wait is still bounded by `PluginBounds::wait`.

use std::future::Future;
use std::pin::Pin;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

type Job = Box<dyn FnOnce() + Send>;

/// The thread, started on the first wait and ended with the plugin's
/// instance (its last sender gone). One wait at a time: a plugin's
/// instance runs one call at a time, and its call waits for one thing.
#[derive(Default)]
pub(crate) struct Machine {
    send: Mutex<Option<Sender<Job>>>,
}

impl std::fmt::Debug for Machine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Machine")
    }
}

impl Machine {
    /// Runs `job` on the thread: the future of its value. `cancel` runs if
    /// the future is dropped before the job ends (the plugin unloaded
    /// while its call waited): it ends what the job waits for, so the
    /// thread is soon free and what the job holds let go. `None` if no
    /// thread could start.
    pub(crate) fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
        cancel: impl FnOnce() + Send + 'static,
    ) -> Option<Done<T>> {
        let slot = Arc::new(Mutex::new(Slot {
            value: None,
            waker: None,
        }));
        let filled = slot.clone();
        let job: Job = Box::new(move || {
            let value = job();
            let mut s = filled.lock().unwrap_or_else(|e| e.into_inner());
            s.value = Some(value);
            if let Some(w) = s.waker.take() {
                w.wake();
            }
        });
        let mut send = self.send.lock().unwrap_or_else(|e| e.into_inner());
        let job = match send.as_ref() {
            Some(s) => s.send(job).err().map(|e| e.0),
            None => Some(job),
        };
        if let Some(job) = job {
            let (s, r) = channel::<Job>();
            std::thread::Builder::new()
                .name("oxeon-plugin-machine".to_owned())
                .spawn(move || {
                    while let Ok(job) = r.recv() {
                        job();
                    }
                })
                .ok()?;
            s.send(job).ok()?;
            *send = Some(s);
        }
        Some(Done {
            slot,
            cancel: Some(Box::new(cancel)),
        })
    }
}

struct Slot<T> {
    value: Option<T>,
    waker: Option<Waker>,
}

/// A job's value, once it's there.
pub(crate) struct Done<T> {
    slot: Arc<Mutex<Slot<T>>>,
    cancel: Option<Box<dyn FnOnce() + Send>>,
}

impl<T> Future for Done<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let mut s = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        match s.value.take() {
            Some(v) => {
                drop(s);
                self.cancel = None;
                Poll::Ready(v)
            }
            None => {
                s.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

impl<T> Drop for Done<T> {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel();
        }
    }
}

/// How many of a plugin's file operations may be stuck at once: each holds
/// a thread until the machine answers (a blocked open or read can't be
/// cancelled). While this many are, its file operations that would wait
/// are refused.
pub(crate) const STUCK_FILE_OPS: usize = 4;

/// Where an editor plugin's WASI file operations run. Wasmtime's WASI
/// (its `p1`, linked async for a plugin) does each on a Tokio blocking
/// thread, in the runtime entered while the call is polled: this one,
/// with one thread, as the plugin's call does one operation at a time. An
/// operation given up past its bound ([`FileOps::abandon`]) keeps its
/// thread until the machine answers; its runtime is let go and counted
/// as stuck until that thread ends, and the next operation gets a new
/// one. With [`STUCK_FILE_OPS`] stuck, operations go to a runtime whose
/// thread is held ([`FileOps::handle`]'s `true`): one that would wait is
/// refused at once, and never starts.
#[derive(Default)]
pub(crate) struct FileOps {
    state: Mutex<FileState>,
}

#[derive(Default)]
struct FileState {
    live: Option<Pool>,
    full: Option<(Pool, Sender<()>)>,
    /// The threads of runtimes given up, each still running its
    /// operation while its count is above 0.
    stuck: Vec<Arc<std::sync::atomic::AtomicUsize>>,
}

impl std::fmt::Debug for FileOps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FileOps")
    }
}

#[cfg(test)]
thread_local! {
    /// No runtime starts on this thread ([`Pool::new`] fails), for tests.
    pub(crate) static NO_POOL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A Tokio runtime with one blocking thread, and how many threads it has.
struct Pool {
    rt: Option<tokio::runtime::Runtime>,
    threads: Arc<std::sync::atomic::AtomicUsize>,
}

impl Pool {
    fn new() -> Option<Pool> {
        use std::sync::atomic::Ordering::SeqCst;
        #[cfg(test)]
        if NO_POOL.get() {
            return None;
        }
        let threads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (started, stopped) = (threads.clone(), threads.clone());
        let rt = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .thread_name("oxeon-plugin-files")
            .on_thread_start(move || {
                started.fetch_add(1, SeqCst);
            })
            .on_thread_stop(move || {
                stopped.fetch_sub(1, SeqCst);
            })
            .build()
            .ok()?;
        Some(Pool {
            rt: Some(rt),
            threads,
        })
    }

    fn handle(&self) -> Option<tokio::runtime::Handle> {
        self.rt.as_ref().map(|rt| rt.handle().clone())
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        // Never waits: a thread stuck in an operation ends when it returns.
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

impl FileOps {
    /// The runtime to enter for the plugin's call, and whether it's the
    /// one whose thread is held (too many operations stuck: one that would
    /// wait is refused). `None` if no runtime could start and none is
    /// left: the call is refused as with too many stuck (Wasmtime's own
    /// runtime would run its operations, uncounted). A runtime is let go
    /// only once the next one has started, so a call already running keeps
    /// one: where the held one can't start, a live one already there
    /// serves (`false`, at most one past the limit); where a new live one
    /// can't, the held one goes on.
    pub(crate) fn handle(&self) -> Option<(tokio::runtime::Handle, bool)> {
        use std::sync::atomic::Ordering::SeqCst;
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.stuck.retain(|t| t.load(SeqCst) > 0);
        if s.stuck.len() >= STUCK_FILE_OPS {
            if s.full.is_none()
                && let Some(pool) = Pool::new()
            {
                let (hold, held) = std::sync::mpsc::channel::<()>();
                // (Dropped unawaited: its thread waits until `hold` goes.)
                drop(pool.rt.as_ref()?.spawn_blocking(move || {
                    let _ = held.recv();
                }));
                s.full = Some((pool, hold));
            }
            if let Some((pool, _)) = &s.full {
                return Some((pool.handle()?, true));
            }
            // The held one can't start: the live one serves as usual (an
            // operation of its given up past its bound is counted stuck),
            // so a running call goes on; none is started past the limit,
            // so at most one more gets stuck.
            return Some((s.live.as_ref()?.handle()?, false));
        }
        if s.live.is_none() {
            s.live = Pool::new();
        }
        match s.live.as_ref().and_then(Pool::handle) {
            Some(live) => {
                // (Its thread let go: the operations refused on it never run.)
                s.full = None;
                Some((live, false))
            }
            None => Some((s.full.as_ref()?.0.handle()?, true)),
        }
    }

    /// The running operation is given up (past its bound, or its call's
    /// time limit): its runtime is let go, its thread counted as stuck
    /// until the operation returns.
    pub(crate) fn abandon(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pool) = s.live.take() {
            s.stuck.push(pool.threads.clone());
        }
    }
}

/// Runs `future` to its end on this thread, sleeping between polls: for
/// a plugin's instance (whose store needs async calls) called where
/// nothing else would poll it (setting it up, a drop's glue).
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl std::task::Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_runs_off_the_thread_and_cancel_runs_once_dropped() {
        let machine = Machine::default();
        let done = machine.run(|| 7, || panic!("not cancelled")).unwrap();
        assert_eq!(block_on(done), 7);
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let c = cancelled.clone();
        let (go, wait) = channel::<()>();
        let done = machine
            .run(
                move || wait.recv().is_ok(),
                move || c.store(true, std::sync::atomic::Ordering::SeqCst),
            )
            .unwrap();
        drop(done);
        assert!(cancelled.load(std::sync::atomic::Ordering::SeqCst));
        drop(go);
        // The thread is free again.
        assert_eq!(block_on(machine.run(|| 1, || ()).unwrap()), 1);
    }

    /// A runtime is let go only once the next one has started: with no new
    /// one, the held one goes on serving (its waits refused), and a new
    /// live one takes over once it can start.
    #[test]
    fn file_ops_keep_their_runtime_until_the_next_starts() {
        let ops = FileOps::default();
        let stuck: Vec<_> = (0..STUCK_FILE_OPS)
            .map(|_| Arc::new(std::sync::atomic::AtomicUsize::new(1)))
            .collect();
        ops.state.lock().unwrap().stuck = stuck.clone();
        assert!(matches!(ops.handle(), Some((_, true))));
        for t in &stuck {
            t.store(0, std::sync::atomic::Ordering::SeqCst);
        }
        NO_POOL.set(true);
        let kept = ops.handle();
        NO_POOL.set(false);
        assert!(matches!(kept, Some((_, true))));
        assert!(matches!(ops.handle(), Some((_, false))));
        assert!(ops.state.lock().unwrap().full.is_none());
        // With the limit reached and no held one able to start, the live
        // one serves unheld (what gets stuck on it is counted), no new one.
        let ops = FileOps::default();
        assert!(matches!(ops.handle(), Some((_, false))));
        ops.state.lock().unwrap().stuck = (0..STUCK_FILE_OPS)
            .map(|_| Arc::new(std::sync::atomic::AtomicUsize::new(1)))
            .collect();
        NO_POOL.set(true);
        let live = ops.handle();
        ops.abandon();
        let after = ops.handle();
        NO_POOL.set(false);
        assert!(matches!(live, Some((_, false))));
        assert!(after.is_none());
        assert_eq!(ops.state.lock().unwrap().stuck.len(), STUCK_FILE_OPS);
        // Nothing to keep: refused.
        NO_POOL.set(true);
        let none = FileOps::default().handle();
        NO_POOL.set(false);
        assert!(none.is_none());
    }
}
