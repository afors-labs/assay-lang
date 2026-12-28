//! Formula checks: `reference(…)` and `converges(…)`.

use super::*;

impl<'a> Em<'a> {
    /// `reference(op, at: {…}[, stderr: k, seeds: n])`.
    pub(super) fn reference(&mut self, c: &Check, env: &Env) -> R<String> {
        let (subject, sop) = self.subject(c)?;
        let Expr::Std { args, named, .. } = &c.body else { return unsupported("a malformed reference") };
        let Some(Expr::OpRef { on, name: rop, .. }) = args.first() else {
            return unsupported("`reference` needs an operation");
        };
        let rcomp = match on.as_deref() {
            Some(Expr::Item { name, .. }) => name.clone(),
            _ => return unsupported("`reference` to an operation of something other than a component"),
        };
        let at = named_record(named, "at");
        let stderr = named.iter().find(|n| n.name == "stderr").and_then(|n| const_num(&n.value));
        let seeds = named.iter().find(|n| n.name == "seeds").and_then(|n| const_num(&n.value));
        let call_args = self.op_args(c, env)?;
        let reference = format!("({}).{}({call_args})", self.construct(&rcomp, &[], None)?, ident(rop));
        let mut s = String::new();
        match (stderr, seeds) {
            (Some(k), Some(n)) => {
                let subj = self.construct(&subject, &at, Some("*__seed"))?;
                let _ = writeln!(
                    s,
                    "let __seeds = stat::seeds(case.entry_seed(), {});\nlet __runs: Result<Vec<f64>, _> = __seeds.iter().map(|__seed| ({subj}).{}({call_args})).collect();",
                    n as u64,
                    ident(&sop)
                );
                let _ = writeln!(
                    s,
                    "match stat::outcomes(__runs, {reference}.map(|__r| vec![__r]))? {{\n    Some((__est, __r)) => stat::reference_stderr(case, &__est, __r[0], {}, &tol)?,\n    None => {{}}\n}}",
                    f64_lit(k)
                );
            }
            (None, None) => {
                let subj = self.construct(&subject, &at, None)?;
                let _ = writeln!(s, "let __subject = {subj};\ncase.note(\"subject\", &__subject);");
                let _ = writeln!(
                    s,
                    "match stat::outcomes(__subject.{}({call_args}), {reference})? {{\n    Some((__v, __r)) => stat::reference(__v, __r, &tol)?,\n    None => {{}}\n}}",
                    ident(&sop)
                );
            }
            _ => return unsupported("`stderr:` and `seeds:` go together"),
        }
        Ok(s)
    }

    /// `converges(param, order: p, over: […][, tol: t])`, against the formula's `reference`.
    pub(super) fn converges(&mut self, c: &Check, env: &Env) -> R<String> {
        let (subject, sop) = self.subject(c)?;
        let Expr::Std { args, named, .. } = &c.body else { return unsupported("a malformed convergence check") };
        let Some(Expr::Param { name: param }) = args.first() else {
            return unsupported("`converges` needs a parameter of the component");
        };
        let order = named
            .iter()
            .find(|n| n.name == "order")
            .and_then(|n| const_num(&n.value))
            .ok_or("`converges` needs `order:`")?;
        let tol = named.iter().find(|n| n.name == "tol").and_then(|n| const_num(&n.value));
        let over: Vec<f64> = match named.iter().find(|n| n.name == "over").map(|n| &n.value) {
            Some(Expr::List { items }) => items.iter().filter_map(const_num).collect(),
            _ => return unsupported("`converges` needs `over: [...]`"),
        };
        // The reference: the formula's own `reference` entry (L022 otherwise).
        let sib = self
            .m
            .checks
            .iter()
            .find(|k| k.kind == CheckKind::Reference && k.subject == c.subject)
            .ok_or("`converges` without a `reference` in its formula (L022)")?;
        let Expr::Std { args: rargs, named: rnamed, .. } = &sib.body else {
            return unsupported("a malformed reference");
        };
        let Some(Expr::OpRef { on: Some(on), name: rop, .. }) = rargs.first() else {
            return unsupported("`reference` needs an operation");
        };
        let Expr::Item { name: rcomp, .. } = on.as_ref() else {
            return unsupported("a reference that isn't a component");
        };
        let def = self.d.iface(&subject).ok_or("unknown subject")?;
        let pdef = def
            .params
            .iter()
            .find(|p| p.name == *param)
            .ok_or_else(|| format!("`{}` has no parameter `{param}`", short(&subject)))?;
        let pty = self.d.rty(&pdef.ty)?;
        let seeded = def.params.iter().any(|p| p.name == "seed");
        let call_args = self.op_args(c, env)?;
        let reference = format!("({}).{}({call_args})", self.construct(rcomp, &[], None)?, ident(rop));
        // Other parameters: the reference entry's `at`, less the one that varies.
        let at: Vec<assay_ir::Named> = named_record(rnamed, "at").into_iter().filter(|a| a.name != *param).collect();
        let mut at_n = at.clone();
        at_n.push(assay_ir::Named { name: param.clone(), value: Expr::var("__n") });
        let mut s = String::new();
        let _ = writeln!(
            s,
            "let __r = match {reference} {{\n    Ok(__r) => __r,\n    Err(_) => return Err(Stop::Inconclusive),\n}};"
        );
        let over_lits: Vec<String> = over.iter().map(|v| f64_lit(*v)).collect();
        let _ = writeln!(s, "let __over = [{}];\nlet mut __errors = Vec::new();", over_lits.join(", "));
        if seeded {
            let _ = writeln!(s, "let __seeds = stat::seeds(case.entry_seed(), 8);");
        }
        let _ = writeln!(s, "for __n_f in __over {{\n    let __n = __n_f as {pty};");
        if seeded {
            let subj = self.construct(&subject, &at_n, Some("*__seed"))?;
            let _ = writeln!(
                s,
                "    let __runs = __seeds.iter().map(|__seed| used({}, ({subj}).{}({call_args}))).collect::<Result<Vec<f64>, Stop>>()?;\n    __errors.push(stat::rms_error(&__runs, __r));",
                lit(&format!("{}.{sop}", short(&subject))),
                ident(&sop)
            );
        } else {
            let subj = self.construct(&subject, &at_n, None)?;
            let _ = writeln!(
                s,
                "    let __v = used({}, ({subj}).{}({call_args}))?;\n    __errors.push((__v - __r).abs());",
                lit(&format!("{}.{sop}", short(&subject))),
                ident(&sop)
            );
        }
        let _ = writeln!(s, "}}");
        let _ = writeln!(
            s,
            "stat::converges(case, &__over, &__errors, {}, {}, __r)?;",
            f64_lit(order),
            tol.map(|t| format!("Some({})", f64_lit(t))).unwrap_or("None".into())
        );
        Ok(s)
    }

    fn subject(&self, c: &Check) -> R<(String, String)> {
        let s = c.subject.as_ref().ok_or("a formula check without a subject")?;
        Ok((s.component.clone(), s.op.clone()))
    }

    /// The binders, as arguments to the subject's operation.
    fn op_args(&self, c: &Check, env: &Env) -> R<String> {
        let mut xs = Vec::new();
        for b in &c.binders {
            let t = env.get(b.name()).ok_or("an unbound binder")?;
            xs.push(if Defs::by_value(t) { local(b.name()) } else { format!("&{}", local(b.name())) });
        }
        Ok(xs.join(", "))
    }
}
