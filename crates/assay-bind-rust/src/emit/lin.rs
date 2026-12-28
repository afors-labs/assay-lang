//! Linearizability tests (`@concurrency(shared, linearizable: M)`).

use super::*;

impl<'a> Em<'a> {
    /// `@concurrency(shared, linearizable: M)`: up to four generated calls one at a time, then
    /// two or three threads of one to three calls each, on one provider at once. The results
    /// must match some one-at-a-time order on a fresh `M` (`assay_runtime::lin`).
    pub(super) fn linearizable(&mut self, c: &Check) -> R<String> {
        let Some(Binder::Impl { iface, components, .. }) = c.binders.first() else {
            return unsupported("no interface to check");
        };
        let Expr::Item { name: model, .. } = &c.body else {
            return unsupported("no model to check against");
        };
        if components.is_empty() {
            return unsupported(format!("no component other than the model provides `{}`", short(iface)));
        }
        let def = self.d.iface(iface).ok_or_else(|| format!("unknown interface `{}`", short(iface)))?;
        if let Some(o) = def.ops.iter().find(|o| o.is_async) {
            return unsupported(format!("`{}` is async: linearizability of async operations isn't tested yet", o.name));
        }
        if def.ops.is_empty() {
            return unsupported(format!("`{}` has no operations to call", short(iface)));
        }
        let mdef = self.d.iface(model).ok_or_else(|| format!("unknown model `{}`", short(model)))?;
        if !mdef.params.is_empty() {
            return unsupported(format!(
                "the model `{}` has parameters: a model is built fresh for every order tried",
                short(model)
            ));
        }
        let tr = short(iface);
        // The calls, as an enum with a variant per operation.
        let mut variants = Vec::new();
        let mut arms = Vec::new();
        let mut draws = Vec::new();
        for (k, o) in def.ops.iter().enumerate() {
            let vname = ident(&o.name);
            let tys: Vec<String> = o.params.iter().map(|p| self.d.rty(&p.ty)).collect::<R<_>>()?;
            let vars: Vec<String> = (0..o.params.len()).map(|i| format!("a{i}")).collect();
            let args: Vec<String> = o
                .params
                .iter()
                .zip(&vars)
                .map(|(p, v)| if Defs::by_value(&p.ty) { format!("*{v}") } else { v.clone() })
                .collect();
            let gens: Vec<String> = o
                .params
                .iter()
                .map(|p| Ok(format!("case.draw(&{})?", self.gen_with(&p.ty, &[], true)?)))
                .collect::<R<_>>()?;
            let (pat, ctor) = if o.params.is_empty() {
                (format!("Call::{vname}"), format!("Call::{vname}"))
            } else {
                (format!("Call::{vname}({})", vars.join(", ")), format!("Call::{vname}({})", gens.join(", ")))
            };
            variants.push(if tys.is_empty() { vname.clone() } else { format!("{vname}({})", tys.join(", ")) });
            arms.push(format!("        {pat} => format!(\"{{:?}}\", x.{vname}({})),", args.join(", ")));
            let lead = if k + 1 == def.ops.len() { "_".to_string() } else { k.to_string() };
            draws.push(format!("            {lead} => {ctor},"));
        }
        let mut subjects = Vec::new();
        for (i, comp) in components.iter().enumerate() {
            let lead = if i + 1 == components.len() { "_".to_string() } else { i.to_string() };
            // Parameters drawn once; each schedule builds a fresh one: its state from `Default`
            // (private fields included), then the parameters.
            let ps = self.params_of(comp, &[], None)?;
            let draws: String =
                ps.iter().enumerate().map(|(j, (_, _, v))| format!("        let p_{j} = {v};\n")).collect();
            let sets: String = ps.iter().enumerate().map(|(j, (_, f, _))| format!(" v.{f} = p_{j}.clone();")).collect();
            let shown: Vec<String> = ps.iter().map(|(raw, _, _)| format!("{raw}: {{:?}}")).collect();
            let shown = if ps.is_empty() {
                short(comp).to_string()
            } else {
                format!("{} {{{{ {} }}}}", short(comp), shown.join(", "))
            };
            let shown_args: String = (0..ps.len()).map(|j| format!(", p_{j}")).collect();
            subjects.push(format!(
                "    {lead} => {{\n{draws}        case.note(\"subject\", &format_args!(\"{shown}\"{shown_args}));\n        Box::new(move || {{\n            let mut v = {c}::default();{sets}\n            std::sync::Arc::new(v)\n        }})\n    }}",
                c = short(comp)
            ));
        }
        let body = format!(
            "#[derive(Clone, Debug)]\nenum Call {{\n    {variants}\n}}\n\
             fn run<T: {tr} + ?Sized>(x: &T, c: &Call) -> String {{\n    match c {{\n{arms}\n    }}\n}}\n\
             let cfg = cfg({name});\n\
             check({name}, &cfg, |case: &mut Case| -> Result<(), Stop> {{\n\
             let subject: Box<dyn Fn() -> std::sync::Arc<dyn {tr} + Send + Sync>> = match case.draw(&gen::Variant({n}))? {{\n{subjects}\n}};\n\
             let mut first = Vec::new();\n\
             for _ in 0..case.draw(&gen::Int::new(0, 4))? {{\n    first.push(match case.draw(&gen::Variant({k}))? {{\n{draws}\n    }});\n}}\n\
             case.note(\"first\", &first);\n\
             let mut threads = Vec::new();\n\
             for _ in 0..case.draw(&gen::Int::new(2, 3))? {{\n    let mut calls = Vec::new();\n    for _ in 0..case.draw(&gen::Int::new(1, 3))? {{\n        calls.push(match case.draw(&gen::Variant({k}))? {{\n{draws}\n        }});\n    }}\n    threads.push(calls);\n}}\n\
             case.note(\"threads\", &threads);\n\
             assay_runtime::lin::linearizable(case, &*subject, first, threads, run::<dyn {tr} + Send + Sync>, &|| Box::new({model}::default()), run::<{model}>)\n\
             }})\n.assert();\n",
            variants = variants.join(",\n    "),
            arms = arms.join("\n"),
            name = lit(&c.name),
            n = components.len(),
            subjects = subjects.join("\n"),
            k = def.ops.len(),
            draws = draws.join("\n"),
            model = short(model),
        );
        Ok(body)
    }
}
