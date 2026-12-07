//! The platform the runner is built for (`x86_64-linux`, as [`platform`]
//! gives it), for its marker: `oxeon build --target` reads it from the
//! file, which it can't run.
fn main() {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    println!(
        "cargo:rustc-env=OXEON_RUNNER_PLATFORM={}-{}",
        var("CARGO_CFG_TARGET_ARCH"),
        var("CARGO_CFG_TARGET_OS")
    );
}
