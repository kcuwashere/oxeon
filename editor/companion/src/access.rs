//! The game's access limits (`docs/editor/API.md`, "Access limits"),
//! checked on the companion's own thread before a request reaches BRP.

use std::collections::BTreeSet;

use bevy_remote::BrpError;
use bevy_remote::error_codes::INVALID_PARAMS;
use oxeon_editor_protocol::{HIDDEN_CODE, INTERNAL_TYPE_PATH, READ_ONLY_CODE, READING_METHODS};
use serde_json::Value;

/// How deep into an answer hidden type paths are taken out as keys: the
/// answer's own object (depth 0, `registry.schema`), `world.get_components`'
/// `components` and `errors` (1), a query's rows' `components` and `has`
/// (2). Deeper are the values of components, whose keys are field names.
const CLEAN_DEPTH: usize = 2;

/// What the game lets the editor do.
#[derive(Debug, Clone, Default)]
pub(crate) struct Access {
    pub(crate) read_only: bool,
    /// Type paths of the components and resources the editor can't see.
    pub(crate) hidden: BTreeSet<String>,
}

impl Access {
    /// Whether `method`, with `params`, may run in the game.
    pub(crate) fn check(&self, method: &str, params: Option<&Value>) -> Result<(), BrpError> {
        if self.read_only && !READING_METHODS.contains(&method) {
            return Err(BrpError {
                code: READ_ONLY_CODE,
                message: format!("the game is read-only: `{method}` is refused"),
                data: None,
            });
        }
        // The companion's own marker: BRP has no `ReflectComponent` for it,
        // and inserting it (`world.insert_components`, `world.spawn_entity`)
        // would panic the game; removing it would list an observer until
        // the next frame. Reading methods may name it (filters).
        if !READING_METHODS.contains(&method) && params.is_some_and(names_internal) {
            return Err(BrpError {
                code: INVALID_PARAMS,
                message: format!(
                    "`{INTERNAL_TYPE_PATH}` is the editor's companion's: `{method}` can't change it"
                ),
                data: None,
            });
        }
        if let Some(path) = params.and_then(|p| self.named(p)) {
            return Err(BrpError {
                code: HIDDEN_CODE,
                message: format!("`{path}` is hidden by the game"),
                data: None,
            });
        }
        Ok(())
    }

    /// The first hidden type path `value` names, as a string or an
    /// object's key, at any depth.
    fn named<'v>(&self, value: &'v Value) -> Option<&'v str> {
        match value {
            Value::String(s) => self.hidden.contains(s).then_some(s.as_str()),
            Value::Array(items) => items.iter().find_map(|v| self.named(v)),
            Value::Object(map) => map.iter().find_map(|(key, v)| {
                if self.hidden.contains(key) {
                    Some(key.as_str())
                } else {
                    self.named(v)
                }
            }),
            _ => None,
        }
    }

    /// `answer` without the hidden type paths in its lists and objects, to
    /// [`CLEAN_DEPTH`].
    pub(crate) fn clean(&self, answer: Value) -> Value {
        if self.hidden.is_empty() {
            return answer;
        }
        self.clean_at(answer, 0)
    }

    fn clean_at(&self, value: Value, depth: usize) -> Value {
        if depth > CLEAN_DEPTH {
            return value;
        }
        match value {
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    // Lists of type paths are answers of their own
                    // (`world.list_components`); deeper, a string is data.
                    .filter(|v| {
                        depth > 0 || !matches!(v, Value::String(s) if self.hidden.contains(s))
                    })
                    .map(|v| self.clean_at(v, depth + 1))
                    .collect(),
            ),
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .filter(|(key, _)| !self.hidden.contains(key))
                    .map(|(key, v)| (key, self.clean_at(v, depth + 1)))
                    .collect(),
            ),
            value => value,
        }
    }
}

/// Whether `value` names the companion's `Internal` marker, as a string or
/// an object's key, at any depth.
fn names_internal(value: &Value) -> bool {
    match value {
        Value::String(s) => s == INTERNAL_TYPE_PATH,
        Value::Array(items) => items.iter().any(names_internal),
        Value::Object(map) => map
            .iter()
            .any(|(key, v)| key == INTERNAL_TYPE_PATH || names_internal(v)),
        _ => false,
    }
}
