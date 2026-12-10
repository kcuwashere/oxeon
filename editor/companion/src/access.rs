//! The game's access limits (`docs/editor/API.md`, "Access limits"),
//! checked on the companion's own thread before a request reaches BRP.

use std::collections::BTreeSet;

use bevy_remote::BrpError;
use oxeon_editor_protocol::{
    FROM_RON_METHOD, HELLO_METHOD, HIDDEN_CODE, READ_ONLY_CODE, TIMING_METHOD, TO_RON_METHOD,
};
use serde_json::Value;

/// The methods a read-only game serves: a list of what is allowed, so a
/// method a later Bevy adds is refused until it is known to only read.
const READING_METHODS: &[&str] = &[
    HELLO_METHOD,
    TIMING_METHOD,
    // Translations: they read the type registry, a component, and the
    // asset server's handles (starting no load).
    TO_RON_METHOD,
    FROM_RON_METHOD,
    "rpc.discover",
    "registry.schema",
    "world.query",
    "world.get_components",
    "world.list_components",
    "world.get_resources",
    "world.list_resources",
];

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
