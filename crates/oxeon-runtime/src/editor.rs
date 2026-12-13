//! The editor's calls for its plugins (`oxeon_editor`, docs/EDITOR.md,
//! "Running in the editor"): `call` hands the request to what
//! [`ModInstance::with_editor`] was given and keeps the response, whose
//! length it gives; `response` copies it into the plugin's memory.
//!
//! What answers is moved into the instance for the length of
//! `with_editor` and moved back out after it (it owns what it needs: the
//! editor's app lends its core this way), so there's no borrow to keep
//! and no `unsafe`. `call` takes it out of its slot while it answers: a
//! call made meanwhile finds none, and nothing can reach the instance
//! from inside the answer.

use std::any::Any;

use wasmtime::{Caller, Linker};

use crate::EditorCall;
use crate::native::{GuestMemory, HostState, ModInstance, charge, copy_out};
use oxeon_host::{MAX_EDITOR_REQUEST, MAX_EDITOR_RESPONSE};

pub(crate) fn with_editor<E: EditorCall, T>(
    instance: &mut ModInstance,
    editor: E,
    f: impl FnOnce(&mut ModInstance) -> T,
) -> (T, E) {
    // One given inside `f` (a `with_editor` within a `with_editor`)
    // answers until it ends, then the outer one again.
    let outer = instance.editor_slot().replace(Box::new(editor));
    let result = f(instance);
    let given = std::mem::replace(instance.editor_slot(), outer);
    // A response the module didn't read isn't kept past the call.
    instance.clear_editor_response();
    // `call` puts what it takes back before it returns, and an inner
    // `with_editor` restores this one: the slot holds `editor` again.
    let given: Option<Box<dyn Any>> = given.map(|e| e as Box<dyn Any>);
    let Some(Ok(editor)) = given.map(|e| e.downcast::<E>()) else {
        unreachable!("`with_editor`'s editor left its slot")
    };
    (result, *editor)
}

pub(crate) fn add_to_linker(linker: &mut Linker<HostState>) -> wasmtime::Result<()> {
    let module = oxeon_host::Module::Editor.name();
    linker.func_wrap(
        module,
        "call",
        |mut caller: Caller<'_, HostState>, ptr: u32, len: u32| -> wasmtime::Result<u32> {
            let response = if len as usize > MAX_EDITOR_REQUEST {
                charge(&mut caller, 0)?;
                crate::editor_error(
                    "too_large",
                    &format!(
                        "the request is {len} bytes, more than the {MAX_EDITOR_REQUEST} a call may send"
                    ),
                )
            } else {
                // Reading the request costs fuel, as a copy does.
                charge(&mut caller, len as usize)?;
                let request = copy_out(&mut caller, ptr, len)?;
                // Taken out for the call: what answers it can't reach the
                // instance, and a call made while it runs finds none.
                // (Or, for a call that suspends between frames, through
                // its door, lent for each poll: `EditorDoor`.)
                let door = caller.data().editor_door.clone();
                let taken = match caller.data_mut().editor.take() {
                    Some(editor) => Some((editor, None)),
                    None => {
                        let lent = door.lock().unwrap_or_else(|e| e.into_inner()).take();
                        lent.map(|e| (e, Some(door)))
                    }
                };
                match taken {
                    None => crate::editor_error(
                        "unavailable",
                        "the editor's calls are made from a plugin's systems and observers, not here (its `plugin` function, say)",
                    ),
                    Some((mut editor, door)) => {
                        let response = editor.call(&request);
                        match door {
                            Some(door) => {
                                *door.lock().unwrap_or_else(|e| e.into_inner()) = Some(editor)
                            }
                            None => caller.data_mut().editor = Some(editor),
                        }
                        response
                    }
                }
            };
            let response = if response.len() > MAX_EDITOR_RESPONSE {
                crate::editor_error(
                    "too_large",
                    &format!(
                        "the response is {} bytes, more than the {MAX_EDITOR_RESPONSE} a call may get",
                        response.len()
                    ),
                )
            } else {
                response
            };
            let n = response.len() as u32;
            caller.data_mut().editor_response = Some(response);
            Ok(n)
        },
    )?;
    linker.func_wrap(
        module,
        "response",
        |mut caller: Caller<'_, HostState>, ptr: u32, len: u32| -> wasmtime::Result<u32> {
            let Some(response) = caller.data_mut().editor_response.take() else {
                return Err(wasmtime::Error::msg(
                    "`oxeon_editor.response` without a call before it",
                ));
            };
            if response.len() != len as usize {
                return Err(wasmtime::Error::msg(format!(
                    "`oxeon_editor.response` asked for {len} bytes of a {}-byte response",
                    response.len()
                )));
            }
            charge(&mut caller, response.len())?;
            let memory = GuestMemory::of(&mut caller)
                .ok_or_else(|| wasmtime::Error::msg("the plugin has no memory"))?;
            if !memory.write(&mut caller, ptr as usize, &response) {
                return Err(wasmtime::Error::msg(
                    "the response's place is outside the plugin's memory",
                ));
            }
            Ok(len)
        },
    )?;
    Ok(())
}
