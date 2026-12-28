//! Delivery, ordering and cancel-safety tests (`@delivery(mode, send: op, receive: op)` or
//! `send: op, to: X.op`, `@ordering`, `@cancel_safe` on the send or the receive).

use super::*;
use assay_ir::{Delivery, Ordering};

impl<'a> Em<'a> {
    /// One to three senders send one to four generated messages each, at once, in a world
    /// whose scheduler chooses who goes next, while one receiver takes them (`receive:`), or
    /// they leave through the external's recording fake, under `faults(X)` (`to: X.op`). Then
    /// the promise is checked on what was sent and what arrived (`assay_runtime::delivery`).
    pub(super) fn delivery(&mut self, c: &Check) -> R<String> {
        let Some(Binder::Impl { iface, components, .. }) = c.binders.first() else {
            return unsupported("no interface to check");
        };
        let def = self.d.iface(iface).ok_or_else(|| format!("unknown interface `{}`", short(iface)))?;
        let p = &def.promises;
        let Expr::Std { args, .. } = &c.body else {
            return unsupported("no promise to check");
        };
        let on_op = args.iter().find_map(|a| if let Expr::OpRef { name, .. } = a { Some(name.clone()) } else { None });
        let what = match c.kind {
            CheckKind::CancelSafe => "@cancel_safe",
            CheckKind::Ordering => "@ordering",
            _ => "@delivery",
        };
        let drop_send = c.kind == CheckKind::CancelSafe && on_op.is_some() && on_op == p.send;
        if c.kind == CheckKind::CancelSafe {
            let op = on_op.clone().unwrap_or_default();
            if !drop_send && p.receive.as_deref() != Some(op.as_str()) {
                return unsupported(format!(
                    "`@cancel_safe` on `{op}`: only the operations `@delivery` sends and receives with are tested yet"
                ));
            }
        } else {
            if let Some(op) = &on_op {
                return unsupported(format!(
                    "`{what}` on the operation `{op}`: put it on the interface, with the operations a message goes through (`@delivery(…, send: …, receive: …)`)"
                ));
            }
        }
        let (Some(mode), Some(send)) = (p.delivery, &p.send) else {
            return unsupported(format!(
                "`{}` names no operations to send and receive with: `@delivery(…, send: …, receive: …)`",
                short(iface)
            ));
        };
        if p.receive.is_none() && p.to.is_none() {
            return unsupported(format!("`{}` names no operation to receive with: `receive:` or `to:`", short(iface)));
        }
        let promise = match c.kind {
            CheckKind::Delivery => format!("Delivery({})", mode_of(mode)),
            CheckKind::Ordering => match p.ordering {
                Some(Ordering::Unordered) | None => {
                    return unsupported("`unordered` promises no order: nothing to check")
                }
                Some(o) => format!(
                    "Ordering(assay_runtime::delivery::Order::{})",
                    if o == Ordering::Total { "Total" } else { "PerKey" }
                ),
            },
            _ if drop_send => format!("CancelSafeSend({})", mode_of(mode)),
            _ => {
                if mode == Delivery::AtMostOnce {
                    return unsupported(
                        "`at_most_once` may lose a message anyway, so a receive dropped part way can't be told from it",
                    );
                }
                format!("CancelSafe({})", mode_of(mode))
            }
        };
        if components.is_empty() {
            return unsupported(format!("no component provides `{}`", short(iface)));
        }
        let find = |n: &str| {
            def.ops.iter().find(|o| o.name == n).ok_or_else(|| format!("`{}` has no operation `{n}`", short(iface)))
        };
        let so = find(send)?;
        if so.params.is_empty() {
            return unsupported(format!("`{send}` takes nothing: there is no message to follow"));
        }
        // What the send is called with: its arguments, one value or a tuple in order.
        let tys: Vec<String> = so.params.iter().map(|p| self.d.rty(&p.ty)).collect::<R<_>>()?;
        let one = tys.len() == 1;
        let msg = if one { tys[0].clone() } else { format!("({})", tys.join(", ")) };
        let field = |i: usize| if one { "m".to_string() } else { format!("m.{i}") };
        let key = so.params.iter().position(|p| p.name == "key").unwrap_or(0);
        let gens: Vec<String> = so
            .params
            .iter()
            .map(|p| Ok(format!("case.draw(&{})?", self.gen_with(&p.ty, &[], true)?)))
            .collect::<R<_>>()?;
        let draw = if one { gens[0].clone() } else { format!("({})", gens.join(", ")) };
        let call_args: Vec<String> = so
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| if Defs::by_value(&p.ty) { field(i) } else { format!("&{}", field(i)) })
            .collect();
        let aw = |o: &assay_ir::OpDef| if o.is_async { ".await" } else { "" };
        let sent = if so.fallible {
            format!("x.{}({}){}.is_ok()", ident(send), call_args.join(", "), aw(so))
        } else {
            format!("x.{}({}){};\n                    true", ident(send), call_args.join(", "), aw(so))
        };
        // Where messages arrive: a receive, giving back the message; or the external's
        // recorded calls, carrying the send's arguments it takes, by name.
        let (faults, arrive) = match (&p.receive, &p.to) {
            (Some(receive), _) => {
                let ro = find(receive)?;
                let got = match &ro.ret.ty {
                    Type::Result { ok, .. } => self.d.rty(ok)?,
                    _ => self.d.rty(&ro.ret)?,
                };
                if got != msg {
                    return unsupported(format!(
                        "`{receive}` gives `{got}` but `{send}` sends `{msg}`: a receive gives back what was sent"
                    ));
                }
                let took = if ro.fallible {
                    format!("x.{}(){}.ok()", ident(receive), aw(ro))
                } else {
                    format!("Some(x.{}(){})", ident(receive), aw(ro))
                };
                (String::new(), format!("check(\n                &w,\n                senders,\n                |m: &{msg}| format!(\"{{:?}}\", {}),\n                move |m: {msg}| async move {{\n                    {sent}\n                }},\n                move || async move {{ {took} }},", field(key)))
            }
            (None, Some(to)) => {
                let (ext, op) = to.rsplit_once('.').ok_or_else(|| format!("`to: {to}` names no operation"))?;
                let edef = self.d.iface(ext).ok_or_else(|| format!("unknown external `{}`", short(ext)))?;
                let eo = edef
                    .ops
                    .iter()
                    .find(|o| o.name == op)
                    .ok_or_else(|| format!("`{}` has no operation `{op}`", short(ext)))?;
                if !eo.is_async {
                    return unsupported(format!(
                        "`{}.{op}` isn't async: only async externals are faked yet",
                        short(ext)
                    ));
                }
                let mut sides = (Vec::new(), Vec::new());
                for q in &eo.params {
                    let i = so.params.iter().position(|p| p.name == q.name).ok_or_else(|| {
                        format!("`{}.{op}` takes `{}`, which `{send}` doesn't send", short(ext), q.name)
                    })?;
                    sides.0.push(format!("&{}", field(i)));
                    sides.1.push(format!("&c.{}", ident(&q.name)));
                }
                let tuple = |v: &[String]| if v.len() == 1 { v[0].clone() } else { format!("({})", v.join(", ")) };
                let ok = if eo.params.iter().any(|p| p.name == "ok") { "__ok" } else { "ok" };
                (
                    format!("    w.faults({:?});\n", short(ext)),
                    format!(
                        "check_to(\n                &w,\n                senders,\n                |m: &{msg}| format!(\"{{:?}}\", {}),\n                |m: &{msg}| format!(\"{{:?}}\", {}),\n                move |m: {msg}| async move {{\n                    {sent}\n                }},\n                &|w: &World| {{\n                    w.calls::<{rec}>({call:?}).into_iter().filter(|c| c.{ok}).map(|c| format!(\"{{:?}}\", {})).collect()\n                }},",
                        field(key),
                        tuple(&sides.0),
                        tuple(&sides.1),
                        rec = crate::call_type(ext, op),
                        call = format!("{}.{op}", short(ext)),
                    ),
                )
            }
            (None, None) => unreachable!("checked above"),
        };
        let mut arms = Vec::new();
        for (i, comp) in components.iter().enumerate() {
            let lead = if i + 1 == components.len() { "_".to_string() } else { i.to_string() };
            let cdef = self.d.iface(comp).ok_or_else(|| format!("unknown component `{}`", short(comp)))?;
            if !cdef.uses.is_empty() || !cdef.writes.is_empty() {
                // Its externals are the world's fakes, its store the world's.
                let v = self.in_world(comp)?;
                arms.push(format!(
                    "        {lead} => {{\n            case.note(\"subject\", &\"{}\");\n            let x = {v};\n            let x = &x;\n            assay_runtime::delivery::{arrive}\n                assay_runtime::delivery::Promise::{promise},\n            )\n        }}",
                    short(comp)
                ));
                continue;
            }
            let ps = self.params_of(comp, &[], None)?;
            let mut build = String::new();
            for (j, (_, _, v)) in ps.iter().enumerate() {
                let _ = writeln!(build, "            let p_{j} = {v};");
            }
            let shown: Vec<String> = ps.iter().map(|(raw, _, _)| format!("{raw}: {{:?}}")).collect();
            let shown_args: String = (0..ps.len()).map(|j| format!(", p_{j}")).collect();
            if ps.is_empty() {
                let _ = writeln!(build, "            case.note(\"subject\", &\"{}\");", short(comp));
                let _ = writeln!(build, "            let x = {}::default();", short(comp));
            } else {
                let _ = writeln!(
                    build,
                    "            case.note(\"subject\", &format_args!(\"{} {{{{ {} }}}}\"{shown_args}));",
                    short(comp),
                    shown.join(", ")
                );
                let sets: String = ps.iter().enumerate().map(|(j, (_, f, _))| format!(" x.{f} = p_{j};")).collect();
                let _ = writeln!(build, "            let mut x = {}::default();{sets}", short(comp));
            }
            arms.push(format!(
                "        {lead} => {{\n{build}            let x = &x;\n            assay_runtime::delivery::{arrive}\n                assay_runtime::delivery::Promise::{promise},\n            )\n        }}",
            ));
        }
        Ok(format!(
            "let cfg = cfg({name});\n\
             check({name}, &cfg, |case: &mut Case| -> Result<(), Stop> {{\n\
             \x20   let w = case.world();\n{faults}\
             \x20   let mut senders = Vec::new();\n\
             \x20   for _ in 0..case.draw(&gen::Int::new(1, 3))? {{\n\
             \x20       let mut ms = Vec::new();\n\
             \x20       for _ in 0..case.draw(&gen::Int::new(1, 4))? {{\n\
             \x20           ms.push({draw});\n\
             \x20       }}\n\
             \x20       senders.push(ms);\n\
             \x20   }}\n\
             \x20   case.note(\"senders\", &senders);\n\
             \x20   match case.draw(&gen::Variant({n}))? {{\n{arms}\n    }}\n\
             }})\n.assert();\n",
            name = lit(&c.name),
            n = components.len(),
            arms = arms.join("\n"),
        ))
    }
}

fn mode_of(d: Delivery) -> &'static str {
    match d {
        Delivery::AtMostOnce => "assay_runtime::delivery::Mode::AtMostOnce",
        Delivery::AtLeastOnce => "assay_runtime::delivery::Mode::AtLeastOnce",
        Delivery::ExactlyOnce => "assay_runtime::delivery::Mode::ExactlyOnce",
    }
}
