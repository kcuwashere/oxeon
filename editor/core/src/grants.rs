//! Grants (`docs/EDITOR.md`, "Grants"): what each plugin may do through the
//! editor. A plugin asks for them in its `Oxeon.toml` (`[sandbox]`,
//! `editor = ["read"]`); the editor checks them where a call takes effect.

use std::collections::BTreeSet;
use std::path::Path;

pub use oxeon_package::EditorGrant;
use oxeon_package::{Kind, Manifest};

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
    /// A plugin named `name` (its package's name) with `grants`.
    pub fn new(name: impl Into<String>, grants: impl IntoIterator<Item = EditorGrant>) -> Plugin {
        Plugin {
            name: name.into(),
            grants: grants
                .into_iter()
                .flat_map(|g| g.gives().iter().copied())
                .collect(),
        }
    }

    /// The plugin whose `Oxeon.toml` is at `path`, with the grants it asks
    /// for. It must be a mod's (`kind = "mod"`): code the editor loads,
    /// which reaches nothing but through its grants.
    pub fn from_manifest(path: &Path) -> Result<Plugin, ApiError> {
        let bad = |message: String| ApiError::new("bad_plugin", message);
        let manifest = Manifest::read(path).map_err(|e| bad(e.to_string()))?;
        let Some(package) = manifest.package else {
            return Err(bad(format!(
                "{}: a plugin is a package: give it a `[package]` with its name",
                path.display()
            )));
        };
        if package.kind != Kind::Mod {
            return Err(bad(format!(
                "{}: a plugin is a mod: add `kind = \"mod\"` to `[package]`",
                path.display()
            )));
        }
        Ok(Plugin::new(
            package.name,
            manifest.sandbox.editor.unwrap_or_default(),
        ))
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
