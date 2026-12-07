//! The terminal a program runs in (`crossterm::terminal`, built into
//! Oxeon's library): raw mode, so keys arrive as they're pressed, and the
//! terminal's size. Behind the `terminal` grant; a mod never has it.
//!
//! Standard input is read here too (`read`), outside WASI, which a
//! program's threads share.
//!
//! Raw mode is the host's terminal's, so the host undoes it whenever the
//! program ends: by returning, a panic, `exit`, running out of fuel, or a
//! thread failing ([`restore_terminal`]).

use std::sync::Mutex;

use wasmtime::{Caller, Linker};

use crate::native::HostState;

/// WASI's error numbers the functions return.
const EFAULT: i32 = 21;
const EIO: i32 = 29;
const ENOTTY: i32 = 59;
const EPERM: i32 = 63;

/// Whether the host put the terminal in raw mode for a program.
static RAW: Mutex<bool> = Mutex::new(false);

/// Leaves raw mode, if a program turned it on: called when a run ends, so
/// a program that panics or exits in raw mode leaves the terminal as it
/// found it.
pub fn restore_terminal() {
    let mut raw = RAW.lock().unwrap_or_else(|e| e.into_inner());
    if *raw {
        let _ = crossterm::terminal::disable_raw_mode();
        *raw = false;
    }
}

/// What a program may do with the terminal.
#[derive(Clone, Copy, Default)]
pub(crate) struct TermState {
    /// The `terminal` grant.
    granted: bool,
    /// The `stdin` grant: raw mode is for reading keys, so without the
    /// input there's no terminal to put in it.
    stdin: bool,
}

impl TermState {
    pub(crate) fn new(grants: &crate::OsGrants) -> TermState {
        TermState {
            granted: grants.terminal,
            stdin: grants.stdin,
        }
    }
}

/// Whether the host's input is a terminal (raw mode is about it).
fn input_is_terminal() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal()
}

pub(crate) fn add_to_linker(linker: &mut Linker<HostState>) -> wasmtime::Result<()> {
    let m = crate::TERM_MODULE;
    // `raw(on)`: raw mode on (1) or off (0). `ENOTTY` when the input isn't
    // a terminal, as Rust's `crossterm` gives when it can't set it.
    linker.func_wrap(m, "raw", |caller: Caller<'_, HostState>, on: i32| -> i32 {
        let term = caller.data().net.terminal;
        if !term.granted {
            return EPERM;
        }
        let mut raw = RAW.lock().unwrap_or_else(|e| e.into_inner());
        if on == 0 {
            if *raw {
                if crossterm::terminal::disable_raw_mode().is_err() {
                    return EIO;
                }
                *raw = false;
            }
            return 0;
        }
        if !term.stdin || !input_is_terminal() {
            return ENOTTY;
        }
        if !*raw {
            if crossterm::terminal::enable_raw_mode().is_err() {
                return EIO;
            }
            *raw = true;
        }
        0
    })?;
    // `read(buf, len, read)`: standard input, read here rather than by
    // WASI. A program's threads share WASI's context, one call at a time,
    // so a thread waiting for a key there kept the others from printing or
    // reading the clock until it came. Empty without the `stdin` grant.
    linker.func_wrap(
        m,
        "read",
        |mut caller: Caller<'_, HostState>, buf: i32, len: i32, read: i32| -> i32 {
            use std::io::Read;
            /// At most this much at once, as WASI's own reads.
            const MOST: usize = 64 << 10;
            let mut bytes = vec![0u8; (len as u32 as usize).min(MOST)];
            let n = if caller.data().net.terminal.stdin && !bytes.is_empty() {
                loop {
                    match std::io::stdin().read(&mut bytes) {
                        Ok(n) => break n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => return EIO,
                    }
                }
            } else {
                0
            };
            if crate::process::write_bytes(&mut caller, buf, &bytes[..n])
                && crate::process::write_bytes(&mut caller, read, &(n as u32).to_le_bytes())
            {
                0
            } else {
                EFAULT
            }
        },
    )?;
    // `is_raw()`: 1 if the program put the terminal in raw mode.
    linker.func_wrap(m, "is_raw", |_: Caller<'_, HostState>| -> i32 {
        *RAW.lock().unwrap_or_else(|e| e.into_inner()) as i32
    })?;
    // `size(out)`: the terminal's columns and rows, two `u16`s at `out`.
    // `ENOTTY` when the output isn't a terminal.
    linker.func_wrap(
        m,
        "size",
        |mut caller: Caller<'_, HostState>, out: i32| -> i32 {
            if !caller.data().net.terminal.granted {
                return EPERM;
            }
            let Ok((columns, rows)) = crossterm::terminal::size() else {
                return ENOTTY;
            };
            let mut bytes = [0u8; 4];
            bytes[..2].copy_from_slice(&columns.to_le_bytes());
            bytes[2..].copy_from_slice(&rows.to_le_bytes());
            if crate::process::write_bytes(&mut caller, out, &bytes) {
                0
            } else {
                EFAULT
            }
        },
    )?;
    Ok(())
}
