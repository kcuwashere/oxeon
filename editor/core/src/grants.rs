//! Grants (`docs/EDITOR.md`, "Grants"): what each plugin may do through the
//! editor. A plugin asks for them in its `Oxeon.toml` (`[sandbox]`,
//! `editor = ["read"]`), the user approves them when installing it
//! (`install.rs`), and the editor checks them where a call takes effect.

use std::collections::BTreeSet;

pub use oxeon_package::EditorGrant;

use crate::ApiError;

/// An editor plugin, as far as grants go: its package's name and what it
/// was granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugin {
    name: String,
    /// With what each grant gives (`edit`'s `read`, `full`'s every one).
    grants: BTreeSet<EditorGrant>,
}

impl Plugin {
    /// A plugin named `name` (its package's name) with `grants`. An
    /// installed plugin is loaded with [`crate::Editor::plugin`], which
    /// gives it the grants the user approved.
    pub fn new(name: impl Into<String>, grants: impl IntoIterator<Item = EditorGrant>) -> Plugin {
        Plugin {
            name: name.into(),
            grants: grants
                .into_iter()
                .flat_map(|g| g.gives().iter().copied())
                .collect(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// What it may do, sorted: with what each grant gives (`edit` gives
    /// `read`, `full` every grant), and never `full` itself.
    pub fn grants(&self) -> Vec<EditorGrant> {
        self.grants.iter().copied().collect()
    }

    pub fn has(&self, grant: EditorGrant) -> bool {
        self.grants.contains(&grant)
    }
}

/// The namespace of a plugin's commands: its package's name, `-` as `_`
/// (as Rust names a crate). One plugin per namespace (`install.rs`).
pub(crate) fn namespace(name: &str) -> String {
    name.replace('-', "_")
}

/// The refusal of `what` (a call, a command or a game's method, in
/// backticks) to `plugin`, which lacks `grant`.
pub(crate) fn not_granted(plugin: &Plugin, grant: EditorGrant, what: &str) -> ApiError {
    ApiError::new(
        "not_granted",
        format!(
            "plugin `{}` isn't granted `{grant}`, which {what} needs (to {}): a plugin asks for it in its `Oxeon.toml`, `editor = [\"{grant}\"]` in `[sandbox]`",
            plugin.name,
            grant.summary()
        ),
    )
}
