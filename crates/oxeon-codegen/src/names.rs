//! The names the host knows types by, in what a module tells it (system
//! parameters, layouts, the types its commands use).

use oxeon_syntax::ast;
use oxeon_types::fast::HashMap;
use oxeon_types::{DefId, LangItem, Resolution, Ty};

/// What a module's own types are named from: `crate::Health`,
/// `crate::mine::Health`. No type of the game's or the library's is (the
/// host names those as the bindings declare them: Bevy's short type path,
/// `Transform`, `ButtonInput<KeyCode>`, which the bindings keep unique and
/// which never starts with `crate::`), so a mod's own type is never taken
/// for the game's of the same name.
pub const OWN_PREFIX: &str = "crate::";

/// Each of the module's own structs and enums by its path in the module.
#[derive(Default)]
pub(crate) struct HostNames {
    own: HashMap<DefId, String>,
    own_len: usize,
}

impl HostNames {
    /// The structs and enums declared in `items` (and their inline
    /// modules) before `own_len`: the module's own.
    pub(crate) fn new(items: &[ast::Item], res: &Resolution, own_len: usize) -> Self {
        let mut names = HostNames {
            own: HashMap::default(),
            own_len,
        };
        names.collect(items, res, OWN_PREFIX);
        names
    }

    fn collect(&mut self, items: &[ast::Item], res: &Resolution, prefix: &str) {
        for item in items {
            if item.span.start as usize >= self.own_len {
                continue;
            }
            let name = match &item.kind {
                ast::ItemKind::Struct(s) => &s.name,
                ast::ItemKind::Enum(e) => &e.name,
                ast::ItemKind::Mod(m) => {
                    if let Some(items) = &m.items {
                        self.collect(items, res, &format!("{prefix}{}::", m.name.name));
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(def) = res.def_named(&name.name, name.span) {
                self.own.insert(def, format!("{prefix}{}", name.name));
            }
        }
    }

    /// The name the host knows `ty` by: as [`Ty::display`] writes it, with
    /// the module's own structs and enums by their path from [`OWN_PREFIX`].
    pub(crate) fn name(&self, ty: &Ty, res: &Resolution) -> String {
        match ty {
            Ty::Adt(d, args) => {
                let base = match self.own.get(d) {
                    Some(path) => path.clone(),
                    // One declared in a function's body.
                    None if (res.def(*d).name_span.start as usize) < self.own_len => {
                        format!("{OWN_PREFIX}{}", res.def(*d).name)
                    }
                    None if [LangItem::ConstPtr, LangItem::MutPtr]
                        .iter()
                        .any(|l| res.lang(*l) == Some(*d)) =>
                    {
                        return ty.display(res);
                    }
                    None => res.def(*d).name.clone(),
                };
                if args.is_empty() {
                    return base;
                }
                let args: Vec<String> = args.iter().map(|t| self.name(t, res)).collect();
                format!("{base}<{}>", args.join(", "))
            }
            // `Add<(Marker, Health)>`.
            Ty::Tuple(ts) if ts.len() == 1 => format!("({},)", self.name(&ts[0], res)),
            Ty::Tuple(ts) => {
                let ts: Vec<String> = ts.iter().map(|t| self.name(t, res)).collect();
                format!("({})", ts.join(", "))
            }
            _ => ty.display(res),
        }
    }

    /// The name the host knows the type `path` (as written in a query's
    /// filter, `With<mine::Health>`) by.
    pub(crate) fn path_name(&self, path: &ast::Path, res: &Resolution) -> Option<String> {
        let last = path.segments.last()?;
        let def = res.use_at(last.ident.span.start)?;
        Some(self.name(&Ty::Adt(def, Vec::new()), res))
    }
}

/// `text` (a message about a module) with the module's own types as it
/// writes them: `mine::Health`, not `crate::mine::Health`, as rustc names
/// a crate's own types.
pub fn shown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(OWN_PREFIX) {
        // (`my_crate::` isn't the prefix.)
        let in_word = rest[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        out.push_str(&rest[..i]);
        if in_word {
            out.push_str(OWN_PREFIX);
        }
        rest = &rest[i + OWN_PREFIX.len()..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn shown_drops_only_the_own_prefix() {
        assert_eq!(
            super::shown("`crate::mine::Health` and `Add<(crate::A, B)>`, not my_crate::X"),
            "`mine::Health` and `Add<(A, B)>`, not my_crate::X"
        );
    }
}
