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
}
