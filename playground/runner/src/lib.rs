//! Runs Oxeon programs in the browser, for the book's examples: built for
//! wasm32, it runs in a Web Worker (see `playground/web/src/runner-worker.js`),
//! so a long-running example doesn't freeze the page.

#[cfg(target_arch = "wasm32")]
mod web {
    use wasm_bindgen::prelude::*;

    /// Compiles `source` as a package's `src/main.ox` and runs its `main`
    /// with random numbers from `seed`. Returns what it printed, as `oxeon
    /// run` shows it, or why it doesn't compile; `failed` says whether it
    /// failed (didn't compile, or panicked).
    #[wasm_bindgen]
    pub fn run(source: &str, seed: u64) -> RunResult {
        let run = oxeon_runner::compile_and_run(source, seed);
        RunResult {
            output: run.output,
            failed: run.failed,
        }
    }

    #[wasm_bindgen(getter_with_clone)]
    pub struct RunResult {
        pub output: String,
        pub failed: bool,
    }
}
