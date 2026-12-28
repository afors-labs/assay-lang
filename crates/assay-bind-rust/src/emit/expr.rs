//! Emitting statements, expressions, std functions, and patterns.

use super::*;

impl<'a> Em<'a> {
    /// The body as statements: `let`s, one `ensure` per conjunct, relational forms.
    pub(super) fn stmts(&mut self, e: &Expr, env: &mut Env) -> R<String> {
        Ok(match e {
            Expr::Let { name, value, body } => {
                let t = self.ty_of(value, env);
                let v = self.ex(value, env, None)?;
                if let Some(t) = t {
                    env.insert(name.clone(), t);
                }
                format!("let {} = {v};\n{}", local(name), self.stmts(body, env)?)
            }
            Expr::And { items } => {
                let mut s = String::new();
                for i in items {
                    s.push_str(&self.stmts(i, env)?);
                }
                s
            }
            Expr::Cmp { cmp, a, b, tolerant } => {
                let src = print::expr(e);
                let ta = self.ty_of(a, env).or_else(|| self.ty_of(b, env));
                let (ea, eb) = (self.ex(a, env, ta.as_ref())?, self.ex(b, env, ta.as_ref())?);
                let (ea, eb) = self.widen(a, b, ea, eb, env);
                let cond = self.cmp_code(*cmp, *tolerant, "__a", "__b", ta.as_ref());
                let extra = if *tolerant && is_prim(ta.as_ref(), "f64") { ", tol.explain(__a, __b)" } else { ", \"\"" };
                format!(
                    "{{\n    let (__a, __b) = ({ea}, {eb});\n    ensure({cond}, || format!(\"`{{}}`: {{:?}} vs {{:?}} {{}}\", {}, __a, __b{extra}))?;\n}}\n",
                    lit(&src)
                )
            }
            Expr::Is { value, pattern } => {
                let src = print::expr(e);
                let v = self.ex(value, env, None)?;
                let p = self.pat(pattern)?;
                format!(
                    "{{\n    let __v = {v};\n    ensure(matches!(&__v, {p}), || format!(\"`{{}}`: got {{:?}}\", {}, __v))?;\n}}\n",
                    lit(&src)
                )
            }
            Expr::Rel { rel, var, at, f } => {
                let path = at.path().ok_or("a relational form along something that isn't an input")?;
                let t = self.type_at(&path).ok_or("a relational form along something that isn't an input")?;
                let y = self.gen(&t, &path)?;
                let func = self.closure(var, &t, f, env)?;
                let which = match rel {
                    Rel::Increasing => "increasing",
                    Rel::Decreasing => "decreasing",
                    Rel::Convex => "convex",
                    Rel::Concave => "concave",
                };
                let at = self.ex(at, env, Some(&t))?;
                format!("{{\n    let __y = case.draw(&{y})?;\n    rel::{which}(&mut {func}, {at}, __y, &tol)?;\n}}\n")
            }
            Expr::Homogeneous { var, at, f } => {
                let mut keep = Vec::new();
                for a in at {
                    let path = a.path().ok_or("`homogeneous` over something that isn't an input")?;
                    let t = self.type_at(&path).ok_or("`homogeneous` over something that isn't an input")?;
                    let b = self.bounds(&t, &path);
                    keep.push(format!("({}, {}, {})", self.ex(a, env, Some(&t))?, f64_lit(b.lo), f64_lit(b.hi)));
                }
                let func = self.closure(var, &TypeRef::of(Type::Prim { name: "f64".into() }), f, env)?;
                format!(
                    "{{\n    let {v} = case.input({}, &gen::Scale::keeping(&[{}]))?;\n    rel::homogeneous(&mut {func}, {v}, &tol)?;\n}}\n",
                    lit(var),
                    keep.join(", "),
                    v = local(var)
                )
            }
            Expr::Then { .. } => return unsupported("`then` needs a stateful fixture"),
            Expr::Forall { var, coll, pred } if self.world => {
                let src = print::expr(e);
                let elem = match self.ty_of(coll, env).map(|t| t.ty) {
                    Some(Type::List { of } | Type::Set { of }) => Some(*of),
                    _ => None,
                };
                let by_val = elem.as_ref().is_some_and(Defs::by_value);
                let mut inner = env.clone();
                if let Some(t) = elem {
                    inner.insert(var.clone(), t);
                }
                let p = self.ex(pred, &inner, None)?;
                let v = local(var);
                let bind = if by_val { format!("&{v}") } else { v.clone() };
                format!(
                    "for {bind} in {}.iter() {{\n    ensure({p}, || format!(\"`{{}}` is false for {var} = {{:?}}\", {}, {v}))?;\n}}\n",
                    self.ex(coll, env, None)?,
                    lit(&src),
                )
            }
            _ => {
                let src = print::expr(e);
                format!("ensure({}, || {}.to_string())?;\n", self.ex(e, env, None)?, lit(&format!("`{src}` is false")))
            }
        })
    }

    /// `|x: f64| -> Result<f64, Stop> { Ok(f) }` with `x` of type `t`.
    fn closure(&mut self, var: &str, t: &TypeRef, f: &Expr, env: &Env) -> R<String> {
        let mut inner = env.clone();
        inner.insert(var.to_string(), t.clone());
        let body = self.ex(f, &inner, None)?;
        Ok(format!("|{}: f64| -> Result<f64, Stop> {{ Ok({body}) }}", local(var)))
    }

    /// Integers of two types compare as `i128` (§7.4: integers widen).
    fn widen(&self, a: &Expr, b: &Expr, ea: String, eb: String, env: &Env) -> (String, String) {
        let (ta, tb) = (self.ty_of(a, env), self.ty_of(b, env));
        match (ta.as_ref().map(|t| &t.ty), tb.as_ref().map(|t| &t.ty)) {
            (Some(Type::Prim { name: x }), Some(Type::Prim { name: y }))
                if x != y && is_int(ta.as_ref()) && is_int(tb.as_ref()) =>
            {
                (format!("({ea} as i128)"), format!("({eb} as i128)"))
            }
            _ => (ea, eb),
        }
    }

    fn cmp_code(&self, op: CmpOp, tolerant: bool, a: &str, b: &str, t: Option<&TypeRef>) -> String {
        if tolerant && is_prim(t, "f64") {
            let m = match op {
                CmpOp::Eq => "eq",
                CmpOp::Ne => "ne",
                CmpOp::Lt => "lt",
                CmpOp::Le => "le",
                CmpOp::Gt => "gt",
                CmpOp::Ge => "ge",
            };
            return format!("tol.{m}({a}, {b})");
        }
        if tolerant && is_prim(t, "decimal") {
            let close = format!("tol.dec_close({a}, {b})");
            return match op {
                CmpOp::Eq => close,
                CmpOp::Ne => format!("!{close}"),
                o => format!("({a} {} {b} || {close})", o.text()),
            };
        }
        format!("({a} {} {b})", op.text())
    }

    fn ty_of(&self, e: &Expr, env: &Env) -> Option<TypeRef> {
        let prim = |n: &str| Some(TypeRef::of(Type::Prim { name: n.into() }));
        if let Some(t) = self.world_ty_of(e) {
            return Some(t);
        }
        match e {
            Expr::Filter { coll, .. } => self.ty_of(coll, env),
            Expr::Lit { value, .. } => match value {
                Lit::Bool(_) => prim("bool"),
                Lit::Int(_) => prim("i64"),
                Lit::Float(_) => prim("f64"),
                Lit::Decimal(_) => prim("decimal"),
                Lit::Text(_) => prim("string"),
            },
            Expr::Var { name } => env.get(name).cloned(),
            Expr::Field { of, name } => self.field_type(&self.ty_of(of, env)?, name),
            Expr::Call { owner, name, unwrap, .. } => {
                let op = self.d.iface(owner)?.ops.iter().find(|o| o.name == *name)?;
                match (&op.ret.ty, unwrap) {
                    (Type::Result { ok, .. }, true) => Some((**ok).clone()),
                    _ => Some(op.ret.clone()),
                }
            }
            Expr::Std { name, args, .. } => match name.as_str() {
                "exp" | "log" | "sqrt" | "sin" | "cos" | "pow" => prim("f64"),
                "abs" | "max" | "min" => args
                    .iter()
                    .find_map(|a| match a {
                        Expr::Lit { .. } => None,
                        a => self.ty_of(a, env),
                    })
                    .or_else(|| args.first().and_then(|a| self.ty_of(a, env))),
                "count" | "len" => prim("i64"),
                "unchanged" => prim("bool"),
                "measure" => prim("f64"),
                "date" => prim("date"),
                "reverse" | "sort" => args.first().and_then(|a| self.ty_of(a, env)),
                "values" | "keys" => match args.first().and_then(|a| self.ty_of(a, env)).map(|t| t.ty) {
                    Some(Type::Map { key, value }) => {
                        Some(TypeRef::of(Type::List { of: if name == "keys" { key } else { value } }))
                    }
                    _ => None,
                },
                "sum" => match args.first().and_then(|a| self.ty_of(a, env)).map(|t| t.ty) {
                    Some(Type::List { of } | Type::Set { of }) => Some(*of),
                    _ => None,
                },
                _ => None,
            },
            Expr::Project { of, name } => match self.ty_of(of, env).map(|t| t.ty) {
                Some(Type::List { of }) => Some(TypeRef::of(Type::List { of: Box::new(self.field_type(&of, name)?) })),
                _ => None,
            },
            Expr::Arith { a, b, .. } => {
                let (ta, tb) = (self.ty_of(a, env), self.ty_of(b, env));
                if is_prim(ta.as_ref(), "f64") || is_prim(tb.as_ref(), "f64") {
                    prim("f64")
                } else {
                    ta.or(tb)
                }
            }
            Expr::Neg { x } => self.ty_of(x, env),
            Expr::Record { ty: Some(t), .. } => Some(TypeRef::of(Type::Named { name: t.clone() })),
            Expr::Update { of, .. } => self.ty_of(of, env),
            Expr::Variant { ty, .. } if ty != "Result" && ty != "Option" => {
                Some(TypeRef::of(Type::Named { name: ty.clone() }))
            }
            Expr::Slope { .. } => prim("f64"),
            Expr::Let { body, .. } => self.ty_of(body, env),
            Expr::Cmp { .. }
            | Expr::And { .. }
            | Expr::Or { .. }
            | Expr::Not { .. }
            | Expr::Implies { .. }
            | Expr::Is { .. }
            | Expr::In { .. } => prim("bool"),
            _ => None,
        }
    }

    /// A place (`o.strike`) for a variable or field chain.
    fn place(e: &Expr) -> Option<String> {
        match e {
            Expr::Var { name } => Some(local(name)),
            Expr::Field { of, name } => Some(format!("{}.{}", Self::place(of)?, ident(name))),
            _ => None,
        }
    }

    /// A call argument: by value for numbers and `bool`, else by reference.
    fn arg(&mut self, e: &Expr, env: &Env, want: &TypeRef) -> R<String> {
        if Defs::by_value(want) {
            return self.ex(e, env, Some(want));
        }
        match Self::place(e) {
            Some(p) => Ok(format!("&{p}")),
            None => Ok(format!("&{}", self.ex(e, env, Some(want))?)),
        }
    }

    /// An expression's value. `want` is the type the context expects, if known.
    pub(super) fn ex(&mut self, e: &Expr, env: &Env, want: Option<&TypeRef>) -> R<String> {
        if let Some(r) = self.world_ex(e, env) {
            return r;
        }
        Ok(match e {
            Expr::Filter { coll, row, pred } => {
                // `R.f where p` filters `R`'s rows, then projects (§7.2).
                let (rows, project) = match &**coll {
                    Expr::Project { of, name } => (&**of, Some(name)),
                    c => (c, None),
                };
                let elem = match self.ty_of(rows, env).map(|t| t.ty) {
                    Some(Type::List { of } | Type::Set { of }) => Some(*of),
                    _ => None,
                };
                let by_val = elem.as_ref().is_some_and(Defs::by_value);
                let mut inner = env.clone();
                if let Some(t) = elem {
                    inner.insert(row.clone(), t);
                }
                let p = self.ex(pred, &inner, None)?;
                let proj = project.map(|f| format!(".map(|__x| __x.{}.clone())", ident(f))).unwrap_or_default();
                let bind = if by_val { format!("&{}", local(row)) } else { local(row) };
                format!("{}.into_iter().filter(|{bind}| {p}){proj}.collect::<Vec<_>>()", self.ex(rows, env, None)?)
            }
            Expr::Lit { value, .. } => match value {
                Lit::Bool(b) => b.to_string(),
                Lit::Int(s) => {
                    let s = s.replace('_', "");
                    match want.map(|t| &t.ty) {
                        Some(Type::Prim { name }) if name == "f64" => float(&s),
                        Some(Type::Prim { name }) if ["i32", "i64", "u32", "u64"].contains(&name.as_str()) => {
                            format!("{s}_{name}")
                        }
                        _ => s,
                    }
                }
                Lit::Float(s) => float(s),
                Lit::Decimal(s) => format!("assay_runtime::Dec::parse({:?}).unwrap()", s.replace('_', "")),
                Lit::Text(s) => format!("String::from({s:?})"),
            },
            Expr::Var { .. } | Expr::Field { .. } => {
                let p = match (Self::place(e), e) {
                    (Some(p), _) => p,
                    (None, Expr::Field { of, name }) => format!("({}).{}", self.ex(of, env, None)?, ident(name)),
                    _ => unreachable!("a variable is a place"),
                };
                match self.ty_of(e, env) {
                    Some(t) if Defs::by_value(&t) => p,
                    _ => format!("{p}.clone()"),
                }
            }
            Expr::Item { name, kind } if *kind == ItemKind::Component => self.construct(name, &[], None)?,
            Expr::Variant { ty, name, args } => {
                let mut xs = Vec::new();
                for a in args {
                    xs.push(self.ex(a, env, None)?);
                }
                let head =
                    if ty == "Result" || ty == "Option" { name.clone() } else { format!("{}::{name}", short(ty)) };
                if xs.is_empty() && name != "Ok" && name != "Err" && name != "Some" {
                    head
                } else {
                    format!("{head}({})", xs.join(", "))
                }
            }
            Expr::Record { ty: Some(t), fields } => {
                let mut fs = Vec::new();
                for f in fields {
                    let ft = self.field_type(&TypeRef::of(Type::Named { name: t.clone() }), &f.name);
                    fs.push(format!("{}: {}", ident(&f.name), self.ex(&f.value, env, ft.as_ref())?));
                }
                format!("{} {{ {} }}", short(t), fs.join(", "))
            }
            Expr::Update { of, fields } => {
                let t = self.ty_of(of, env).ok_or("`with` on a value of unknown type")?;
                let Type::Named { name } = &t.ty else { return unsupported("`with` on something that isn't a record") };
                let mut fs = Vec::new();
                for f in fields {
                    let ft = self.field_type(&t, &f.name);
                    fs.push(format!("{}: {}", ident(&f.name), self.ex(&f.value, env, ft.as_ref())?));
                }
                format!("{} {{ {}, ..{} }}", short(name), fs.join(", "), self.ex(of, env, None)?)
            }
            Expr::Tuple { items } => {
                let mut xs = Vec::new();
                for i in items {
                    xs.push(self.ex(i, env, None)?);
                }
                if xs.len() == 1 {
                    format!("({},)", xs[0])
                } else {
                    format!("({})", xs.join(", "))
                }
            }
            Expr::List { items } => {
                let inner = match want.map(|t| &t.ty) {
                    Some(Type::List { of }) => Some((**of).clone()),
                    _ => None,
                };
                let mut xs = Vec::new();
                for i in items {
                    xs.push(self.ex(i, env, inner.as_ref())?);
                }
                format!("vec![{}]", xs.join(", "))
            }
            Expr::Call { on, owner, name, args, fallible, unwrap } => {
                let op = self
                    .d
                    .iface(owner)
                    .and_then(|i| i.ops.iter().find(|o| o.name == *name))
                    .ok_or_else(|| format!("unknown operation `{}.{name}`", short(owner)))?;
                if op.is_async && !self.world {
                    return unsupported(format!("`{name}` is async: needs a runtime fixture"));
                }
                let free = on.is_none() && self.d.iface(owner).is_some_and(|i| i.kind == IfaceKind::Sketch);
                let recv = match on.as_deref() {
                    _ if free => String::new(),
                    Some(Expr::Var { name }) => format!("{}.", local(name)),
                    Some(Expr::Item { name, .. }) => format!("({}).", self.construct(name, &[], None)?),
                    _ => {
                        return unsupported(format!("a call to `{name}` on something other than a binder or component"))
                    }
                };
                let mut xs = Vec::new();
                for (a, p) in args.iter().zip(&op.params) {
                    xs.push(self.arg(a, env, &p.ty)?);
                }
                let call = format!("{recv}{}({})", ident(name), xs.join(", "));
                let call = if op.is_async { format!("{call}.await") } else { call };
                let label = match on.as_deref() {
                    _ if free => name.clone(),
                    Some(Expr::Var { name: v }) => format!("{v}.{name}"),
                    _ => format!("{}.{name}", short(owner)),
                };
                if *fallible && *unwrap {
                    format!("used({}, {call})?", lit(&label))
                } else {
                    call
                }
            }
            Expr::Std { name, args, named } => self.std(name, args, named, env, want)?,
            Expr::Neg { x } => format!("(-{})", self.ex(x, env, want)?),
            Expr::Not { x } => format!("(!{})", self.ex(x, env, None)?),
            Expr::Arith { arith, a, b } => {
                let t = self.ty_of(e, env).or_else(|| want.cloned());
                let (ta, tb) = (self.ty_of(a, env), self.ty_of(b, env));
                let mut ea = self.ex(a, env, t.as_ref())?;
                let mut eb = self.ex(b, env, t.as_ref())?;
                if is_prim(t.as_ref(), "f64") {
                    if is_int(ta.as_ref()) {
                        ea = format!("({ea} as f64)");
                    }
                    if is_int(tb.as_ref()) {
                        eb = format!("({eb} as f64)");
                    }
                }
                match arith {
                    ArithOp::Pow if is_prim(t.as_ref(), "f64") => format!("({ea}).powf({eb})"),
                    ArithOp::Pow => format!("({ea}).pow(({eb}) as u32)"),
                    op => format!("({ea} {} {eb})", op.text()),
                }
            }
            Expr::Cmp { cmp, a, b, tolerant } => {
                let t = self.ty_of(a, env).or_else(|| self.ty_of(b, env));
                let (ea, eb) = (self.ex(a, env, t.as_ref())?, self.ex(b, env, t.as_ref())?);
                let (ea, eb) = self.widen(a, b, ea, eb, env);
                self.cmp_code(*cmp, *tolerant, &ea, &eb, t.as_ref())
            }
            Expr::And { items } | Expr::Or { items } => {
                let sep = if matches!(e, Expr::And { .. }) { " && " } else { " || " };
                let mut xs = Vec::new();
                for i in items {
                    xs.push(self.ex(i, env, None)?);
                }
                format!("({})", xs.join(sep))
            }
            Expr::Implies { a, b } => match a.as_ref() {
                Expr::Is { value, pattern } if pat_binds(pattern) => {
                    let v = self.ex(value, env, None)?;
                    let p = self.pat(pattern)?;
                    let mut inner = env.clone();
                    if let Some(t) = self.ty_of(value, env) {
                        self.bind_types(pattern, &t, &mut inner);
                    }
                    format!("(if let {p} = {v} {{ {} }} else {{ true }})", self.ex(b, &inner, None)?)
                }
                _ => format!("(!{} || {})", self.ex(a, env, None)?, self.ex(b, env, None)?),
            },
            Expr::Is { value, pattern } => {
                if pat_binds(pattern) {
                    return unsupported("a pattern that binds outside `=>`");
                }
                format!("matches!(&{}, {})", self.ex(value, env, None)?, self.pat(pattern)?)
            }
            Expr::In { value, coll } => {
                let v = self.ex(value, env, None)?;
                match coll.as_ref() {
                    Expr::Range { lo, hi, inclusive } => {
                        let t = self.ty_of(value, env);
                        let lo = match lo {
                            Some(l) => self.ex(l, env, t.as_ref())?,
                            None => String::new(),
                        };
                        let hi = match hi {
                            Some(h) => self.ex(h, env, t.as_ref())?,
                            None => String::new(),
                        };
                        let dots = if *inclusive && !hi.is_empty() { "..=" } else { ".." };
                        format!("({lo}{dots}{hi}).contains(&{v})")
                    }
                    other => format!("{}.contains(&{v})", self.ex(other, env, None)?),
                }
            }
            Expr::Let { name, value, body } => {
                let mut inner = env.clone();
                if let Some(t) = self.ty_of(value, env) {
                    inner.insert(name.clone(), t);
                }
                format!("{{ let {} = {}; {} }}", local(name), self.ex(value, env, None)?, self.ex(body, &inner, want)?)
            }
            Expr::Slope { var, at, f } => {
                let path = at.path().ok_or("`slope` along something that isn't an input")?;
                let t = self.type_at(&path).ok_or("`slope` along something that isn't an input")?;
                let b = self.bounds(&t, &path);
                let func = self.closure(var, &t, f, env)?;
                format!(
                    "rel::slope(&mut {func}, {}, {}, {})?",
                    self.ex(at, env, Some(&t))?,
                    f64_lit(b.lo),
                    f64_lit(b.hi)
                )
            }
            Expr::Forall { var, coll, pred } => {
                let elem = match self.ty_of(coll, env).map(|t| t.ty) {
                    Some(Type::List { of } | Type::Set { of }) => Some(*of),
                    _ => None,
                };
                let by_val = elem.as_ref().is_some_and(Defs::by_value);
                let mut inner = env.clone();
                if let Some(t) = elem {
                    inner.insert(var.clone(), t);
                }
                let bind = if by_val { format!("&{}", local(var)) } else { local(var) };
                format!("{}.iter().all(|{bind}| {})", self.ex(coll, env, None)?, self.ex(pred, &inner, None)?)
            }
            Expr::Project { of, name } => {
                format!("{}.iter().map(|__x| __x.{}.clone()).collect::<Vec<_>>()", self.ex(of, env, None)?, ident(name))
            }
            Expr::Rel { .. } | Expr::Homogeneous { .. } => {
                return unsupported("a relational form inside another expression")
            }
            Expr::Unknown { text } => return unsupported(format!("not lowered: `{text}`")),
            other => return unsupported(format!("`{}` isn't emitted yet", print::expr(other))),
        })
    }

    fn std(
        &mut self,
        name: &str,
        args: &[Expr],
        named: &[assay_ir::Named],
        env: &Env,
        want: Option<&TypeRef>,
    ) -> R<String> {
        if !named.is_empty() {
            return unsupported(format!("`{name}` with named arguments"));
        }
        // Collections and std constructors: typed by their argument, not by the context.
        match (name, args) {
            ("date", [Expr::Lit { value: Lit::Text(t), .. }]) => {
                return Ok(format!("assay_runtime::Date::parse({t:?}).expect(\"a date\")"))
            }
            ("measure", [Expr::Lit { value: Lit::Text(t), .. }]) => {
                return Ok(format!("assay_runtime::measure({t:?})?"))
            }
            ("values" | "keys", [m]) => {
                return Ok(format!("{}.{name}().cloned().collect::<Vec<_>>()", self.ex(m, env, None)?))
            }
            ("reverse", [x]) => {
                return Ok(format!("{{ let mut __v = {}; __v.reverse(); __v }}", self.ex(x, env, None)?))
            }
            ("sort", [x]) => {
                let elem = self.ty_of(x, env).and_then(|t| match t.ty {
                    Type::List { of } => Some(*of),
                    _ => None,
                });
                if is_prim(elem.as_ref(), "f64") {
                    return Ok(format!(
                        "{{ let mut __v = {}; __v.sort_by(f64::total_cmp); __v }}",
                        self.ex(x, env, None)?
                    ));
                }
                return Ok(format!("{{ let mut __v = {}; __v.sort(); __v }}", self.ex(x, env, None)?));
            }
            ("sum", [x]) => {
                let elem = self.ty_of(&Expr::Std { name: "sum".into(), args: args.to_vec(), named: Vec::new() }, env);
                let rt =
                    elem.as_ref().map(|t| self.d.rty(t)).transpose()?.ok_or("`sum` of a collection of unknown type")?;
                return Ok(format!("{}.iter().cloned().sum::<{rt}>()", self.ex(x, env, None)?));
            }
            _ => {}
        }
        let t = self
            .ty_of(&Expr::Std { name: name.into(), args: args.to_vec(), named: Vec::new() }, env)
            .or_else(|| want.cloned());
        let mut xs = Vec::new();
        for a in args {
            xs.push(self.ex(a, env, t.as_ref())?);
        }
        let float = is_prim(t.as_ref(), "f64");
        Ok(match (name, xs.as_slice()) {
            ("exp", [x]) => format!("({x}).exp()"),
            ("log", [x]) => format!("({x}).ln()"),
            ("sqrt", [x]) => format!("({x}).sqrt()"),
            ("sin", [x]) => format!("({x}).sin()"),
            ("cos", [x]) => format!("({x}).cos()"),
            ("abs", [x]) => format!("({x}).abs()"),
            ("pow", [x, y]) => format!("({x}).powf({y})"),
            ("max", [x, y]) if float => format!("({x}).max({y})"),
            ("min", [x, y]) if float => format!("({x}).min({y})"),
            ("max", [x, y]) => format!("std::cmp::max({x}, {y})"),
            ("min", [x, y]) => format!("std::cmp::min({x}, {y})"),
            ("len", [x]) | ("count", [x]) => format!("({x}.len() as i64)"),
            _ => return unsupported(format!("`{name}` isn't emitted yet")),
        })
    }

    /// The types of the names `p` binds, matched against a value of type `t`.
    pub(super) fn bind_types(&self, p: &Pat, t: &TypeRef, env: &mut Env) {
        match (p, &t.ty) {
            (Pat::Bind { name }, _) => {
                env.insert(name.clone(), t.clone());
            }
            (Pat::Variant { name, args, .. }, Type::Result { ok, err }) => {
                let inner = if name == "Ok" { ok } else { err };
                if let Some(a) = args.first() {
                    self.bind_types(a, inner, env);
                }
            }
            (Pat::Variant { args, .. }, Type::Option { of }) => {
                if let Some(a) = args.first() {
                    self.bind_types(a, of, env);
                }
            }
            (Pat::Variant { name, args, .. }, Type::Named { name: ty }) => {
                if let Some(TypeBody::Enum { variants }) = self.d.ty(ty).map(|d| &d.def) {
                    if let Some(v) = variants.iter().find(|v| v.name == *name) {
                        for (a, vt) in args.iter().zip(&v.values) {
                            self.bind_types(a, vt, env);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn pat(&mut self, p: &Pat) -> R<String> {
        Ok(match p {
            Pat::Wild => "_".into(),
            Pat::Bind { name } => local(name),
            Pat::Lit { value } => self.ex(value, &Env::new(), None)?,
            Pat::Variant { ty, name, args } => {
                let head =
                    if ty == "Result" || ty == "Option" { name.clone() } else { format!("{}::{name}", short(ty)) };
                let mut xs = Vec::new();
                for a in args {
                    xs.push(self.pat(a)?);
                }
                if xs.is_empty() && name != "Ok" && name != "Err" && name != "Some" {
                    head
                } else if xs.is_empty() {
                    format!("{head}(_)")
                } else {
                    format!("{head}({})", xs.join(", "))
                }
            }
        })
    }
}
