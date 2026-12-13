//! The names the host knows types by, in what a module tells it (system
//! parameters, layouts, the types its commands use).

use oxeon_syntax::ast;
use oxeon_syntax::visit::{Visitor, walk_assoc_item, walk_item};
use oxeon_types::fast::HashMap;
use oxeon_types::{DefId, LangItem, Resolution, Ty};

/// What a module's own types are named from: `crate::Health`,
/// `crate::mine::Health`. No type of the game's or the library's is (the
/// host names those as the bindings declare them: Bevy's short type path,
/// `Transform`, `ButtonInput<KeyCode>`, which the bindings keep unique and
/// which never starts with `crate::`), so a mod's own type is never taken
/// for the game's of the same name.
pub const OWN_PREFIX: &str = "crate::";

/// The attribute naming a dependency's shared types (`oxeon-compiler`'s
/// `sources::SHARED_ATTR`).
const SHARED_ATTR: &str = "oxeon_shared";

/// Whether `name` (as the host knows a type) is a dependency's type that
/// mods share: `common@0.1::Score`, `common@0.1::Pair<u32>`, with the
/// hash of where the package is from after a `#` (`common@0.1#9f..::Score`,
/// `oxeon_package::PackageInfo::shared_name`), not one holding a module's
/// own type (`common@0.1::Pair<crate::Mine>`), which stays that module's.
pub fn is_shared(name: &str) -> bool {
    let Some((head, _)) = name.split_once("::") else {
        return false;
    };
    let Some((krate, version)) = head.split_once('@') else {
        return false;
    };
    let (version, source) = match version.split_once('#') {
        Some((version, source)) => (version, Some(source)),
        None => (version, None),
    };
    !krate.is_empty()
        && krate.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && source.is_none_or(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit()))
        && !contains_own(name)
}

/// Whether `text` names a module's own type (`crate::` not inside a word).
fn contains_own(text: &str) -> bool {
    text.match_indices(OWN_PREFIX).any(|(i, _)| {
        !text[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// Each of the module's own structs and enums by its path in the module.
#[derive(Default)]
pub(crate) struct HostNames {
    own: HashMap<DefId, String>,
    own_len: usize,
}

/// Collects the own types' paths: those in modules by the modules' path,
/// those in a function's body by the function's (`crate::a::Health`,
/// `crate::<impl Game>::tick::Health`), as rustc's `type_name` does.
struct Collect<'a> {
    names: &'a mut HostNames,
    res: &'a Resolution,
    /// What paths start from: [`OWN_PREFIX`], or a shared dependency's
    /// name (`common@0.1::`) inside its crate.
    root: String,
    path: Vec<String>,
    used: HashMap<String, DefId>,
    /// Functions around the item visited.
    in_fn: u32,
    /// Those in function bodies are named in a second pass, so a module's
    /// own keep their plain path (`mod a` and `fn a` may share a name).
    bodies: bool,
}

impl Collect<'_> {
    fn declare(&mut self, name: &ast::Ident) {
        if (self.in_fn > 0) != self.bodies {
            return;
        }
        let Some(def) = self.res.def_named(&name.name, name.span) else {
            return;
        };
        let mut path = self.root.clone();
        for seg in &self.path {
            path.push_str(seg);
            path.push_str("::");
        }
        path.push_str(&name.name);
        // Two in one function's separate blocks: each its own (rustc's
        // `type_name` would name both alike).
        let mut unique = path.clone();
        let mut n = 1;
        while self.used.contains_key(&unique) {
            n += 1;
            unique = format!("{path}#{n}");
        }
        self.used.insert(unique.clone(), def);
        self.names.own.insert(def, unique);
    }
}

/// `#[oxeon_shared = "common@0.1"]`'s name (an outer attribute).
pub fn shared_attr(attrs: &[ast::Attribute]) -> Option<String> {
    attrs.iter().find_map(|a| {
        let name = a.path.segments.last()?;
        if a.inner || name.ident.name != SHARED_ATTR {
            return None;
        }
        match &a.args {
            ast::AttrArgs::Eq(e) => match &e.kind {
                ast::ExprKind::Lit(l) if l.kind == ast::LitKind::Str => {
                    Some(l.text.trim_matches('"').to_owned())
                }
                _ => None,
            },
            _ => None,
        }
    })
}

fn last_name(path: &ast::Path) -> String {
    path.segments
        .last()
        .map_or_else(String::new, |s| s.ident.name.clone())
}

impl Visitor for Collect<'_> {
    fn visit_item(&mut self, item: &ast::Item) {
        if item.span.start as usize >= self.names.own_len {
            return;
        }
        match &item.kind {
            ast::ItemKind::Struct(s) => self.declare(&s.name),
            ast::ItemKind::Enum(e) => self.declare(&e.name),
            _ => {}
        }
        let seg = match &item.kind {
            ast::ItemKind::Mod(m) => Some(m.name.name.clone()),
            ast::ItemKind::Fn(f) => Some(f.sig.name.name.clone()),
            ast::ItemKind::Impl(i) => {
                let self_ty = match &i.self_ty.kind {
                    ast::TyKind::Path(p) => last_name(p),
                    _ => "_".to_owned(),
                };
                Some(match &i.trait_ref {
                    Some(t) => format!("<impl {} for {self_ty}>", last_name(t)),
                    None => format!("<impl {self_ty}>"),
                })
            }
            ast::ItemKind::Trait(t) => Some(t.name.name.clone()),
            _ => None,
        };
        let is_fn = matches!(item.kind, ast::ItemKind::Fn(_));
        // A dependency whose types mods share: named from its own root.
        // (Only the loader writes the attribute, on a dependency's module:
        // the compiler refuses it anywhere else.)
        if let ast::ItemKind::Mod(_) = item.kind
            && let Some(shared) = shared_attr(&item.attrs)
        {
            let root = std::mem::replace(&mut self.root, format!("{shared}::"));
            let path = std::mem::take(&mut self.path);
            walk_item(self, item);
            self.root = root;
            self.path = path;
            return;
        }
        if let Some(seg) = seg {
            self.path.push(seg);
            self.in_fn += u32::from(is_fn);
            walk_item(self, item);
            self.in_fn -= u32::from(is_fn);
            self.path.pop();
        } else {
            walk_item(self, item);
        }
    }

    fn visit_assoc_item(&mut self, item: &ast::AssocItem) {
        if let ast::AssocItemKind::Fn(f) = &item.kind {
            self.path.push(f.sig.name.name.clone());
            self.in_fn += 1;
            walk_assoc_item(self, item);
            self.in_fn -= 1;
            self.path.pop();
        } else {
            walk_assoc_item(self, item);
        }
    }
}

impl HostNames {
    /// The structs and enums declared in `items` (their modules and
    /// function bodies included) before `own_len`: the module's own.
    pub(crate) fn new(items: &[ast::Item], res: &Resolution, own_len: usize) -> Self {
        let mut names = HostNames {
            own: HashMap::default(),
            own_len,
        };
        let mut collect = Collect {
            names: &mut names,
            res,
            root: OWN_PREFIX.to_owned(),
            path: Vec::new(),
            used: HashMap::default(),
            in_fn: 0,
            bodies: false,
        };
        for bodies in [false, true] {
            collect.bodies = bodies;
            for item in items {
                collect.visit_item(item);
            }
        }
        names
    }

    /// Whether `d` is one of the module's own structs or enums (not the
    /// library's or the game's).
    pub(crate) fn is_own(&self, d: DefId, res: &Resolution) -> bool {
        self.own.contains_key(&d) || (res.def(d).name_span.start as usize) < self.own_len
    }

    /// The name the host knows `ty` by: as [`Ty::display`] writes it, with
    /// the module's own structs and enums by their path from [`OWN_PREFIX`].
    pub(crate) fn name(&self, ty: &Ty, res: &Resolution) -> String {
        match ty {
            Ty::Adt(d, args) => {
                let base = match self.own.get(d) {
                    Some(path) => path.clone(),
                    // (One the walk missed, which shouldn't be: still
                    // never a game's.)
                    None if (res.def(*d).name_span.start as usize) < self.own_len => {
                        format!("{OWN_PREFIX}{{{{unknown}}}}::{}", res.def(*d).name)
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
}

/// `text` (a message about a module) with the module's own types as it
/// writes them: `mine::Health`, not `crate::mine::Health`, as rustc names
/// a crate's own types, and a dependency's shared ones by its crate's
/// name: `common::Score`, not `common@0.1::Score`.
pub fn shown(text: &str) -> String {
    drop_versions(&drop_own(text))
}

/// `common@0.1::` (and `common@0.1#9f..::`) as `common::`.
fn drop_versions(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        let krate_start = rest[..at]
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_ascii_alphanumeric() || *c == '_')
            .last()
            .map_or(at, |(i, _)| i);
        let version_len = rest[at + 1..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-'))
            .unwrap_or(rest.len() - at - 1);
        let mut after = at + 1 + version_len;
        // Where it's from, hashed.
        if let Some(source) = rest[after..].strip_prefix('#') {
            let len = source
                .find(|c: char| !c.is_ascii_hexdigit())
                .unwrap_or(source.len());
            if len > 0 && source[len..].starts_with("::") {
                after += 1 + len;
            }
        }
        if krate_start < at && version_len > 0 && rest[after..].starts_with("::") {
            out.push_str(&rest[..at]);
        } else {
            out.push_str(&rest[..after]);
        }
        rest = &rest[after..];
    }
    out.push_str(rest);
    out
}

fn drop_own(text: &str) -> String {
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
        assert_eq!(
            super::shown("`common@0.1::Score` in `Add<(crate::A, common@1::B)>`, a@b.c"),
            "`common::Score` in `Add<(A, common::B)>`, a@b.c"
        );
        assert_eq!(
            super::shown("`common@0.1#00ff12::Score`, `a@1#zz::B`, x@1#ab"),
            "`common::Score`, `a@1#zz::B`, x@1#ab"
        );
    }

    #[test]
    fn shared_names() {
        use super::is_shared;
        assert!(is_shared("common@0.1::Score"));
        assert!(is_shared("my_lib@1::inner::Pair<u32>"));
        assert!(is_shared("common@1.0.0-beta.1::Score"));
        assert!(is_shared("common@0.1#0123456789abcdef::Score"));
        assert!(!is_shared("common@0.1#::Score"));
        assert!(!is_shared("common@0.1#xyz::Score"));
        assert!(!is_shared("common@0.1::Pair<crate::Mine>"));
        assert!(!is_shared("crate::common::Score"));
        assert!(!is_shared("Transform"));
        assert!(!is_shared("mods/a.wasm::Score"));
        assert!(!is_shared("@0.1::Score"));
    }
}
