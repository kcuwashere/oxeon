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

/// Each of the module's own structs and enums by its path in the module.
#[derive(Default)]
pub(crate) struct HostNames {
    own: HashMap<DefId, String>,
    /// The module's own type aliases (`type H = Health;`), by the type they
    /// stand for, so a query's `With<H>` names `Health`.
    aliases: HashMap<DefId, ast::Ty>,
    own_len: usize,
}

/// Collects the own types' paths: those in modules by the modules' path,
/// those in a function's body by the function's (`crate::a::Health`,
/// `crate::<impl Game>::tick::Health`), as rustc's `type_name` does.
struct Collect<'a> {
    names: &'a mut HostNames,
    res: &'a Resolution,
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
        let mut path = OWN_PREFIX.to_owned();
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
            ast::ItemKind::TypeAlias(t) if !self.bodies => {
                if let (Some(ty), Some(def)) =
                    (&t.ty, self.res.def_named(&t.name.name, t.name.span))
                {
                    self.names.aliases.insert(def, ty.clone());
                }
            }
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
            aliases: HashMap::default(),
            own_len,
        };
        let mut collect = Collect {
            names: &mut names,
            res,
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

    /// The name the host knows the type `path` (as written in a query's
    /// filter, `With<mine::Health>`) by.
    pub(crate) fn path_name(&self, path: &ast::Path, res: &Resolution) -> Option<String> {
        self.path_name_in(path, res, 0)
    }

    fn path_name_in(&self, path: &ast::Path, res: &Resolution, depth: u32) -> Option<String> {
        let last = path.segments.last()?;
        let def = res.use_at(last.ident.span.start)?;
        // `type H = Health;`: `With<H>` is `With<Health>`.
        if let Some(ty) = self.aliases.get(&def) {
            let ast::TyKind::Path(aliased) = &ty.kind else {
                return None;
            };
            return if depth < 16 {
                self.path_name_in(aliased, res, depth + 1)
            } else {
                None
            };
        }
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
