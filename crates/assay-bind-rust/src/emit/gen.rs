//! Generators for types, refined inputs, `given` shapes/values, and components.

use super::*;

impl<'a> Em<'a> {
    pub(super) fn type_gen_fn(&mut self, t: &assay_ir::TypeDef) -> R<String> {
        let name = short(&t.name);
        let body = match &t.def {
            TypeBody::Record { fields, .. } => {
                let mut fs = Vec::new();
                for f in fields {
                    fs.push(format!("{}: {}.draw(s)?", ident(&f.name), self.gen(&f.ty, &[])?));
                }
                format!("Ok({name} {{ {} }})", fs.join(", "))
            }
            TypeBody::Enum { variants } => {
                if variants.is_empty() {
                    return unsupported(format!("enum `{name}` has no variants"));
                }
                let mut arms = Vec::new();
                for (i, v) in variants.iter().enumerate() {
                    let pat = if i + 1 == variants.len() { "_".to_string() } else { i.to_string() };
                    let val = if !v.fields.is_empty() {
                        let mut fs = Vec::new();
                        for f in &v.fields {
                            fs.push(format!("{}: {}.draw(s)?", ident(&f.name), self.gen(&f.ty, &[])?));
                        }
                        format!("{name}::{} {{ {} }}", v.name, fs.join(", "))
                    } else if !v.values.is_empty() {
                        let mut vs = Vec::new();
                        for t in &v.values {
                            vs.push(format!("{}.draw(s)?", self.gen(t, &[])?));
                        }
                        format!("{name}::{}({})", v.name, vs.join(", "))
                    } else {
                        format!("{name}::{}", v.name)
                    };
                    arms.push(format!("        {pat} => {val},"));
                }
                format!("Ok(match gen::Variant({}).draw(s)? {{\n{}\n    }})", variants.len(), arms.join("\n"))
            }
            TypeBody::Opaque => return unsupported("opaque type"),
        };
        Ok(format!("fn gen_{}(s: &mut Source) -> Result<{name}, Overrun> {{\n    {body}\n}}\n\n", snake(name)))
    }

    pub(super) fn refines(&self, path: &[String]) -> Vec<(usize, &'a Refine)> {
        if path.is_empty() {
            return Vec::new();
        }
        self.check.map(|c| c.refine.iter().enumerate().filter(|(_, r)| r.path == path).collect()).unwrap_or_default()
    }

    pub(super) fn fix(&self, path: &[String]) -> Option<&'a Fix> {
        self.check?.fixed.iter().find(|f| match f {
            Fix::Value { path: p, .. } | Fix::Shape { path: p, .. } => p == path,
        })
    }

    /// Whether a refinement or fix applies strictly below `path`.
    fn touched_below(&self, path: &[String]) -> bool {
        let Some(c) = self.check else { return false };
        let below = |p: &[String]| p.len() > path.len() && p.starts_with(path);
        c.refine.iter().any(|r| below(&r.path))
            || c.fixed.iter().any(|f| match f {
                Fix::Value { path: p, .. } | Fix::Shape { path: p, .. } => below(p),
            })
    }

    fn base_float_bounds(&self, t: &TypeRef) -> Bounds {
        let mut b = Bounds { lo: f64::NEG_INFINITY, lo_open: false, hi: f64::INFINITY, hi_open: false };
        if let Some(r) = &t.range {
            if let Some(lo) = r.lo.as_ref().and_then(const_num) {
                b.lo = lo;
            }
            if let Some(hi) = r.hi.as_ref().and_then(const_num) {
                b.hi = hi;
                b.hi_open = !r.inclusive;
            }
        }
        b
    }

    pub(super) fn bounds(&self, t: &TypeRef, path: &[String]) -> Bounds {
        let mut b = self.base_float_bounds(t);
        for (_, r) in self.refines(path) {
            let Some(v) = const_num(&r.value) else { continue };
            apply_float_refine(&mut b, r.op, v);
        }
        b
    }

    /// The type at `path` under a binder.
    pub(super) fn type_at(&self, path: &[String]) -> Option<TypeRef> {
        let c = self.check?;
        let root = c.binders.iter().find_map(|b| match b {
            Binder::Gen { name, ty } if *name == path[0] => Some(ty.clone()),
            _ => None,
        })?;
        let mut t = root;
        for seg in &path[1..] {
            t = self.field_type(&t, seg)?;
        }
        Some(t)
    }

    pub(super) fn field_type(&self, t: &TypeRef, field: &str) -> Option<TypeRef> {
        if let Some(f) = self.world_field_type(t, field) {
            return Some(f);
        }
        match &t.ty {
            Type::Named { name } => match &self.d.ty(name)?.def {
                TypeBody::Record { fields, .. } => fields.iter().find(|f| f.name == field).map(|f| f.ty.clone()),
                _ => None,
            },
            _ => None,
        }
    }

    /// A generator expression for a value of type `t` at `path` (empty: no refinements).
    pub(super) fn gen(&mut self, t: &TypeRef, path: &[String]) -> R<String> {
        self.gen_with(t, path, false)
    }

    /// Like [`gen`], with `crowded` drawing ids from a pool of three and integers mostly near
    /// their origin (for concurrent calls that should contend on the same keys/quantities).
    pub(super) fn gen_with(&mut self, t: &TypeRef, path: &[String], crowded: bool) -> R<String> {
        if !path.is_empty() {
            match self.fix(path) {
                Some(Fix::Value { value, .. }) => {
                    let v = self.ex(value, &Env::new(), Some(t))?;
                    return Ok(format!("gen::Just({v})"));
                }
                Some(Fix::Shape { pattern, .. }) => return self.shape_gen(pattern, t),
                None => {}
            }
        }
        Ok(match &t.ty {
            Type::Prim { name } => match name.as_str() {
                "f64" => {
                    let base = self.base_float_bounds(t);
                    if base.is_empty() {
                        return unsupported(format!("empty float range {}..{}", base.lo, base.hi));
                    }
                    let mut b = base;
                    let mut used = Vec::new();
                    for (idx, r) in self.refines(path) {
                        if let Some(v) = const_num(&r.value) {
                            if apply_float_refine(&mut b, r.op, v) {
                                used.push(idx);
                            }
                        }
                    }
                    // If refinements contradict each other or the type's range, draw from the
                    // type's own range and let `assume(...)` reject the contradictory cases.
                    let chosen = if b.is_empty() {
                        base
                    } else {
                        self.mark_consumed(&used);
                        b
                    };
                    format!(
                        "gen::Float::range({}, {}, {}, {})",
                        f64_lit(chosen.lo),
                        chosen.lo_open,
                        f64_lit(chosen.hi),
                        chosen.hi_open
                    )
                }
                "i32" | "i64" | "u32" | "u64" => {
                    let (tlo, thi): (i128, i128) = match name.as_str() {
                        "i32" => (i32::MIN as i128, i32::MAX as i128),
                        "i64" => (i64::MIN as i128, i64::MAX as i128),
                        "u32" => (0, u32::MAX as i128),
                        _ => (0, u64::MAX as i128),
                    };
                    let mut base_lo = tlo;
                    let mut base_hi = thi;
                    if let Some(r) = &t.range {
                        if let Some(lo) = r.lo.as_ref().and_then(|e| int_bound(e, true, false)) {
                            base_lo = base_lo.max(lo);
                        }
                        if let Some(hi) = r.hi.as_ref().and_then(|e| int_bound(e, false, !r.inclusive)) {
                            base_hi = base_hi.min(hi);
                        }
                    }
                    if base_lo > base_hi {
                        return unsupported(format!("empty integer range {base_lo}..={base_hi}"));
                    }
                    let mut lo = base_lo;
                    let mut hi = base_hi;
                    let mut used = Vec::new();
                    let mut overflowed = false;
                    for (idx, r) in self.refines(path) {
                        match r.op {
                            CmpOp::Gt | CmpOp::Ge => match int_bound(&r.value, true, r.op == CmpOp::Gt) {
                                Some(v) => {
                                    lo = lo.max(v);
                                    used.push(idx);
                                }
                                None if const_int(&r.value).is_some() => overflowed = true,
                                None => {}
                            },
                            CmpOp::Lt | CmpOp::Le => match int_bound(&r.value, false, r.op == CmpOp::Lt) {
                                Some(v) => {
                                    hi = hi.min(v);
                                    used.push(idx);
                                }
                                None if const_int(&r.value).is_some() => overflowed = true,
                                None => {}
                            },
                            _ => {}
                        }
                    }
                    let (lo, hi) = if overflowed || lo > hi {
                        (base_lo, base_hi)
                    } else {
                        self.mark_consumed(&used);
                        (lo, hi)
                    };
                    let tail = if crowded { ".crowded()" } else { "" };
                    format!("gen::Int::new({lo}, {hi}){tail}.map(|v| v as {name})")
                }
                "bool" => "gen::Bool".into(),
                "string" => "gen::Text::default()".into(),
                "bytes" => "gen::list(gen::Int::new(0, 255).map(|v| v as u8), 0, 8)".into(),
                "id" => {
                    if crowded {
                        "gen::Id { pool: 3 }".into()
                    } else {
                        "gen::Id::default()".into()
                    }
                }
                "date" => "gen::Date::default()".into(),
                "decimal" => self.decimal_gen(t, path)?,
                other => return unsupported(format!("no generator for `{other}` yet")),
            },
            Type::Named { name } => {
                let n = short(name);
                match self.d.ty(name).map(|d| &d.def) {
                    Some(TypeBody::Record { fields, .. }) if !path.is_empty() && self.touched_below(path) => {
                        let mut fs = Vec::new();
                        for f in fields {
                            let mut p = path.to_vec();
                            p.push(f.name.clone());
                            fs.push(format!("{}: {}.draw(s)?", ident(&f.name), self.gen(&f.ty, &p)?));
                        }
                        format!("gen::from_fn(|s: &mut Source| Ok({n} {{ {} }}))", fs.join(", "))
                    }
                    Some(TypeBody::Record { .. } | TypeBody::Enum { .. }) => format!("gen::from_fn(gen_{})", snake(n)),
                    _ => return unsupported(format!("no generator for `{n}`")),
                }
            }
            Type::List { of } => format!("gen::list({}, 0, 8)", self.gen(of, &[])?),
            Type::Set { of } => format!(
                "gen::list({}, 0, 8).map(|v| v.into_iter().collect::<std::collections::BTreeSet<_>>())",
                self.gen(of, &[])?
            ),
            Type::Map { key, value } => format!(
                "gen::list(gen::from_fn(|s: &mut Source| Ok(({}.draw(s)?, {}.draw(s)?))), 0, 8).map(|v| v.into_iter().collect::<std::collections::BTreeMap<_, _>>())",
                self.gen(key, &[])?,
                self.gen(value, &[])?
            ),
            Type::Option { of } => format!("gen::Opt({})", self.gen(of, &[])?),
            Type::Tuple { items } => {
                let mut xs = Vec::new();
                for i in items {
                    xs.push(format!("{}.draw(s)?", self.gen(i, &[])?));
                }
                if xs.len() == 1 {
                    format!("gen::from_fn(|s: &mut Source| Ok(({},)))", xs[0])
                } else {
                    format!("gen::from_fn(|s: &mut Source| Ok(({})))", xs.join(", "))
                }
            }
            _ => return unsupported(format!("no generator for `{}`", print::type_ref(t))),
        })
    }

    /// Exact decimal generator: preserves exact literal text without `f64` round-trip, narrows
    /// with `refines`, and guards against contradictory bounds. Strict (`<`/`>`) refines still
    /// narrow the generator but stay unconsumed so `assume(...)` filters exact boundary hits.
    fn decimal_gen(&mut self, t: &TypeRef, path: &[String]) -> R<String> {
        let mut base_lo: Option<(String, (i128, u32))> =
            t.range.as_ref().and_then(|r| r.lo.as_ref()).and_then(parse_dec_expr);
        let mut base_hi: Option<(String, (i128, u32))> =
            t.range.as_ref().and_then(|r| r.hi.as_ref()).and_then(parse_dec_expr);
        if let (Some((_, a)), Some((_, b))) = (&base_lo, &base_hi) {
            if dec_cmp(*a, *b) == std::cmp::Ordering::Greater {
                return unsupported("empty decimal range");
            }
        }
        let mut lo = base_lo.clone();
        let mut hi = base_hi.clone();
        let mut used = Vec::new();
        for (idx, r) in self.refines(path) {
            let Some((txt, val)) = parse_dec_expr(&r.value) else { continue };
            match r.op {
                CmpOp::Ge | CmpOp::Gt => {
                    if lo.as_ref().is_none_or(|(_, cur)| dec_cmp(val, *cur) == std::cmp::Ordering::Greater) {
                        lo = Some((txt, val));
                    }
                    // `gen::Decimal::new` is inclusive: only `>=` is fully enforced by the generator.
                    if r.op == CmpOp::Ge {
                        used.push(idx);
                    }
                }
                CmpOp::Le | CmpOp::Lt => {
                    if hi.as_ref().is_none_or(|(_, cur)| dec_cmp(val, *cur) == std::cmp::Ordering::Less) {
                        hi = Some((txt, val));
                    }
                    if r.op == CmpOp::Le {
                        used.push(idx);
                    }
                }
                _ => {}
            }
        }
        let empty =
            matches!((&lo, &hi), (Some((_, a)), Some((_, b))) if dec_cmp(*a, *b) == std::cmp::Ordering::Greater);
        if empty {
            lo = base_lo.take();
            hi = base_hi.take();
        } else {
            self.mark_consumed(&used);
        }
        let fmt_bound = |b: Option<(String, (i128, u32))>| match b {
            Some((s, _)) => format!("assay_runtime::Dec::parse({s:?})"),
            None => "None".into(),
        };
        Ok(format!("gen::Decimal::new({}, {}, 2)", fmt_bound(lo), fmt_bound(hi)))
    }

    fn mark_consumed(&mut self, indices: &[usize]) {
        for &idx in indices {
            if !self.consumed_refines.contains(&idx) {
                self.consumed_refines.push(idx);
            }
        }
    }

    /// A generator of values of type `t` that match `p` (`given f is Ids(ids)`): the pattern's
    /// variants are fixed, and what it binds or leaves open is generated.
    fn shape_gen(&mut self, p: &Pat, t: &TypeRef) -> R<String> {
        Ok(match (p, &t.ty) {
            (Pat::Wild | Pat::Bind { .. }, _) => self.gen(t, &[])?,
            (Pat::Lit { value }, _) => format!("gen::Just({})", self.ex(value, &Env::new(), Some(t))?),
            (Pat::Variant { name, args, .. }, Type::Option { of }) => match (name.as_str(), args.first()) {
                ("Some", Some(a)) => format!("{}.map(Some)", self.shape_gen(a, of)?),
                ("Some", None) => format!("{}.map(Some)", self.gen(of, &[])?),
                _ => format!("gen::Just(None::<{}>)", self.d.rty(of)?),
            },
            (Pat::Variant { name, args, .. }, Type::Result { ok, err }) => {
                let inner = if name == "Ok" { ok } else { err };
                let g = match args.first() {
                    Some(a) => self.shape_gen(a, inner)?,
                    None => self.gen(inner, &[])?,
                };
                format!("{g}.map({name})")
            }
            (Pat::Variant { name, args, .. }, Type::Named { name: ty }) => {
                let Some(TypeBody::Enum { variants }) = self.d.ty(ty).map(|d| &d.def) else {
                    return unsupported(format!("`given … is {name}(…)` on `{}`, which isn't an enum", short(ty)));
                };
                let v = variants
                    .iter()
                    .find(|v| v.name == *name)
                    .ok_or_else(|| format!("`{name}` isn't a variant of `{}`", short(ty)))?;
                if !v.fields.is_empty() {
                    return unsupported("`given … is` on a variant with named fields");
                }
                let n = short(ty);
                if v.values.is_empty() {
                    format!("gen::Just({n}::{name})")
                } else {
                    let mut xs = Vec::new();
                    for (i, vt) in v.values.iter().enumerate() {
                        let g = match args.get(i) {
                            Some(a) => self.shape_gen(a, vt)?,
                            None => self.gen(vt, &[])?,
                        };
                        xs.push(format!("{g}.draw(s)?"));
                    }
                    format!("gen::from_fn(|s: &mut Source| Ok({n}::{name}({})))", xs.join(", "))
                }
            }
            _ => return unsupported(format!("`given … is` on `{}`", print::type_ref(t))),
        })
    }

    /// `let` statements binding what each `given … is Pattern` on a generated input names, so
    /// the property can use them wherever it's written (§8.4).
    pub(super) fn given_bindings(&mut self, c: &Check, env: &mut Env) -> R<String> {
        let mut out = String::new();
        for f in &c.fixed {
            let Fix::Shape { path, pattern } = f else { continue };
            if !pat_binds(pattern)
                || !c.binders.iter().any(|b| matches!(b, Binder::Gen { name, .. } if *name == path[0]))
            {
                continue;
            }
            let t = self
                .type_at(path)
                .ok_or_else(|| format!("`given {} is …` on something that isn't an input", path.join(".")))?;
            let mut value = local(&path[0]);
            for seg in &path[1..] {
                let _ = write!(value, ".{}", ident(seg));
            }
            let p = self.pat(pattern)?;
            if matches!(pattern, Pat::Bind { .. }) {
                let _ = writeln!(out, "let {p} = {value}.clone();");
            } else {
                let _ = writeln!(
                    out,
                    "let {p} = {value}.clone() else {{ unreachable!(\"`{}` is generated to match\") }};",
                    path.join(".")
                );
            }
            self.bind_types(pattern, &t, env);
        }
        Ok(out)
    }

    /// Statements drawing a component that provides `iface`, as `Box<dyn Iface>`.
    pub(super) fn draw_impl(&mut self, name: &str, iface: &str, components: &[String]) -> R<String> {
        if components.is_empty() {
            return unsupported(format!("no component provides `{}`", short(iface)));
        }
        let mut arms = Vec::new();
        for (i, comp) in components.iter().enumerate() {
            let pat = if i + 1 == components.len() { "_".to_string() } else { i.to_string() };
            let ctor = self.construct(comp, &[], None)?;
            arms.push(format!(
                "    {pat} => {{\n        let __v = {ctor};\n        case.note({}, &__v);\n        Box::new(__v)\n    }}",
                lit(name)
            ));
        }
        Ok(format!(
            "let {}: Box<dyn {}> = match case.draw(&gen::Variant({}))? {{\n{}\n}};\n",
            local(name),
            short(iface),
            components.len(),
            arms.join("\n")
        ))
    }

    /// A component value: parameters from `at`, `seed` from `seed` if given, the rest drawn.
    pub(super) fn construct(&mut self, comp: &str, at: &[assay_ir::Named], seed: Option<&str>) -> R<String> {
        let fs: Vec<String> =
            self.params_of(comp, at, seed)?.into_iter().map(|(_, f, v)| format!("{f}: {v}")).collect();
        if fs.is_empty() {
            return Ok(format!("{} {{}}", short(comp)));
        }
        Ok(format!("{} {{ {} }}", short(comp), fs.join(", ")))
    }

    /// A component's parameters, as `(raw_name, rust_field_ident, value_expr)`.
    pub(super) fn params_of(
        &mut self,
        comp: &str,
        at: &[assay_ir::Named],
        seed: Option<&str>,
    ) -> R<Vec<(String, String, String)>> {
        let def = self.d.iface(comp).ok_or_else(|| format!("unknown component `{}`", short(comp)))?;
        let mut fs = Vec::new();
        for p in &def.params {
            let v = if let Some(a) = at.iter().find(|a| a.name == p.name) {
                self.ex(&a.value, &Env::new(), Some(&p.ty))?
            } else if let (Some(s), "seed") = (seed, p.name.as_str()) {
                s.to_string()
            } else {
                format!("case.draw(&{})?", self.gen(&p.ty, &[])?)
            };
            fs.push((p.name.clone(), ident(&p.name), v));
        }
        Ok(fs)
    }
}

fn apply_float_refine(b: &mut Bounds, op: CmpOp, v: f64) -> bool {
    match op {
        CmpOp::Gt | CmpOp::Ge => {
            let open = op == CmpOp::Gt;
            if v > b.lo || (v == b.lo && open) {
                b.lo = v;
                b.lo_open = open;
            }
            true
        }
        CmpOp::Lt | CmpOp::Le => {
            let open = op == CmpOp::Lt;
            if v < b.hi || (v == b.hi && open) {
                b.hi = v;
                b.hi_open = open;
            }
            true
        }
        _ => false,
    }
}

fn int_bound(e: &Expr, is_lo: bool, open: bool) -> Option<i128> {
    if let Some(n) = const_int(e) {
        return if is_lo {
            if open {
                n.checked_add(1)
            } else {
                Some(n)
            }
        } else if open {
            n.checked_sub(1)
        } else {
            Some(n)
        };
    }
    let v = const_num(e)?;
    if !v.is_finite() {
        return None;
    }
    if is_lo {
        let l = v.ceil() as i128;
        Some(if open && v.fract() == 0.0 { l.saturating_add(1) } else { l })
    } else {
        let h = v.floor() as i128;
        Some(if open && v.fract() == 0.0 { h.saturating_sub(1) } else { h })
    }
}

fn parse_dec_expr(e: &Expr) -> Option<(String, (i128, u32))> {
    let txt = const_dec(e)?;
    let parsed = parse_dec_exact(&txt)?;
    Some((txt, parsed))
}
