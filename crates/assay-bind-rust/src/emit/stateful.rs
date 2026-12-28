//! Stateful checks (reference §8.6): laws `under faults(…)`/`crash`, laws that read the
//! store or call async operations, and invariants. Each runs in an `assay_runtime::World`:
//! the store's tables, recording fakes for the externals, a scheduler and crash points.
//!
//! What the emitted file gets, once:
//! - for each external, a struct per operation for its recorded calls (its arguments and
//!   `ok`) and a fake implementing its trait through `World::call`;
//! - for each table, a generator of starting rows (keys from the id pool, a machine's
//!   column in an initial state, columns bounded by the invariants' simple comparisons);
//! - `starting_state`, `note_state` and `machines`.
//!
//! A law's test then draws its inputs, builds the world, draws a starting state in which
//! every invariant and the law's `where` hold (up to 16 tries), runs the body with
//! invariants checked after every effectful step, and settles. An invariant's test is a
//! random walk: up to three steps of one or two concurrent calls to the operations of the
//! components that write the store, under faults and crash, with only that invariant
//! checked.

use super::*;
use crate::{call_type, row_type, sig};
use assay_ir::{ColumnDef, IfaceDef, Range, TableDef};

/// Starting states drawn before the case is rejected.
const STATE_TRIES: u32 = 16;

impl<'a> Em<'a> {
    /// Whether a check runs in a world: `under …`, or a body that reads the store, recorded
    /// calls or calls an async operation. Invariants always do.
    pub(super) fn is_stateful(&self, c: &Check) -> bool {
        c.under.is_some()
            || c.kind == CheckKind::Invariant
            || c.assume.iter().chain([&c.body]).any(|e| self.touches_world(e))
            // Delivery through an external runs against its fake.
            || matches!(c.kind, CheckKind::Delivery | CheckKind::Ordering | CheckKind::CancelSafe)
    }

    fn touches_world(&self, e: &Expr) -> bool {
        let here = match e {
            Expr::Item { kind, .. } => *kind == ItemKind::Store,
            Expr::OpRef { owner, .. } => self.d.iface(owner).is_some_and(|i| i.kind == IfaceKind::External),
            Expr::Call { owner, name, .. } => self.op(owner, name).is_some_and(|o| o.is_async),
            Expr::Std { name, .. } => matches!(name.as_str(), "concurrently" | "unchanged" | "eventually"),
            Expr::Then { .. } => true,
            _ => false,
        };
        here || e.any_child(|x| self.touches_world(x))
    }

    fn op(&self, owner: &str, name: &str) -> Option<&'a assay_ir::OpDef> {
        self.d.iface(owner)?.ops.iter().find(|o| o.name == name)
    }

    pub(super) fn table(&self, name: &str) -> Option<&'a TableDef> {
        self.m.stores.iter().flat_map(|s| &s.tables).find(|t| t.name == name)
    }

    fn externals(&self) -> Vec<&'a IfaceDef> {
        self.m.ifaces.iter().filter(|i| i.kind == IfaceKind::External).collect()
    }

    /// Components that write a store and provide nothing: they run in the background.
    fn workers(&self) -> Vec<&'a IfaceDef> {
        self.m
            .ifaces
            .iter()
            .filter(|i| i.kind == IfaceKind::Component && i.provides.is_empty() && !i.writes.is_empty())
            .collect()
    }

    /// Components that write a store and provide interfaces: an invariant's random walk
    /// calls their operations.
    fn writers(&self) -> Vec<&'a IfaceDef> {
        self.m
            .ifaces
            .iter()
            .filter(|i| i.kind == IfaceKind::Component && !i.provides.is_empty() && !i.writes.is_empty())
            .collect()
    }

    /// The field type of a row or a recorded call.
    pub(super) fn world_field_type(&self, t: &TypeRef, field: &str) -> Option<TypeRef> {
        match &t.ty {
            Type::Row { table } => self.table(table)?.columns.iter().find(|c| c.name == field).map(|c| c.ty.clone()),
            Type::Named { name } if name.starts_with("call:") => {
                let (ext, op) = name["call:".len()..].split_once('.')?;
                if let Some(p) = self.op(ext, op)?.params.iter().find(|p| p.name == field) {
                    return Some(p.ty.clone());
                }
                if field == "ok" {
                    return Some(TypeRef::of(Type::Prim { name: "bool".into() }));
                }
                None
            }
            _ => None,
        }
    }

    /// The type of a table or of recorded calls, as a list.
    pub(super) fn world_ty_of(&self, e: &Expr) -> Option<TypeRef> {
        match e {
            Expr::Field { of, name } if matches!(&**of, Expr::Item { kind: ItemKind::Store, .. }) => {
                Some(TypeRef::of(Type::List { of: Box::new(TypeRef::of(Type::Row { table: name.clone() })) }))
            }
            Expr::OpRef { owner, name, .. } if self.d.iface(owner).is_some_and(|i| i.kind == IfaceKind::External) => {
                let rec = TypeRef::of(Type::Named { name: format!("call:{}.{name}", short(owner)) });
                Some(TypeRef::of(Type::List { of: Box::new(rec) }))
            }
            _ => None,
        }
    }

    /// The value of a table, recorded calls or a world function; `None` if `e` isn't one.
    pub(super) fn world_ex(&mut self, e: &Expr, env: &Env) -> Option<R<String>> {
        if !self.world {
            return None;
        }
        Some(match e {
            Expr::Field { of, name } if matches!(&**of, Expr::Item { kind: ItemKind::Store, .. }) => {
                Ok(format!("w.rows::<{}>()", row_type(name)))
            }
            Expr::OpRef { owner, name, .. } if self.d.iface(owner).is_some_and(|i| i.kind == IfaceKind::External) => {
                Ok(format!("w.calls::<{}>({:?})", call_type(owner, name), format!("{}.{name}", short(owner))))
            }
            Expr::Std { name, args, .. } if name == "unchanged" => {
                let mut ts = Vec::new();
                for a in args {
                    match a {
                        Expr::Field { of, name } if matches!(&**of, Expr::Item { kind: ItemKind::Store, .. }) => {
                            ts.push(format!("{name:?}"));
                        }
                        _ => return Some(unsupported("`unchanged` of something other than a table")),
                    }
                }
                Ok(format!("w.unchanged(&before, &[{}])", ts.join(", ")))
            }
            Expr::Std { name, .. } if name == "concurrently" => {
                unsupported("`concurrently` is an action: it goes on the left of `then`")
            }
            _ => {
                let _ = env;
                return None;
            }
        })
    }

    // ------------------------------------------------------------ shared items

    /// The items every stateful test uses: recorded calls, fakes, row generators, the
    /// starting state and the machines.
    pub(super) fn world_items(&mut self) -> String {
        let mut out = String::new();
        for ext in self.externals() {
            match self.fake(ext) {
                Ok(s) => out.push_str(&s),
                Err(e) => {
                    let _ = writeln!(out, "// no fake for {}: {e}\n", short(&ext.name));
                }
            }
        }
        let bounds = self.invariant_bounds();
        let mut seeds = Vec::new();
        let mut notes = Vec::new();
        for st in &self.m.stores {
            for t in &st.tables {
                match self.row_gen(t, &bounds) {
                    Ok((f, draw)) => {
                        out.push_str(&f);
                        seeds.push(format!("    w.seed(case.draw(&{draw})?);"));
                        notes.push(format!(
                            "    case.note({:?}, &w.rows::<{}>());",
                            format!("{}.{}", short(&st.name), t.name),
                            row_type(&t.name)
                        ));
                    }
                    Err(e) => {
                        let _ = writeln!(out, "// no starting rows for {}: {e}\n", t.name);
                    }
                }
            }
        }
        let _ = writeln!(
            out,
            "/// The store's starting rows (§8.6).\nfn starting_state(case: &mut Case, w: &World) -> Result<(), Stop> {{\n{}\n    Ok(())\n}}\n",
            seeds.join("\n")
        );
        let _ = writeln!(out, "fn note_state(case: &mut Case, w: &World) {{\n{}\n}}\n", notes.join("\n"));
        let mut ms = Vec::new();
        for mc in &self.m.machines {
            let ts: Vec<String> = mc.transitions.iter().map(|(a, b)| format!("({a:?}, {b:?})")).collect();
            let starts: Vec<String> = mc.initial.iter().map(|s| format!("{s:?}")).collect();
            ms.push(format!(
                "    w.machine({:?}, {:?}, {:?}, &[{}], &[{}]);",
                mc.name,
                mc.table,
                mc.column,
                ts.join(", "),
                starts.join(", ")
            ));
        }
        let _ = writeln!(
            out,
            "/// The machines on the store's columns.\nfn machines(w: &World) {{\n{}\n}}\n",
            ms.join("\n")
        );
        out
    }

    /// A recorded-call struct per operation, and a fake implementing the external's trait.
    fn fake(&mut self, ext: &IfaceDef) -> R<String> {
        let name = short(&ext.name);
        let mut out = String::new();
        let mut methods = Vec::new();
        for op in &ext.ops {
            if !op.is_async {
                return unsupported(format!("`{}` isn't async: only async externals are faked yet", op.name));
            }
            let rec = call_type(&ext.name, &op.name);
            let ok_field = if op.params.iter().any(|p| p.name == "ok") { "__ok" } else { "ok" };
            let mut fields = Vec::new();
            let mut init = Vec::new();
            for p in &op.params {
                let t = self.d.rty(&p.ty)?;
                fields.push(format!("{}: {t}", ident(&p.name)));
                let owned = match &p.ty.ty {
                    _ if Defs::by_value(&p.ty) => ident(&p.name),
                    Type::List { .. } => format!("{}.to_vec()", ident(&p.name)),
                    _ if t == "Vec<u8>" => format!("{}.to_vec()", ident(&p.name)),
                    _ if t == "String" => format!("{}.to_string()", ident(&p.name)),
                    _ => format!("{}.clone()", ident(&p.name)),
                };
                init.push(format!("{}: {owned}", ident(&p.name)));
            }
            let _ = writeln!(
                out,
                "/// A recorded call to `{name}.{}`.\n#[derive(Clone, Debug)]\nstruct {rec} {{ {}{}{ok_field}: bool }}\n",
                op.name,
                fields.join(", "),
                if fields.is_empty() { "" } else { ", " }
            );
            let ret = self.d.rty(&op.ret)?;
            let (ok, err, is_ok) = match &op.ret.ty {
                Type::Result { ok, err } => {
                    let okg = if self.d.rty(ok)? == "()" {
                        "Ok(())".to_string()
                    } else {
                        format!("Ok({}.draw(s)?)", self.gen(ok, &[])?)
                    };
                    (okg, format!("Err({}.draw(s)?)", self.gen(err, &[])?), "__r.is_ok()")
                }
                _ if ret == "()" => ("()".to_string(), "()".to_string(), "true"),
                _ => {
                    let g = format!("{}.draw(s)?", self.gen(&op.ret, &[])?);
                    (g.clone(), g, "true")
                }
            };
            let draw = |body: &str| format!("|s: &mut Source| -> Result<{ret}, Overrun> {{ Ok({body}) }}");
            methods.push(format!(
                "    {} {{\n        self.0\n            .call(\n                {:?},\n                |__r: &{ret}| {rec} {{ {}{}{ok_field}: {is_ok} }},\n                {},\n                {},\n            )\n            .await\n    }}",
                sig(self.d, op),
                format!("{name}.{}", op.name),
                init.join(", "),
                if init.is_empty() { "" } else { ", " },
                draw(&ok),
                draw(&err),
            ));
        }
        let _ = writeln!(
            out,
            "/// A recording fake of `{name}` (§8.6).\nstruct Fake{name}(World);\n\nimpl {name} for Fake{name} {{\n{}\n}}\n",
            methods.join("\n\n")
        );
        Ok(out)
    }

    /// Column bounds from the invariants' simple comparisons: `for s in db.stock: s.available >= 0`.
    fn invariant_bounds(&self) -> Vec<(String, String, CmpOp, Expr)> {
        let mut out = Vec::new();
        for c in self.m.checks.iter().filter(|c| c.kind == CheckKind::Invariant) {
            let Expr::Forall { var, coll, pred } = &c.body else { continue };
            let Expr::Field { of, name: table } = &**coll else { continue };
            if !matches!(&**of, Expr::Item { kind: ItemKind::Store, .. }) {
                continue;
            }
            let items = match &**pred {
                Expr::And { items } => items.iter().collect(),
                p => vec![p],
            };
            for p in items {
                let Expr::Cmp { cmp, a, b, .. } = p else { continue };
                let (col, expr, op) = match (&**a, const_num(b).is_some(), const_num(a).is_some(), &**b) {
                    (Expr::Field { of, name }, true, _, _) if matches!(&**of, Expr::Var { name } if name == var) => {
                        (name, (**b).clone(), *cmp)
                    }
                    (_, _, true, Expr::Field { of, name }) if matches!(&**of, Expr::Var { name } if name == var) => {
                        (name, (**a).clone(), cmp.flip())
                    }
                    _ => continue,
                };
                out.push((table.clone(), col.clone(), op, expr));
            }
        }
        out
    }

    /// A table's row generator, and the generator of its starting rows.
    fn row_gen(&mut self, t: &TableDef, bounds: &[(String, String, CmpOp, Expr)]) -> R<(String, String)> {
        let rt = row_type(&t.name);
        let fname = format!("gen_{}_row", snake(&t.name));
        let mut fs = Vec::new();
        for col in &t.columns {
            let v = if col.name == t.key {
                "key".to_string()
            } else if let Some(mc) = self.m.machines.iter().find(|m| m.table == t.name && m.column == col.name) {
                let ty = match &col.ty.ty {
                    Type::Named { name } => short(name).to_string(),
                    _ => return unsupported(format!("machine `{}` on a column that isn't an enum", mc.name)),
                };
                match mc.initial.as_slice() {
                    [] => return unsupported(format!("machine `{}` has no initial state", mc.name)),
                    [one] => format!("{ty}::{one}"),
                    many => {
                        let arms: Vec<String> = many
                            .iter()
                            .enumerate()
                            .map(|(i, st)| {
                                format!(
                                    "{} => {ty}::{st}",
                                    if i + 1 == many.len() { "_".to_string() } else { i.to_string() }
                                )
                            })
                            .collect();
                        format!("match gen::Variant({}).draw(s)? {{ {} }}", many.len(), arms.join(", "))
                    }
                }
            } else {
                let ty = bounded(col, t, bounds);
                let g = match &ty.ty {
                    Type::Row { .. } => "gen::Id::default()".to_string(),
                    _ => self.gen(&ty, &[])?,
                };
                format!("{g}.draw(s)?")
            };
            fs.push(format!("{}: {v}", ident(&col.name)));
        }
        let key = t.columns.iter().find(|c| c.name == t.key).ok_or("a table without its key column")?;
        let f = format!(
            "fn {fname}(s: &mut Source, key: String) -> Result<{rt}, Overrun> {{\n    Ok({rt} {{ {} }})\n}}\n\n",
            fs.join(", ")
        );
        let draw = match &key.ty.ty {
            Type::Prim { name } if name == "id" => format!("gen::keyed({fname})"),
            _ => {
                let kt = self.d.rty(&key.ty)?;
                if kt != "String" {
                    return unsupported(format!("a key of type `{kt}`: only text keys yet"));
                }
                format!(
                    "gen::list(gen::from_fn(|s: &mut Source| {{ let key = {}.draw(s)?; {fname}(s, key) }}), 0, 4)",
                    self.gen(&key.ty, &[])?
                )
            }
        };
        Ok((f, draw))
    }

    // ------------------------------------------------------------ tests

    /// `w.invariant(…)` for each invariant (or only `only`).
    fn invariants(&mut self, only: Option<&str>) -> R<String> {
        let mut out = String::new();
        let invs: Vec<&'a Check> = self.m.checks.iter().filter(|c| c.kind == CheckKind::Invariant).collect();
        for inv in invs {
            if only.is_some_and(|o| o != inv.name) {
                continue;
            }
            let (eventually, body) = match &inv.body {
                Expr::Std { name, args, .. } if name == "eventually" && args.len() == 1 => (true, &args[0]),
                b => (false, b),
            };
            let mut env = Env::new();
            let stmts = self.stmts(body, &mut env)?;
            let _ = writeln!(
                out,
                "w.invariant({:?}, {eventually}, |w: &World| -> Result<(), Stop> {{\n{}    Ok(())\n}});",
                inv.name,
                indent(&stmts, 1)
            );
        }
        Ok(out)
    }

    /// The starting state: drawn until the invariants and `conds` hold.
    fn start(&mut self, conds: &[String]) -> String {
        let cond =
            if conds.is_empty() { "w.holds()".to_string() } else { format!("w.holds() && {}", conds.join(" && ")) };
        format!(
            "let mut __held = false;\nfor _ in 0..{STATE_TRIES} {{\n    w.clear();\n    starting_state(case, &w)?;\n    if {cond} {{\n        __held = true;\n        break;\n    }}\n}}\nassume(__held)?;\nnote_state(case, &w);\n"
        )
    }

    /// A component in the world: its parameters drawn, fakes for the externals it uses, the
    /// store it writes.
    pub(super) fn in_world(&mut self, comp: &str) -> R<String> {
        let def = self.d.iface(comp).ok_or_else(|| format!("unknown component `{}`", short(comp)))?;
        let mut fs = Vec::new();
        for p in &def.params {
            fs.push(format!("{}: case.draw(&{})?", ident(&p.name), self.gen(&p.ty, &[])?));
        }
        for u in &def.uses {
            match self.d.iface(u) {
                Some(i) if i.kind == IfaceKind::External => {
                    fs.push(format!("{}: Fake{}(w.clone())", snake(short(u)), short(u)));
                }
                _ => return unsupported(format!("`{}` uses `{}`, which isn't an external", short(comp), short(u))),
            }
        }
        let mut stores: Vec<&str> = def.writes.iter().map(|w| short(&w.store)).collect();
        stores.sort();
        stores.dedup();
        for s in stores {
            fs.push(format!("{}: w.db()", ident(s)));
        }
        if crate::concurrent(self.d, def) {
            // It holds state of its own: built with `new`, which fills the rest.
            let args: Vec<&str> = fs.iter().map(|f| f.split_once(": ").map_or(f.as_str(), |(_, v)| v)).collect();
            return Ok(format!("{}::new({})", short(comp), args.join(", ")));
        }
        Ok(format!("{} {{ {} }}", short(comp), fs.join(", ")))
    }

    fn register_workers(&mut self) -> R<String> {
        let mut out = String::new();
        for wk in self.workers() {
            let v = self.in_world(&wk.name)?;
            let _ = writeln!(
                out,
                "{{\n    let __x = std::rc::Rc::new({v});\n    w.worker({:?}, move || {{\n        let __x = __x.clone();\n        async move {{ __x.step().await }}\n    }});\n}}",
                short(&wk.name)
            );
        }
        Ok(out)
    }

    /// `given X.op = fails(n)` or `fails(n, e)`: the first `n` calls return `Err(e)` (by
    /// default a generated declared `Err`, drawn once per case), the rest a generated `Ok`.
    fn fails(&mut self, call: &str, o: &assay_ir::OpDef, args: &[Expr], env: &Env) -> R<String> {
        let Type::Result { ok, err } = &o.ret.ty else {
            return unsupported(format!("`{call}` can't fail: it doesn't return `Result`"));
        };
        let n = match args.first() {
            Some(Expr::Lit { value: Lit::Int(n), .. }) if n.parse::<u64>().is_ok() => n.clone(),
            _ => return unsupported("`fails(n)` takes a whole number of calls"),
        };
        let e = match args.get(1) {
            Some(e) => self.ex(e, env, Some(err))?,
            None => format!("case.draw(&{})?", self.gen(err, &[])?),
        };
        let okv =
            if self.d.rty(ok)? == "()" { "()".to_string() } else { format!("case.draw(&{})?", self.gen(ok, &[])?) };
        let rt = self.d.rty(&o.ret)?;
        Ok(format!(
            "{{\n    let (__e, __ok) = ({e}, {okv});\n    case.note(\"{call} fails with\", &__e);\n    let __k = std::cell::Cell::new(0u64);\n    w.fix({call:?}, move || -> {rt} {{\n        let k = __k.get();\n        __k.set(k + 1);\n        if k < {n} {{ Err(__e.clone()) }} else {{ Ok(__ok.clone()) }}\n    }});\n}}\n"
        ))
    }

    /// One action, as a future of `Result<(), ()>`: whether it succeeded.
    fn action(&mut self, e: &Expr, env: &Env) -> R<String> {
        match e {
            Expr::Call { owner, name, .. } => {
                let call = self.ex(e, env, None)?;
                let fallible = self.op(owner, name).is_some_and(|o| o.fallible);
                Ok(if fallible {
                    format!("{call}.map(|_| ()).map_err(|_| ())")
                } else {
                    format!("{{ let _ = {call}; Ok::<(), ()>(()) }}")
                })
            }
            _ => unsupported(format!("an action that isn't a call: `{}`", print::expr(e))),
        }
    }

    /// The left of `then`: actions whose results aren't used (§7.3), each counted.
    fn actions(&mut self, e: &Expr, env: &Env) -> R<String> {
        match e {
            Expr::Std { name, args, .. } if name == "concurrently" => {
                let mut xs = Vec::new();
                for a in args {
                    xs.push(format!(
                        "    Box::pin(async {{ {} }}) as Pin<Box<dyn Future<Output = Result<(), ()>> + '_>>,",
                        self.action(a, env)?
                    ));
                }
                Ok(format!(
                    "let __rs = w.concurrently(vec![\n{}\n]).await;\nfor __r in __rs {{\n    case.action(__r.unwrap_or(Err(())));\n}}\n",
                    xs.join("\n")
                ))
            }
            _ => Ok(format!("case.action({});\n", self.action(e, env)?)),
        }
    }

    /// A stateful law's test body (inside `check`).
    pub(super) fn stateful_law(&mut self, c: &'a Check) -> R<String> {
        let mut env = Env::new();
        let mut s = String::new();
        let mut impls = Vec::new();
        self.consumed_refines.clear();
        for b in &c.binders {
            match b {
                Binder::Gen { name, ty } => {
                    let g = self.gen(ty, std::slice::from_ref(name))?;
                    let _ = writeln!(s, "let {} = case.input({}, &{g})?;", local(name), lit(name));
                    env.insert(name.clone(), ty.clone());
                }
                Binder::Impl { name, iface, components } => {
                    let [comp] = components.as_slice() else {
                        return unsupported(format!(
                            "{} components provide `{}`: a stateful law runs one, so name it (`{name}: {}`)",
                            components.len(),
                            short(iface),
                            components.first().map(|c| short(c)).unwrap_or("C")
                        ));
                    };
                    impls.push((name.clone(), comp.clone()));
                    env.insert(name.clone(), TypeRef::of(Type::Iface { name: iface.clone() }));
                }
                Binder::Data { name, .. } => return unsupported(format!("`{name} in …` draws existing data: not yet")),
            }
        }
        s.push_str(&self.given_bindings(c, &mut env)?);
        s.push_str("let w = case.world();\n");
        if let Some(u) = &c.under {
            for f in &u.faults {
                let _ = writeln!(s, "w.faults({:?});", short(f));
            }
            if u.crash {
                s.push_str("w.crash()?;\n");
            }
        }
        for f in &c.fixed {
            if let Fix::Value { path, value } = f {
                if let [ext, op] = path.as_slice() {
                    if let Some(o) = self
                        .d
                        .iface(ext)
                        .filter(|i| i.kind == IfaceKind::External)
                        .and_then(|i| i.ops.iter().find(|o| o.name == *op))
                    {
                        let rt = self.d.rty(&o.ret)?;
                        let call = format!("{}.{op}", short(ext));
                        if let Expr::Std { name, args, .. } = value {
                            if name == "fails" {
                                s.push_str(&self.fails(&call, o, args, &env)?);
                                continue;
                            }
                        }
                        let v = self.ex(value, &env, Some(&o.ret))?;
                        let _ = writeln!(s, "w.fix({call:?}, || -> {rt} {{ {v} }});");
                    }
                }
            }
        }
        s.push_str("machines(&w);\n");
        s.push_str(&self.invariants(None)?);
        let mut conds = Vec::new();
        for cond in self.unconsumed_refine_exprs(c, &env)? {
            conds.push(format!("({cond})"));
        }
        for a in &c.assume {
            conds.push(format!("({})", self.ex(a, &env, None)?));
        }
        s.push_str(&self.start(&conds));
        s.push_str(&self.register_workers()?);
        for (name, comp) in &impls {
            let v = self.in_world(comp)?;
            let _ = writeln!(s, "let {} = {v};", local(name));
        }
        s.push_str("let before = w.snapshot();\n");
        match &c.body {
            Expr::Then { action, check } => {
                let acts = self.actions(action, &env)?;
                let _ = writeln!(
                    s,
                    "let __acted = w.run(async {{\n{}    Ok::<(), Stop>(())\n}})?;\nif let Some(__r) = __acted {{\n    __r?;\n}}",
                    indent(&acts, 1)
                );
                if self.has_async(check) {
                    return unsupported("an async call after `then`");
                }
                // `then eventually(e)`: once the background components are idle.
                let check = match &**check {
                    Expr::Std { name, args, .. } if name == "eventually" && args.len() == 1 => {
                        s.push_str("w.settle()?;\n");
                        &args[0]
                    }
                    c => c,
                };
                s.push_str(&self.stmts(check, &mut env)?);
            }
            body => {
                let b = self.stmts(body, &mut env)?;
                let _ = writeln!(
                    s,
                    "let __ran = w.run(async {{\n{}    Ok::<(), Stop>(())\n}})?;\nmatch __ran {{\n    Some(__r) => __r?,\n    // Cut short by a crash or a timeout: the body has no result to check.\n    None => return Err(Stop::Inconclusive),\n}}",
                    indent(&b, 1)
                );
            }
        }
        s.push_str("w.settle()?;\n");
        Ok(s)
    }

    fn has_async(&self, e: &Expr) -> bool {
        matches!(e, Expr::Call { owner, name, .. } if self.op(owner, name).is_some_and(|o| o.is_async))
            || e.any_child(|x| self.has_async(x))
    }

    /// An invariant's test: a random walk over the operations of the components that write
    /// the store, checked after every effectful step.
    pub(super) fn invariant_walk(&mut self, c: &'a Check) -> R<String> {
        let writers = self.writers();
        if writers.is_empty() {
            return unsupported("no component writes the store and provides an operation to call");
        }
        let mut s = String::from("let w = case.world();\n");
        let mut faulty: Vec<String> = Vec::new();
        for wr in writers.iter().chain(self.workers().iter()) {
            for u in &wr.uses {
                if !faulty.contains(u) {
                    faulty.push(u.clone());
                }
            }
        }
        for f in &faulty {
            let _ = writeln!(s, "w.faults({:?});", short(f));
        }
        s.push_str("w.crash()?;\nmachines(&w);\n");
        s.push_str(&self.invariants(Some(&c.name))?);
        s.push_str(&self.start(&[]));
        s.push_str(&self.register_workers()?);
        // The operations to call, each with its arguments drawn.
        let mut arms = Vec::new();
        for (k, wr) in writers.iter().enumerate() {
            let v = self.in_world(&wr.name)?;
            let _ = writeln!(s, "let x{k} = {v};");
            for p in &wr.provides {
                let Some(iface) = self.d.iface(p) else { continue };
                for op in &iface.ops {
                    let mut draws = Vec::new();
                    let mut args = Vec::new();
                    for (j, prm) in op.params.iter().enumerate() {
                        draws.push(format!("let a{j} = case.draw(&{})?;", self.gen(&prm.ty, &[])?));
                        args.push(if Defs::by_value(&prm.ty) { format!("a{j}") } else { format!("&a{j}") });
                    }
                    let call = format!("x.{}({})", ident(&op.name), args.join(", "));
                    let call = if op.is_async { format!("{call}.await") } else { call };
                    let fut = if op.fallible {
                        format!("{call}.map(|_| ()).map_err(|_| ())")
                    } else {
                        format!("{{ let _ = {call}; Ok::<(), ()>(()) }}")
                    };
                    arms.push(format!(
                        "{{\n    let x = &x{k};\n    {}\n    acts.push(Box::pin(async move {{ {fut} }}));\n}}",
                        draws.join("\n    ")
                    ));
                }
            }
        }
        if arms.is_empty() {
            return unsupported("the components that write the store provide no operations");
        }
        let n = arms.len();
        let arms: Vec<String> = arms
            .into_iter()
            .enumerate()
            .map(|(i, a)| {
                format!(
                    "{} => {}",
                    if i + 1 == n { "_".to_string() } else { i.to_string() },
                    indent(&a, 3).trim_start()
                )
            })
            .collect();
        let _ = writeln!(
            s,
            "let steps = case.draw(&gen::Int::new(1, 3))?;\nfor _ in 0..steps {{\n    let n = case.draw(&gen::Int::new(1, 2))?;\n    let mut acts: Vec<Pin<Box<dyn Future<Output = Result<(), ()>> + '_>>> = Vec::new();\n    for _ in 0..n {{\n        match case.draw(&gen::Variant({n}))? {{\n            {}\n        }}\n    }}\n    if let Some(rs) = w.run(w.concurrently(acts))? {{\n        for r in rs {{\n            case.action(r.unwrap_or(Err(())));\n        }}\n    }}\n}}\nw.settle()?;",
            arms.join("\n            ")
        );
        Ok(s)
    }
}

/// A column's type, intersected with the invariants' bounds on it (never widening existing
/// `@range` bounds).
fn bounded(col: &ColumnDef, t: &TableDef, bounds: &[(String, String, CmpOp, Expr)]) -> TypeRef {
    let mut ty = col.ty.clone();
    let is_int_col = matches!(&col.ty.ty, Type::Prim { name } if name.starts_with(['i', 'u']));
    for (table, c, op, expr) in bounds {
        if *table != t.name || *c != col.name {
            continue;
        }
        let Some(v) = const_num(expr) else { continue };
        let r = ty.range.get_or_insert(Range { lo: None, hi: None, inclusive: true });
        match op {
            CmpOp::Ge | CmpOp::Gt => {
                // Above an integer bound: the next integer. (Floats/decimals keep the bound
                // itself; a starting state on it is drawn again.)
                let (new_expr, new_v) = if *op == CmpOp::Gt && is_int_col {
                    if let Some(n) = const_int(expr).and_then(|n| n.checked_add(1)) {
                        (Expr::Lit { value: Lit::Int(n.to_string()), unit: None }, n as f64)
                    } else {
                        (Expr::Lit { value: Lit::Float((v + 1.0).to_string()), unit: None }, v + 1.0)
                    }
                } else {
                    (expr.clone(), v)
                };
                let tighter = r.lo.as_ref().and_then(const_num).is_none_or(|cur| new_v > cur);
                if tighter {
                    r.lo = Some(new_expr);
                }
            }
            CmpOp::Le | CmpOp::Lt => {
                let new_inc = *op == CmpOp::Le;
                let tighter = match r.hi.as_ref().and_then(const_num) {
                    None => true,
                    Some(cur) => v < cur || (v == cur && !new_inc && r.inclusive),
                };
                if tighter {
                    r.hi = Some(expr.clone());
                    r.inclusive = new_inc;
                }
            }
            _ => {}
        }
    }
    ty
}
