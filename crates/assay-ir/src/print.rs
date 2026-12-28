//! The IR as text, for people reviewing what a spec lowers to.
//!
//! Names are shown without their package. `p.price(o, m)?` is a fallible call whose `Err`
//! fails the case; `≈` and `<~` compare within the check's tolerance; a literal shows the
//! type it was read as (`100.0` is a float) and its unit (`1.0[year]`). In `C where p`, the
//! row is `it`.

use crate::*;
use std::fmt::Write;

/// One check as text: what a clause lowers to.
pub fn check_text(c: &Check) -> String {
    let mut out = String::new();
    check(c, &mut out);
    out
}

pub fn text(m: &Module) -> String {
    let mut out = String::new();
    for (i, c) in m.checks.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        check(c, &mut out);
    }
    if !m.types.is_empty() || !m.ifaces.is_empty() || !m.stores.is_empty() {
        out.push_str("\n-- definitions\n");
    }
    for t in &m.types {
        out.push_str(&type_def(t));
        out.push('\n');
    }
    for i in &m.ifaces {
        out.push_str(&iface_def(i));
    }
    for st in &m.stores {
        let _ = writeln!(out, "store {}: {}", short(&st.name), st.kind);
        for t in &st.tables {
            let cs: Vec<String> = t
                .columns
                .iter()
                .map(|c| {
                    let mut x = format!("{}: {}", c.name, type_ref(&c.ty));
                    if c.name == t.key {
                        x.push_str(" @key");
                    }
                    if c.unique {
                        x.push_str(" @unique");
                    }
                    x
                })
                .collect();
            let _ = writeln!(out, "    table {} {{ {} }}", t.name, cs.join(", "));
        }
    }
    for mc in &m.machines {
        let ts: Vec<String> = mc.transitions.iter().map(|(a, b)| format!("{a} -> {b}")).collect();
        let _ = writeln!(
            out,
            "machine {} for {}.{}.{} starts {} {{ {} }}",
            mc.name,
            short(&mc.store),
            mc.table,
            mc.column,
            mc.initial.join(" | "),
            ts.join(", ")
        );
    }
    for n in &m.notes {
        let _ = write!(out, "\nnote: {n}");
    }
    if !m.notes.is_empty() {
        out.push('\n');
    }
    out
}

fn check(c: &Check, out: &mut String) {
    let kind = match c.kind {
        CheckKind::Law => "law",
        CheckKind::Example => "example",
        CheckKind::Invariant => "invariant",
        CheckKind::Reference => "reference",
        CheckKind::Converges => "converges",
        CheckKind::Budget => "budget",
        CheckKind::Linearizable => "linearizable",
        CheckKind::Delivery => "delivery",
        CheckKind::Ordering => "ordering",
        CheckKind::CancelSafe => "cancel_safe",
    };
    let subject = c.subject.as_ref().map(|s| format!(" of {}.{}", short(&s.component), s.op)).unwrap_or_default();
    let _ = writeln!(out, "{kind} {}{subject}    -- {}:{}", c.name, c.origin.file, c.origin.line);
    for (i, b) in c.binders.iter().enumerate() {
        let lead = if i == 0 { "  for   " } else { "        " };
        let s = match b {
            Binder::Gen { name, ty } => format!("{name}: {}", type_ref(ty)),
            Binder::Impl { name, iface, components } => {
                let cs: Vec<&str> = components.iter().map(|c| short(c)).collect();
                format!(
                    "{name}: {} = {}",
                    short(iface),
                    if cs.is_empty() { "(none)".to_string() } else { cs.join(" | ") }
                )
            }
            Binder::Data { name, coll } => format!("{name} in {}", expr(coll)),
        };
        let _ = writeln!(out, "{lead}{s}");
    }
    for f in &c.fixed {
        match f {
            Fix::Value { path, value } => {
                let _ = writeln!(out, "  fix   {} = {}", path.join("."), expr(value));
            }
            Fix::Shape { path, pattern } => {
                let _ = writeln!(out, "  fix   {} is {}", path.join("."), pat(pattern));
            }
        }
    }
    for r in &c.refine {
        let _ = writeln!(out, "  bound {} {} {}", r.path.join("."), r.op.text(), expr(&r.value));
    }
    for a in &c.assume {
        let _ = writeln!(out, "  keep  {}", expr(a));
    }
    if let Some(u) = &c.under {
        let mut parts: Vec<String> = Vec::new();
        if !u.faults.is_empty() {
            parts.push(format!("faults({})", u.faults.iter().map(|f| short(f)).collect::<Vec<_>>().join(", ")));
        }
        if u.crash {
            parts.push("crash".into());
        }
        let _ = writeln!(out, "  under {}", parts.join(", "));
    }
    if let Some(t) = &c.tol {
        let _ = writeln!(out, "  tol   {}", tols(t));
    }
    // `let`s on lines of their own, then the body.
    let mut body = &c.body;
    while let Expr::Let { name, value, body: b } = body {
        let _ = writeln!(out, "  let   {name} = {}", expr(value));
        body = b;
    }
    if c.kind == CheckKind::Linearizable {
        let _ = writeln!(out, "  model {}", expr(body));
    } else {
        let _ = writeln!(out, "  holds {}", expr(body));
    }
    if let Some(b) = &c.because {
        let _ = writeln!(out, "  because \"{b}\"");
    }
}

fn tols(t: &[Tol]) -> String {
    t.iter()
        .map(|t| match t {
            Tol::Abs { value } => format!("abs({})", expr(value)),
            Tol::Rel { value } => format!("rel({})", expr(value)),
            Tol::Ulps { value } => format!("ulps({})", expr(value)),
            Tol::Exact => "exact".into(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn type_ref(t: &TypeRef) -> String {
    let mut s = match &t.ty {
        Type::Prim { name } => name.clone(),
        Type::Named { name } | Type::Iface { name } => short(name).to_string(),
        Type::List { of } => format!("List<{}>", type_ref(of)),
        Type::Set { of } => format!("Set<{}>", type_ref(of)),
        Type::Option { of } => format!("Option<{}>", type_ref(of)),
        Type::Map { key, value } => format!("Map<{}, {}>", type_ref(key), type_ref(value)),
        Type::Result { ok, err } => format!("Result<{}, {}>", type_ref(ok), type_ref(err)),
        Type::Tuple { items } => format!("({})", items.iter().map(type_ref).collect::<Vec<_>>().join(", ")),
        Type::Row { table } => format!("row of {table}"),
        Type::Unknown { text } => format!("?{text}"),
    };
    if let Some(u) = &t.unit {
        let _ = write!(s, " @unit({u})");
    }
    if let Some(r) = &t.range {
        let lo = r.lo.as_ref().map(expr).unwrap_or_default();
        let hi = r.hi.as_ref().map(expr).unwrap_or_default();
        let _ = write!(s, " @range({lo}..{}{hi})", if r.inclusive { "=" } else { "" });
    }
    for c in &t.checks {
        let _ = write!(s, " @where({})", expr(c));
    }
    if let Some(a) = &t.alias {
        s = format!("{} = {s}", short(a));
    }
    s
}

fn type_def(t: &TypeDef) -> String {
    match &t.def {
        TypeBody::Record { fields, open } => {
            let mut fs: Vec<String> = fields.iter().map(|f| format!("{}: {}", f.name, type_ref(&f.ty))).collect();
            if *open {
                fs.push("..".into());
            }
            format!("record {} {{ {} }}", short(&t.name), fs.join(", "))
        }
        TypeBody::Enum { variants } => {
            let vs: Vec<String> = variants
                .iter()
                .map(|v| {
                    if !v.values.is_empty() {
                        format!("{}({})", v.name, v.values.iter().map(type_ref).collect::<Vec<_>>().join(", "))
                    } else if !v.fields.is_empty() {
                        format!(
                            "{} {{ {} }}",
                            v.name,
                            v.fields
                                .iter()
                                .map(|f| format!("{}: {}", f.name, type_ref(&f.ty)))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    } else {
                        v.name.clone()
                    }
                })
                .collect();
            format!("enum {} {{ {} }}", short(&t.name), vs.join(", "))
        }
        TypeBody::Opaque => format!("type {}", short(&t.name)),
    }
}

fn iface_def(i: &IfaceDef) -> String {
    let mut s = format!("{} {}", i.kind.as_str(), short(&i.name));
    if !i.provides.is_empty() {
        let _ = write!(s, " provides {}", i.provides.iter().map(|p| short(p)).collect::<Vec<_>>().join(", "));
    }
    if !i.uses.is_empty() {
        let _ = write!(s, " uses {}", i.uses.iter().map(|p| short(p)).collect::<Vec<_>>().join(", "));
    }
    if !i.writes.is_empty() {
        let ws: Vec<String> = i.writes.iter().map(|w| format!("{}.{}", short(&w.store), w.table)).collect();
        let _ = write!(s, " writes {}", ws.join(", "));
    }
    s.push_str(&promises(&i.promises));
    s.push('\n');
    for p in &i.params {
        let _ = writeln!(s, "    param {}: {}", p.name, type_ref(&p.ty));
    }
    for o in &i.ops {
        let ps: Vec<String> = o.params.iter().map(|p| format!("{}: {}", p.name, type_ref(&p.ty))).collect();
        let asy = if o.is_async { "async " } else { "" };
        let _ =
            writeln!(s, "    {asy}fn {}({}) -> {}{}", o.name, ps.join(", "), type_ref(&o.ret), promises(&o.promises));
    }
    s
}

/// ` @concurrency(shared, linearizable: M) @delivery(…) @ordering(…) @cancel_safe`.
fn promises(p: &Promises) -> String {
    let mut s = String::new();
    if p.sharing.is_some() || p.linearizable.is_some() {
        let mut args: Vec<String> = p.sharing.iter().map(|sh| sh.as_str().to_string()).collect();
        args.extend(p.linearizable.iter().map(|m| format!("linearizable: {}", short(m))));
        let _ = write!(s, " @concurrency({})", args.join(", "));
    }
    if let Some(v) = p.delivery {
        let mut args = vec![v.as_str().to_string()];
        args.extend(p.send.iter().map(|o| format!("send: {o}")));
        args.extend(p.receive.iter().map(|o| format!("receive: {o}")));
        args.extend(p.to.iter().map(|o| format!("to: {}", short(o))));
        let _ = write!(s, " @delivery({})", args.join(", "));
    }
    if let Some(v) = p.ordering {
        let _ = write!(s, " @ordering({})", v.as_str());
    }
    if p.cancel_safe {
        s.push_str(" @cancel_safe");
    }
    s
}

fn lit(l: &Lit) -> String {
    match l {
        Lit::Bool(b) => b.to_string(),
        Lit::Int(s) | Lit::Decimal(s) => s.clone(),
        Lit::Float(s) if s.contains(['.', 'e', 'E']) => s.clone(),
        Lit::Float(s) => format!("{s}.0"),
        Lit::Text(s) => format!("\"{s}\""),
    }
}

fn pat(p: &Pat) -> String {
    match p {
        Pat::Wild => "_".into(),
        Pat::Bind { name } => name.clone(),
        Pat::Lit { value } => expr(value),
        Pat::Variant { ty, name, args } => {
            let head = if ty == "Result" || ty == "Option" { name.clone() } else { format!("{}::{name}", short(ty)) };
            if args.is_empty() {
                head
            } else {
                format!("{head}({})", args.iter().map(pat).collect::<Vec<_>>().join(", "))
            }
        }
    }
}

/// Binding strength, for parentheses: higher binds tighter.
fn prec(e: &Expr) -> u8 {
    match e {
        Expr::Let { .. } | Expr::Then { .. } => 0,
        Expr::Implies { .. } => 1,
        Expr::Forall { .. } | Expr::Filter { .. } => 2,
        Expr::Or { .. } => 3,
        Expr::And { .. } => 4,
        Expr::Cmp { .. } | Expr::Is { .. } | Expr::In { .. } => 5,
        Expr::Range { .. } => 6,
        Expr::Arith { arith: ArithOp::Add | ArithOp::Sub, .. } => 7,
        Expr::Arith { arith: ArithOp::Mul | ArithOp::Div | ArithOp::Rem, .. } => 8,
        Expr::Neg { .. } | Expr::Not { .. } => 9,
        Expr::Update { .. } => 10,
        Expr::Arith { arith: ArithOp::Pow, .. } => 10,
        Expr::Lit { value: Lit::Int(s) | Lit::Float(s) | Lit::Decimal(s), .. } if s.starts_with('-') => 9,
        _ => 11,
    }
}

fn at(e: &Expr, min: u8) -> String {
    let s = expr(e);
    if prec(e) < min {
        format!("({s})")
    } else {
        s
    }
}

fn list(xs: &[Expr]) -> String {
    xs.iter().map(expr).collect::<Vec<_>>().join(", ")
}

fn named(xs: &[Named]) -> String {
    xs.iter().map(|n| format!("{}: {}", n.name, expr(&n.value))).collect::<Vec<_>>().join(", ")
}

pub fn expr(e: &Expr) -> String {
    match e {
        Expr::Lit { value, unit } => match unit {
            Some(u) => format!("{}[{u}]", lit(value)),
            None => lit(value),
        },
        Expr::Var { name } | Expr::Param { name } => name.clone(),
        Expr::Item { name, .. } => short(name).to_string(),
        Expr::Field { of, name } => format!("{}.{name}", at(of, 11)),
        Expr::Project { of, name } => format!("{}[].{name}", at(of, 11)),
        Expr::Variant { ty, name, args } => {
            let head = if ty == "Result" || ty == "Option" { name.clone() } else { format!("{}::{name}", short(ty)) };
            if args.is_empty() {
                head
            } else {
                format!("{head}({})", list(args))
            }
        }
        Expr::Record { ty, fields } => match ty {
            Some(t) => format!("{} {{ {} }}", short(t), named(fields)),
            None => format!("{{ {} }}", named(fields)),
        },
        Expr::Update { of, fields } => format!("{} with {{ {} }}", at(of, 11), named(fields)),
        Expr::Tuple { items } => format!("({})", list(items)),
        Expr::List { items } => format!("[{}]", list(items)),
        Expr::Call { on, owner, name, args, unwrap, .. } => {
            let recv = match on {
                Some(o) => at(o, 11),
                None => short(owner).to_string(),
            };
            format!("{recv}.{name}({}){}", list(args), if *unwrap { "?" } else { "" })
        }
        Expr::OpRef { on, owner, name } => match on {
            Some(o) => format!("{}.{name}", at(o, 11)),
            None => format!("{}.{name}", short(owner)),
        },
        Expr::Std { name, args, named: n } => {
            if args.is_empty() && n.is_empty() {
                return name.clone();
            }
            let mut parts: Vec<String> = args.iter().map(expr).collect();
            parts.extend(n.iter().map(|x| format!("{}: {}", x.name, expr(&x.value))));
            format!("{name}({})", parts.join(", "))
        }
        Expr::Neg { x } => format!("-{}", at(x, 10)),
        Expr::Not { x } => format!("!{}", at(x, 10)),
        Expr::Arith { arith, a, b } => {
            let p = prec(e);
            if *arith == ArithOp::Pow {
                // Right-associative: the left side needs parentheses at equal strength.
                format!("{} {} {}", at(a, p + 1), arith.text(), at(b, p))
            } else {
                // Left-associative: the right side needs parentheses at equal strength.
                format!("{} {} {}", at(a, p), arith.text(), at(b, p + 1))
            }
        }
        Expr::Cmp { cmp, a, b, tolerant } => {
            let op = match (cmp, tolerant) {
                (CmpOp::Eq, true) => "≈",
                (CmpOp::Ne, true) => "!≈",
                (CmpOp::Lt, true) => "<~",
                (CmpOp::Le, true) => "<=~",
                (CmpOp::Gt, true) => ">~",
                (CmpOp::Ge, true) => ">=~",
                (c, false) => c.text(),
            };
            format!("{} {op} {}", at(a, 6), at(b, 6))
        }
        Expr::And { items } => items.iter().map(|x| at(x, 5)).collect::<Vec<_>>().join(" && "),
        Expr::Or { items } => items.iter().map(|x| at(x, 4)).collect::<Vec<_>>().join(" || "),
        Expr::Implies { a, b } => format!("{} => {}", at(a, 2), at(b, 1)),
        Expr::Is { value, pattern } => format!("{} is {}", at(value, 6), pat(pattern)),
        Expr::In { value, coll } => format!("{} in {}", at(value, 6), at(coll, 6)),
        Expr::Range { lo, hi, inclusive } => {
            let lo = lo.as_ref().map(|x| at(x, 7)).unwrap_or_default();
            let hi = hi.as_ref().map(|x| at(x, 7)).unwrap_or_default();
            format!("{lo}..{}{hi}", if *inclusive { "=" } else { "" })
        }
        // The row is named in the predicate (`it`, or `it2` inside another filter).
        Expr::Filter { coll, pred, .. } => format!("{} where {}", at(coll, 3), at(pred, 2)),
        Expr::Forall { var, coll, pred } => format!("for {var} in {}: {}", at(coll, 3), at(pred, 1)),
        Expr::Let { name, value, body } => format!("let {name} = {} in {}", expr(value), expr(body)),
        Expr::Then { action, check } => format!("{} then {}", at(action, 1), at(check, 1)),
        Expr::Rel { rel, var, at: x, f } => {
            let n = match rel {
                Rel::Increasing => "increasing",
                Rel::Decreasing => "decreasing",
                Rel::Convex => "convex",
                Rel::Concave => "concave",
            };
            format!("{n}({var} ↦ {}, along {})", expr(f), expr(x))
        }
        Expr::Homogeneous { var, at: xs, f } => format!("homogeneous({var} ↦ {}, scaling {})", expr(f), list(xs)),
        Expr::Slope { var, at: x, f } => format!("slope({var} ↦ {}, at {})", expr(f), expr(x)),
        Expr::Unknown { text } => format!("?({text})"),
    }
}
