//! Text form of a body, in the style of rustc's `-Zunpretty=mir`.

use std::fmt::Write;

use oxeon_syntax::ast::{BinaryOp, UnaryOp};
use oxeon_types::Resolution;

use crate::{Body, ConstValue, Operand, Place, Projection, Rvalue, Statement, Terminator};

impl Body {
    /// Renders the body, naming functions and types through `res`.
    pub fn pretty(&self, name: &str, res: &Resolution) -> String {
        let mut out = String::new();
        let params: Vec<String> = self
            .args()
            .map(|l| format!("_{}: {}", l.0, self.local_ty(l).display(res)))
            .collect();
        let _ = writeln!(
            out,
            "fn {name}({}) -> {} {{",
            params.join(", "),
            self.locals[0].ty.display(res)
        );
        for (i, decl) in self.locals.iter().enumerate() {
            let _ = write!(out, "    let _{i}: {};", decl.ty.display(res));
            if let Some(name) = &decl.name {
                let _ = write!(out, " // {name}");
            }
            out.push('\n');
        }
        for (i, block) in self.blocks.iter().enumerate() {
            let _ = writeln!(out, "    bb{i}: {{");
            for Statement::Assign(place, rvalue) in &block.statements {
                let _ = writeln!(
                    out,
                    "        {} = {};",
                    place_str(place),
                    rvalue_str(rvalue, res)
                );
            }
            let _ = writeln!(out, "        {};", terminator_str(&block.terminator, res));
            out.push_str("    }\n");
        }
        out.push_str("}\n");
        out
    }
}

fn place_str(place: &Place) -> String {
    let mut s = format!("_{}", place.local.0);
    for p in &place.projection {
        s = match p {
            Projection::Deref => format!("(*{s})"),
            Projection::Field { name, .. } => format!("{s}.{name}"),
            Projection::Downcast(_) => format!("({s} as variant)"),
        };
    }
    s
}

fn operand_str(op: &Operand, res: &Resolution) -> String {
    match op {
        Operand::Copy(place) => format!("copy {}", place_str(place)),
        Operand::Const(c) => match c.value {
            ConstValue::Int(v) => format!("const {v}_{}", c.ty.display(res)),
            ConstValue::Float(v) => format!("const {v:?}_{}", c.ty.display(res)),
            ConstValue::Unit => "const ()".to_owned(),
        },
    }
}

fn binary_name(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "Add",
        BinaryOp::Sub => "Sub",
        BinaryOp::Mul => "Mul",
        BinaryOp::Div => "Div",
        BinaryOp::Rem => "Rem",
        BinaryOp::BitAnd => "BitAnd",
        BinaryOp::BitOr => "BitOr",
        BinaryOp::BitXor => "BitXor",
        BinaryOp::Shl => "Shl",
        BinaryOp::Shr => "Shr",
        BinaryOp::Eq => "Eq",
        BinaryOp::Ne => "Ne",
        BinaryOp::Lt => "Lt",
        BinaryOp::Le => "Le",
        BinaryOp::Gt => "Gt",
        BinaryOp::Ge => "Ge",
        BinaryOp::And => "And",
        BinaryOp::Or => "Or",
    }
}

fn rvalue_str(rvalue: &Rvalue, res: &Resolution) -> String {
    match rvalue {
        Rvalue::Use(op) => operand_str(op, res),
        Rvalue::Binary(op, a, b) => format!(
            "{}({}, {})",
            binary_name(*op),
            operand_str(a, res),
            operand_str(b, res)
        ),
        Rvalue::Unary(op, a) => {
            let name = match op {
                UnaryOp::Neg => "Neg",
                UnaryOp::Not => "Not",
                UnaryOp::Deref => "Deref",
            };
            format!("{name}({})", operand_str(a, res))
        }
        Rvalue::Cast(op, ty) => format!("{} as {}", operand_str(op, res), ty.display(res)),
        Rvalue::Ref(true, place) => format!("&mut {}", place_str(place)),
        Rvalue::Ref(false, place) => format!("&{}", place_str(place)),
        Rvalue::QueryLen(q) => format!("query_len(_{})", q.0),
        Rvalue::Discriminant(place) => format!("discriminant({})", place_str(place)),
        Rvalue::Duplicate(place) => format!("duplicate {}", place_str(place)),
        Rvalue::StrLit(text) => format!("{text:?}"),
        Rvalue::BytesLit(bytes) => format!("b{:?}", String::from_utf8_lossy(bytes)),
        Rvalue::FnPointer(f) => format!("{} as fn pointer", f.display(res)),
        Rvalue::MakeDyn {
            value,
            ty,
            trait_def,
        } => format!(
            "{} as &dyn {} ({})",
            operand_str(value, res),
            res.def(*trait_def).name,
            ty.display(res)
        ),
        Rvalue::Aggregate(kind, fields) => {
            let fields: Vec<String> = fields
                .iter()
                .map(|(name, op)| format!("{name}: {}", operand_str(op, res)))
                .collect();
            let name = match kind {
                crate::AggregateKind::Tuple => String::new(),
                crate::AggregateKind::Closure(id) => format!("closure@{id}"),
                crate::AggregateKind::Struct(d) | crate::AggregateKind::Variant(d, _) => {
                    res.def(*d).name.clone()
                }
            };
            format!("{name} {{ {} }}", fields.join(", "))
        }
        Rvalue::QueryItem {
            query, index, item, ..
        } => {
            format!(
                "query_item(_{}, {}, {item})",
                query.0,
                operand_str(index, res)
            )
        }
    }
}

fn terminator_str(t: &Terminator, res: &Resolution) -> String {
    match t {
        Terminator::Goto(b) => format!("goto -> bb{}", b.0),
        Terminator::SwitchInt {
            discr,
            targets,
            otherwise,
        } => {
            let mut arms: Vec<String> = targets
                .iter()
                .map(|(v, b)| format!("{v}: bb{}", b.0))
                .collect();
            arms.push(format!("otherwise: bb{}", otherwise.0));
            format!(
                "switchInt({}) -> [{}]",
                operand_str(discr, res),
                arms.join(", ")
            )
        }
        Terminator::Call {
            func,
            type_args,
            args,
            dest,
            target,
        } => {
            let args: Vec<String> = args.iter().map(|a| operand_str(a, res)).collect();
            let generics = if type_args.is_empty() {
                String::new()
            } else {
                let tys: Vec<String> = type_args.iter().map(|t| t.display(res)).collect();
                format!("::<{}>", tys.join(", "))
            };
            let call = format!(
                "{} = {}{generics}({})",
                place_str(dest),
                res.def(*func).name,
                args.join(", ")
            );
            match target {
                Some(b) => format!("{call} -> bb{}", b.0),
                None => format!("{call} -> unreachable"),
            }
        }
        Terminator::CallPointer {
            func,
            args,
            dest,
            target,
        } => {
            let args: Vec<String> = args.iter().map(|a| operand_str(a, res)).collect();
            format!(
                "{} = (*{})({}) -> bb{}",
                place_str(dest),
                operand_str(func, res),
                args.join(", "),
                target.0
            )
        }
        Terminator::HostCall {
            func,
            args,
            dest,
            target,
        } => {
            let args: Vec<String> = args.iter().map(|a| operand_str(a, res)).collect();
            let name = match func {
                crate::HostFn::Spawn => "host::spawn".to_owned(),
                crate::HostFn::Insert(t, joins) => format!(
                    "host::insert::<{}>{}",
                    t.display(res),
                    if *joins { " (bundled)" } else { "" }
                ),
                crate::HostFn::Despawn => "host::despawn".to_owned(),
                crate::HostFn::Observe(f) => format!("host::observe::<{}>", res.def(*f).name),
                crate::HostFn::ObserveClosure(id) => format!("host::observe::<{{closure@{id}}}>"),
                crate::HostFn::SystemClosure(id) => format!("host::add_system::<{{closure@{id}}}>"),
                crate::HostFn::Write(t) => format!("host::write::<{}>", t.display(res)),
                crate::HostFn::Trigger(t) => format!("host::trigger::<{}>", t.display(res)),
                crate::HostFn::LoadAsset(t) => format!("host::load_asset::<{}>", t.display(res)),
                crate::HostFn::Method { name, args, ret } => format!(
                    "host::call_method::<{}, {}>({name:?})",
                    args.display(res),
                    ret.display(res)
                ),
                crate::HostFn::Log { site, .. } => format!("host::{}", site.level.name()),
                crate::HostFn::LogArg(_) => "host::log_arg".to_owned(),
                crate::HostFn::LogSave => "host::log_save".to_owned(),
                crate::HostFn::LogRestore => "host::log_restore".to_owned(),
                crate::HostFn::InitResource(t) => {
                    format!("host::init_resource::<{}>", t.display(res))
                }
                crate::HostFn::InsertResource(t) => {
                    format!("host::insert_resource::<{}>", t.display(res))
                }
            };
            format!(
                "{} = {name}({}) -> bb{}",
                place_str(dest),
                args.join(", "),
                target.0
            )
        }
        Terminator::Intrinsic {
            kind,
            args,
            dest,
            target,
        } => {
            let args: Vec<String> = args.iter().map(|a| operand_str(a, res)).collect();
            format!(
                "{} = {kind:?}({}) -> bb{}",
                place_str(dest),
                args.join(", "),
                target.0
            )
        }
        Terminator::CallDyn {
            trait_def,
            method,
            args,
            dest,
            target,
        } => {
            let args: Vec<String> = args.iter().map(|a| operand_str(a, res)).collect();
            format!(
                "{} = dyn {}[{method}]({}) -> bb{}",
                place_str(dest),
                res.def(*trait_def).name,
                args.join(", "),
                target.0
            )
        }
        Terminator::CallClosure {
            closure,
            generics: _,
            args,
            dest,
            target,
        } => {
            let args: Vec<String> = args.iter().map(|a| operand_str(a, res)).collect();
            format!(
                "{} = closure@{closure}({}) -> bb{}",
                place_str(dest),
                args.join(", "),
                target.0
            )
        }
        Terminator::Drop { place, target } => {
            format!("drop({}) -> bb{}", place_str(place), target.0)
        }
        Terminator::Return => "return".to_owned(),
        Terminator::Unreachable => "unreachable".to_owned(),
        Terminator::Resume => "resume".to_owned(),
    }
}
