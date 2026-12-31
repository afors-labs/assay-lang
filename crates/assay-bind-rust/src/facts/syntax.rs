//! What the facts need from the syntax, which a SCIP index doesn't record: where `.await` is,
//! how long a temporary or a `let` lives, async bodies, and code that is only for tests.

use proc_macro2::{TokenStream, TokenTree};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use assay_facts::Visibility;

fn visibility(v: &syn::Visibility) -> Visibility {
    match v {
        syn::Visibility::Public(_) => Visibility::Public,
        syn::Visibility::Restricted(r) if r.path.is_ident("self") => Visibility::Private,
        syn::Visibility::Restricted(_) => Visibility::Crate,
        syn::Visibility::Inherited => Visibility::Private,
    }
}

/// A 0-based line, and a column in UTF-8 bytes, as SCIP counts them.
pub type Pos = (u32, u32);

#[derive(Debug, Default)]
pub struct Syntax {
    /// Every function's name, and whether it is `async`.
    pub fns: Vec<(Pos, bool)>,
    pub awaits: Vec<Pos>,
    /// Where each function, struct, enum, union, trait and type alias is named, and how it is declared.
    pub vis: Vec<(Pos, Visibility)>,
    /// Where each method is named, and what it belongs to. A trait's methods and a trait
    /// implementation's have no visibility of their own.
    pub owners: Vec<(Pos, Owner)>,
    /// Where each `mod` is named, and how it is declared.
    pub mods: Vec<(Pos, Visibility)>,
    /// Each `pub use` (any `use` with a visibility modifier).
    pub exports: Vec<Export>,
    /// Method calls that may take a lock or open a transaction; the index says which.
    pub calls: Vec<Call>,
    /// Async bodies: `async fn`, `async { … }`, `async ||`.
    pub executors: Vec<(Pos, Pos, &'static str)>,
    /// Closures that run off the executor: `spawn_blocking(|| …)`, `thread::spawn(|| …)`.
    pub offloads: Vec<(Pos, Pos)>,
    /// `#[cfg(test)]` modules and `#[test]` functions.
    pub tests: Vec<(Pos, Pos)>,
    /// Where a binding is given up: `drop(x)`, `x.commit()`, `x.rollback()`.
    pub ends: Vec<(String, Pos)>,
    /// Every call and macro, with the string literal it was given, for reading SQL.
    pub sql: Vec<SqlCall>,
    /// Where each [`SqlCall`] is, by its `at`.
    pub sql_at: std::collections::HashMap<Pos, usize>,
    /// The `macro_rules!` defined here whose body names a SQL client's macro or path, by name.
    pub wrappers: std::collections::HashSet<String>,
}

/// Whether a `macro_rules!` body names a SQL client: a client crate's path (`sqlx::…`), or a
/// `query*!` macro. Over-reading only makes an invocation coarse.
fn names_client(tokens: TokenStream) -> bool {
    const CRATES: &[&str] = &[
        "sqlx",
        "sqlx_core",
        "sqlx_macros",
        "sqlx_postgres",
        "sqlx_sqlite",
        "sqlx_mysql",
        "postgres",
        "tokio_postgres",
        "deadpool_postgres",
        "rusqlite",
        "diesel",
        "sea_orm",
    ];
    let toks: Vec<TokenTree> = tokens.into_iter().collect();
    toks.iter().enumerate().any(|(i, t)| match t {
        TokenTree::Group(g) => names_client(g.stream()),
        TokenTree::Ident(id) => {
            let n = id.to_string();
            let punct = |j: usize, c: char| matches!(toks.get(j), Some(TokenTree::Punct(p)) if p.as_char() == c);
            (CRATES.contains(&n.as_str()) && punct(i + 1, ':') && punct(i + 2, ':'))
                || (n.starts_with("query") && punct(i + 1, '!'))
        }
        _ => false,
    })
}

/// A call (`query("…")`, `conn.execute("…", p)`, `query!("…")`), as far as SQL goes.
#[derive(Debug, Clone, PartialEq)]
pub struct SqlCall {
    /// Where the callee is named, as the index has it.
    pub at: Pos,
    /// The argument that holds the SQL (the first; the second of `Statement::from_string`), when
    /// it is a string literal.
    pub literal: Option<String>,
    /// For a macro: the name as written (the last path segment), which a rename can make differ
    /// from the macro the index resolved.
    pub macro_name: Option<String>,
    /// For a method call: where each call of its receiver chain is named, the first call first
    /// (`query("…").bind(x).execute(&pool)`: `query` then `bind` for `execute`). Empty when the
    /// receiver isn't a call.
    pub chain: Vec<Pos>,
}

/// Which argument of a call holds its SQL.
fn sql_arg(name: &str) -> usize {
    match name {
        "from_string" | "from_sql_and_values" => 1,
        _ => 0,
    }
}

/// The text of a string literal argument: `"…"`, `&"…"`, `("…")`.
fn str_lit(e: &syn::Expr) -> Option<String> {
    match e {
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Str(s) => Some(s.value()),
            _ => None,
        },
        syn::Expr::Reference(r) => str_lit(&r.expr),
        syn::Expr::Paren(p) => str_lit(&p.expr),
        syn::Expr::Group(g) => str_lit(&g.expr),
        _ => None,
    }
}

/// The query of a `query!`-family macro: its first token must be one string literal (for
/// `query_as!`, the first token after the output type's `,`), and the only thing after it a `,`
/// or nothing. A `+` (sqlx joins literals that way), a `concat!`, a path or anything else is not
/// read.
fn macro_lit(m: &syn::Macro) -> Option<String> {
    let mut tokens = m.tokens.clone().into_iter();
    if m.path.segments.last().is_some_and(|l| matches!(l.ident.to_string().as_str(), "query_as" | "query_as_unchecked"))
    {
        // `query_as!(Out, "…", args)`: the output type, up to the first `,`, comes first.
        loop {
            match tokens.next()? {
                TokenTree::Punct(p) if p.as_char() == ',' => break,
                _ => {}
            }
        }
    }
    let sql = match tokens.next()? {
        TokenTree::Literal(l) => syn::parse_str::<syn::LitStr>(&l.to_string()).ok()?.value(),
        _ => return None,
    };
    match tokens.next() {
        None => Some(sql),
        Some(TokenTree::Punct(p)) if p.as_char() == ',' => Some(sql),
        _ => None,
    }
}

/// What a method belongs to. Each position is where a name is, which the index resolves to the
/// full symbol; `None` when the name isn't a plain path (`impl Tr for &T`, `impl Vec<T>`).
#[derive(Debug, Clone, PartialEq)]
pub enum Owner {
    /// A method of a trait: where the trait is named.
    Trait(Pos),
    /// A method of `impl Type { … }`.
    Inherent(Option<Pos>),
    /// A method of `impl Trait for Type { … }`.
    TraitImpl { ty: Option<Pos>, tr: Option<Pos> },
}

/// A `pub use`.
#[derive(Debug)]
pub struct Export {
    pub vis: Visibility,
    /// The inline `mod`s it is in (the file's own module isn't here).
    pub inline: Vec<String>,
    /// Where each name it brings in is, and whether the name is a module re-exported with `*`.
    pub names: Vec<(Pos, bool)>,
}

#[derive(Debug)]
pub struct Call {
    pub method: String,
    /// Where the method's name is.
    pub at: Pos,
    /// The end of the statement it is in: where a temporary it returns is dropped.
    pub stmt_end: Pos,
    /// `let x = …` around it, by name and where the name is.
    pub binding: Option<(String, Pos)>,
    /// The end of the block a `let` is in.
    pub block_end: Pos,
    /// A closure passed to it (`conn.transaction(|tx| …)`): its body.
    pub closure: Option<(Pos, Pos)>,
}

const CANDIDATES: &[&str] = &[
    "lock",
    "try_lock",
    "lock_owned",
    "try_lock_owned",
    "blocking_lock",
    "lock_arc",
    "try_lock_for",
    "try_lock_until",
    "read",
    "write",
    "try_read",
    "try_write",
    "read_owned",
    "write_owned",
    "try_read_owned",
    "try_write_owned",
    "blocking_read",
    "blocking_write",
    "upgradable_read",
    "read_arc",
    "write_arc",
    "begin",
    "transaction",
    "build_transaction",
    "begin_transaction",
    "start_transaction",
    "begin_with",
    "transaction_async",
];

const OFFLOADS: &[&str] = &["spawn_blocking", "block_in_place", "spawn", "scope", "spawn_scoped"];

pub fn read(text: &str) -> Result<Syntax, String> {
    let file = syn::parse_file(text).map_err(|e| e.to_string())?;
    let lines: Vec<&str> = text.lines().collect();
    let mut v = Visitor {
        lines,
        out: Syntax::default(),
        stmt_end: Vec::new(),
        block_end: Vec::new(),
        binding: Vec::new(),
        owner: None,
        inline: Vec::new(),
    };
    v.visit_file(&file);
    v.out.sql_at = v.out.sql.iter().enumerate().map(|(i, c)| (c.at, i)).collect();
    Ok(v.out)
}

struct Visitor<'a> {
    lines: Vec<&'a str>,
    out: Syntax,
    stmt_end: Vec<Pos>,
    block_end: Vec<Pos>,
    binding: Vec<Option<(String, Pos)>>,
    /// What the methods being visited belong to.
    owner: Option<Owner>,
    /// The inline `mod`s around the item being visited.
    inline: Vec<String>,
}

impl Visitor<'_> {
    /// Where each call of a receiver chain is named, the first first: `query` and `bind` of
    /// `query("…").bind(x).await?` (empty when the chain starts at something that isn't a call).
    fn chain_of(&self, e: &syn::Expr) -> Vec<Pos> {
        match e {
            syn::Expr::MethodCall(m) => {
                let mut c = self.chain_of(&m.receiver);
                c.push(self.pos(m.method.span().start()));
                c
            }
            syn::Expr::Call(c) => match &*c.func {
                syn::Expr::Path(p) => {
                    p.path.segments.last().map(|l| vec![self.pos(l.ident.span().start())]).unwrap_or_default()
                }
                _ => Vec::new(),
            },
            syn::Expr::Macro(m) => {
                m.mac.path.segments.last().map(|l| vec![self.pos(l.ident.span().start())]).unwrap_or_default()
            }
            syn::Expr::Await(a) => self.chain_of(&a.base),
            syn::Expr::Try(t) => self.chain_of(&t.expr),
            syn::Expr::Paren(p) => self.chain_of(&p.expr),
            syn::Expr::Reference(r) => self.chain_of(&r.expr),
            syn::Expr::Group(g) => self.chain_of(&g.expr),
            _ => Vec::new(),
        }
    }

    fn pos(&self, lc: proc_macro2::LineColumn) -> Pos {
        let line = lc.line.saturating_sub(1);
        let text = self.lines.get(line).copied().unwrap_or("");
        let byte = text.char_indices().nth(lc.column).map(|(b, _)| b).unwrap_or(text.len());
        (line as u32, byte as u32)
    }

    fn named(&mut self, ident: &syn::Ident, vis: &syn::Visibility) {
        let at = self.pos(ident.span().start());
        self.out.vis.push((at, visibility(vis)));
    }

    /// Where a type's own name is, for a plain path such as `Shop`, `Shop<T>` or `crate::shop::Shop`.
    fn last_ident(&self, t: &syn::Type) -> Option<Pos> {
        match t {
            syn::Type::Path(p) if p.qself.is_none() => p.path.segments.last().map(|s| self.pos(s.ident.span().start())),
            syn::Type::Group(g) => self.last_ident(&g.elem),
            syn::Type::Paren(g) => self.last_ident(&g.elem),
            _ => None,
        }
    }

    /// Where each name a `use` tree brings in is: the name itself (before any `as`), or for a
    /// glob the module before the `*`.
    fn use_names(&self, t: &syn::UseTree, last: Option<Pos>, out: &mut Vec<(Pos, bool)>) {
        match t {
            syn::UseTree::Path(p) => self.use_names(&p.tree, Some(self.pos(p.ident.span().start())), out),
            syn::UseTree::Name(n) => out.push((self.pos(n.ident.span().start()), false)),
            syn::UseTree::Rename(r) => out.push((self.pos(r.ident.span().start()), false)),
            syn::UseTree::Glob(_) => out.extend(last.map(|p| (p, true))),
            syn::UseTree::Group(g) => g.items.iter().for_each(|i| self.use_names(i, last, out)),
        }
    }

    fn range(&self, s: proc_macro2::Span) -> (Pos, Pos) {
        (self.pos(s.start()), self.pos(s.end()))
    }

    fn is_test(attrs: &[syn::Attribute]) -> bool {
        attrs.iter().any(|a| {
            let p = a.path();
            p.is_ident("test")
                || p.segments.last().is_some_and(|s| s.ident == "test")
                || (p.is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|i| i == "test"))
        })
    }

    fn function(
        &mut self,
        vis: Option<&syn::Visibility>,
        owner: Option<Owner>,
        attrs: &[syn::Attribute],
        sig: &syn::Signature,
        body: Option<&syn::Block>,
        span: proc_macro2::Span,
    ) {
        let name = self.pos(sig.ident.span().start());
        self.out.fns.push((name, sig.asyncness.is_some()));
        if let Some(v) = vis {
            self.out.vis.push((name, visibility(v)));
        }
        if let Some(o) = owner {
            self.out.owners.push((name, o));
        }
        if Self::is_test(attrs) {
            self.out.tests.push(self.range(span));
        }
        if let (Some(_), Some(b)) = (sig.asyncness, body) {
            let (s, e) = self.range(b.span());
            self.out.executors.push((s, e, "async fn"));
        }
    }

    /// `.await` in a macro's tokens (`select!`, `join!`), which syn leaves unparsed.
    fn awaits_in(&mut self, tokens: TokenStream) {
        let mut prev_dot = false;
        for t in tokens {
            match t {
                TokenTree::Punct(p) => prev_dot = p.as_char() == '.',
                TokenTree::Ident(i) => {
                    if prev_dot && i == "await" {
                        let p = self.pos(i.span().start());
                        self.out.awaits.push(p);
                    }
                    prev_dot = false;
                }
                TokenTree::Group(g) => {
                    self.awaits_in(g.stream());
                    prev_dot = false;
                }
                TokenTree::Literal(_) => prev_dot = false,
            }
        }
    }

    fn offload(&mut self, name: &str, args: &syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>) {
        if !OFFLOADS.contains(&name) {
            return;
        }
        for a in args {
            if let syn::Expr::Closure(c) = a {
                if c.asyncness.is_none() {
                    let r = self.range(c.body.span());
                    self.out.offloads.push(r);
                }
            }
        }
    }
}

fn single_ident(e: &syn::Expr) -> Option<String> {
    match e {
        syn::Expr::Path(p) if p.qself.is_none() => p.path.get_ident().map(|i| i.to_string()),
        _ => None,
    }
}

impl<'ast> Visit<'ast> for Visitor<'_> {
    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.function(Some(&f.vis), None, &f.attrs, &f.sig, Some(&f.block), f.span());
        // Items inside the body belong to no impl or trait.
        let outer = self.owner.take();
        visit::visit_item_fn(self, f);
        self.owner = outer;
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        // `impl Trait for T { fn … }` takes its visibility from the trait and the type.
        let owner = self.owner.clone();
        let v = if matches!(owner, Some(Owner::TraitImpl { .. })) { None } else { Some(&f.vis) };
        self.function(v, owner, &f.attrs, &f.sig, Some(&f.block), f.span());
        let outer = self.owner.take();
        visit::visit_impl_item_fn(self, f);
        self.owner = outer;
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        let ty = self.last_ident(&i.self_ty);
        let owner = match &i.trait_ {
            Some((_, path, _)) => {
                Owner::TraitImpl { ty, tr: path.segments.last().map(|s| self.pos(s.ident.span().start())) }
            }
            None => Owner::Inherent(ty),
        };
        let before = self.owner.replace(owner);
        visit::visit_item_impl(self, i);
        self.owner = before;
    }

    fn visit_item_struct(&mut self, i: &'ast syn::ItemStruct) {
        self.named(&i.ident, &i.vis);
        visit::visit_item_struct(self, i);
    }

    fn visit_item_enum(&mut self, i: &'ast syn::ItemEnum) {
        self.named(&i.ident, &i.vis);
        visit::visit_item_enum(self, i);
    }

    fn visit_item_union(&mut self, i: &'ast syn::ItemUnion) {
        self.named(&i.ident, &i.vis);
        visit::visit_item_union(self, i);
    }

    fn visit_item_type(&mut self, i: &'ast syn::ItemType) {
        self.named(&i.ident, &i.vis);
        visit::visit_item_type(self, i);
    }

    fn visit_item_trait_alias(&mut self, i: &'ast syn::ItemTraitAlias) {
        self.named(&i.ident, &i.vis);
        visit::visit_item_trait_alias(self, i);
    }

    fn visit_item_trait(&mut self, i: &'ast syn::ItemTrait) {
        self.named(&i.ident, &i.vis);
        let at = self.pos(i.ident.span().start());
        let before = self.owner.replace(Owner::Trait(at));
        visit::visit_item_trait(self, i);
        self.owner = before;
    }

    fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
        let owner = self.owner.clone();
        self.function(None, owner, &f.attrs, &f.sig, f.default.as_ref(), f.span());
        let outer = self.owner.take();
        visit::visit_trait_item_fn(self, f);
        self.owner = outer;
    }

    fn visit_item_use(&mut self, u: &'ast syn::ItemUse) {
        let vis = visibility(&u.vis);
        if vis != Visibility::Private {
            let mut names = Vec::new();
            self.use_names(&u.tree, None, &mut names);
            self.out.exports.push(Export { vis, inline: self.inline.clone(), names });
        }
        visit::visit_item_use(self, u);
    }

    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        if Self::is_test(&m.attrs) {
            self.out.tests.push(self.range(m.span()));
        }
        let at = self.pos(m.ident.span().start());
        self.out.mods.push((at, visibility(&m.vis)));
        if m.content.is_some() {
            self.inline.push(m.ident.to_string());
        }
        let outer = self.owner.take();
        visit::visit_item_mod(self, m);
        self.owner = outer;
        if m.content.is_some() {
            self.inline.pop();
        }
    }

    fn visit_block(&mut self, b: &'ast syn::Block) {
        let end = self.pos(b.brace_token.span.close().start());
        self.block_end.push(end);
        for s in &b.stmts {
            let send = self.pos(s.span().end());
            self.stmt_end.push(send);
            match s {
                syn::Stmt::Local(l) => {
                    let name = match &l.pat {
                        syn::Pat::Ident(i) => Some((i.ident.to_string(), self.pos(i.ident.span().start()))),
                        syn::Pat::Type(t) => match &*t.pat {
                            syn::Pat::Ident(i) => Some((i.ident.to_string(), self.pos(i.ident.span().start()))),
                            _ => None,
                        },
                        _ => None,
                    };
                    self.binding.push(name);
                    visit::visit_local(self, l);
                    self.binding.pop();
                }
                other => {
                    self.binding.push(None);
                    visit::visit_stmt(self, other);
                    self.binding.pop();
                }
            }
            self.stmt_end.pop();
        }
        self.block_end.pop();
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        let method = m.method.to_string();
        let at = self.pos(m.method.span().start());
        if CANDIDATES.contains(&method.as_str()) {
            let closure = m.args.iter().find_map(|a| match a {
                syn::Expr::Closure(c) => Some(self.range(c.body.span())),
                _ => None,
            });
            self.out.calls.push(Call {
                method: method.clone(),
                at,
                stmt_end: self.stmt_end.last().copied().unwrap_or(at),
                binding: self.binding.last().cloned().flatten(),
                block_end: self.block_end.last().copied().unwrap_or(at),
                closure,
            });
        }
        self.out.sql.push(SqlCall {
            at,
            literal: m.args.iter().nth(sql_arg(&method)).and_then(str_lit),
            macro_name: None,
            chain: self.chain_of(&m.receiver),
        });
        if matches!(method.as_str(), "commit" | "rollback") {
            if let Some(name) = single_ident(&m.receiver) {
                self.out.ends.push((name, at));
            }
        }
        self.offload(&method, &m.args);
        visit::visit_expr_method_call(self, m);
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func {
            if let Some(last) = p.path.segments.last() {
                let name = last.ident.to_string();
                self.out.sql.push(SqlCall {
                    at: self.pos(last.ident.span().start()),
                    literal: c.args.iter().nth(sql_arg(&name)).and_then(str_lit),
                    macro_name: None,
                    chain: Vec::new(),
                });
                if name == "drop" && c.args.len() == 1 {
                    if let Some(x) = single_ident(&c.args[0]) {
                        let at = self.pos(last.ident.span().start());
                        self.out.ends.push((x, at));
                    }
                }
                self.offload(&name, &c.args);
            }
        }
        visit::visit_expr_call(self, c);
    }

    fn visit_expr_await(&mut self, a: &'ast syn::ExprAwait) {
        let p = self.pos(a.await_token.span.start());
        self.out.awaits.push(p);
        visit::visit_expr_await(self, a);
    }

    fn visit_expr_async(&mut self, a: &'ast syn::ExprAsync) {
        let (s, e) = self.range(a.block.span());
        self.out.executors.push((s, e, "async block"));
        self.binding.push(None);
        visit::visit_expr_async(self, a);
        self.binding.pop();
    }

    fn visit_expr_closure(&mut self, c: &'ast syn::ExprClosure) {
        let (s, e) = self.range(c.body.span());
        if c.asyncness.is_some() {
            self.out.executors.push((s, e, "async closure"));
        }
        // A temporary in a closure lives until the closure's body ends at the latest.
        self.stmt_end.push(e);
        self.binding.push(None);
        visit::visit_expr_closure(self, c);
        self.binding.pop();
        self.stmt_end.pop();
    }

    fn visit_item_macro(&mut self, m: &'ast syn::ItemMacro) {
        if let (Some(id), true) = (&m.ident, m.mac.path.is_ident("macro_rules")) {
            if names_client(m.mac.tokens.clone()) {
                self.out.wrappers.insert(id.to_string());
            }
        }
        visit::visit_item_macro(self, m);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        if let Some(last) = m.path.segments.last() {
            self.out.sql.push(SqlCall {
                at: self.pos(last.ident.span().start()),
                literal: macro_lit(m),
                macro_name: Some(last.ident.to_string()),
                chain: Vec::new(),
            });
        }
        self.awaits_in(m.tokens.clone());
        visit::visit_macro(self, m);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_and_awaits() {
        let s = read(
            "async fn f(m: &M) {\n    let g = m.lock().unwrap();\n    other().await;\n    drop(g);\n    tokio::task::spawn_blocking(|| std::thread::sleep(d));\n}\n#[cfg(test)]\nmod tests { fn t() {} }\n",
        )
        .unwrap();
        assert_eq!(s.fns[0], ((0, 9), true));
        assert_eq!(s.awaits, vec![(2, 12)]);
        assert_eq!(s.calls.len(), 1);
        let c = &s.calls[0];
        assert_eq!((c.method.as_str(), c.at, c.binding.clone()), ("lock", (1, 14), Some(("g".to_string(), (1, 8)))));
        assert_eq!(c.block_end, (5, 0));
        assert_eq!(s.ends, vec![("g".to_string(), (3, 4))]);
        assert_eq!(s.executors.len(), 1);
        assert_eq!(s.offloads.len(), 1);
        assert_eq!(s.tests.len(), 1);
    }

    const FORMS: &str = "\
pub(super) fn a() {}
pub(in crate::x) fn b() {}
pub(self) fn c() {}
fn d() {}
pub fn e() {}
pub struct S;
trait T {
    fn m(&self);
}
impl T for S {
    fn m(&self) {}
}
impl S {
    pub fn p(&self) {}
    fn q(&self) {}
}
mod hidden;
pub(crate) mod shown {
    pub use super::hidden::inner as renamed;
}
pub use hidden::x as y;
pub use hidden::*;
pub(crate) use shown::{self, z};
use private::n;
";

    /// Where the first `name` on `line` (0-based) is.
    fn at(line: u32, name: &str) -> Pos {
        let text = FORMS.lines().nth(line as usize).unwrap();
        (line, text.find(name).unwrap() as u32)
    }

    /// Where the function `name` declared on `line` is.
    fn fn_at(line: u32, name: &str) -> Pos {
        let text = FORMS.lines().nth(line as usize).unwrap();
        (line, text.find(&format!("fn {name}")).unwrap() as u32 + 3)
    }

    #[test]
    fn declared_visibility_of_each_form() {
        let s = read(FORMS).unwrap();
        let vis = |p: Pos| s.vis.iter().find(|(q, _)| *q == p).map(|&(_, v)| v);
        assert_eq!(vis(fn_at(0, "a")), Some(Visibility::Crate), "pub(super)");
        assert_eq!(vis(fn_at(1, "b")), Some(Visibility::Crate), "pub(in path)");
        assert_eq!(vis(fn_at(2, "c")), Some(Visibility::Private), "pub(self)");
        assert_eq!(vis(fn_at(3, "d")), Some(Visibility::Private));
        assert_eq!(vis(fn_at(4, "e")), Some(Visibility::Public));
        assert_eq!(vis(at(5, "S")), Some(Visibility::Public));
        assert_eq!(vis(fn_at(13, "p")), Some(Visibility::Public), "inherent method");
        assert_eq!(vis(fn_at(14, "q")), Some(Visibility::Private), "inherent method");
        // A method of a trait, or of a trait implementation, has no visibility of its own.
        assert_eq!(vis(fn_at(7, "m")), None);
        assert_eq!(vis(fn_at(10, "m")), None);
    }

    #[test]
    fn methods_know_what_they_belong_to() {
        let s = read(FORMS).unwrap();
        let owner = |p: Pos| s.owners.iter().find(|(q, _)| *q == p).map(|(_, o)| o.clone());
        assert_eq!(owner(fn_at(7, "m")), Some(Owner::Trait(at(6, "T"))));
        assert_eq!(
            owner(fn_at(10, "m")),
            Some(Owner::TraitImpl { ty: Some((9, 11)), tr: Some((9, 5)) }),
            "impl T for S"
        );
        assert_eq!(owner(fn_at(13, "p")), Some(Owner::Inherent(Some((12, 5)))));
        assert_eq!(owner(fn_at(0, "a")), None, "a free function has no owner");
    }

    #[test]
    fn mods_and_re_exports_are_read() {
        let s = read(FORMS).unwrap();
        let mods: Vec<_> = s.mods.iter().map(|&(p, v)| (p.0, v)).collect();
        assert_eq!(mods, vec![(16, Visibility::Private), (17, Visibility::Crate)]);
        // Three `pub use`s with a modifier; the last plain `use` is no export.
        let e = &s.exports;
        assert_eq!(e.len(), 4, "{e:?}");
        assert_eq!(
            (e[0].vis, e[0].inline.clone(), e[0].names.clone()),
            (Visibility::Public, vec!["shown".to_string()], vec![(at(18, "inner"), false)])
        );
        assert_eq!((e[1].vis, e[1].names.clone()), (Visibility::Public, vec![(at(20, "x"), false)]));
        assert_eq!((e[2].vis, e[2].names.clone()), (Visibility::Public, vec![(at(21, "hidden"), true)]));
        assert_eq!((e[3].vis, e[3].names.len()), (Visibility::Crate, 2));
    }
}

#[cfg(test)]
mod macro_lit_tests {
    use super::macro_lit;

    fn lit(src: &str) -> Option<String> {
        let m: syn::Macro = syn::parse_str(src).unwrap();
        macro_lit(&m)
    }

    /// N2: only a macro whose query is one literal is read.
    #[test]
    fn n2_only_one_literal_is_a_query() {
        assert_eq!(lit("sqlx::query!(\"DELETE FROM t\")").as_deref(), Some("DELETE FROM t"));
        assert_eq!(
            lit("sqlx::query!(\"DELETE FROM t WHERE a = $1\", a)").as_deref(),
            Some("DELETE FROM t WHERE a = $1")
        );
        assert_eq!(lit("sqlx::query!(\"UPDATE t SET a = 1\" + \", b = 2\", x)"), None);
        assert_eq!(lit("sqlx::query!(concat!(\"a\", \"b\"))"), None);
        assert_eq!(lit("sqlx::query!(QUERY)"), None);
        assert_eq!(lit("sqlx::query!(1)"), None);
        assert_eq!(lit("sqlx::query!()"), None);
        // `query_as!` has the output type first; the query after it must still be one literal.
        assert_eq!(lit("sqlx::query_as!(Row, \"DELETE FROM t\", a)").as_deref(), Some("DELETE FROM t"));
        assert_eq!(lit("sqlx::query_as!(Row<A, B>, \"DELETE FROM t\")"), None);
        assert_eq!(lit("sqlx::query_as!(Row, \"a\" + \"b\")"), None);
        assert_eq!(lit("sqlx::query_as!(Row, SQL)"), None);
        assert_eq!(lit("sqlx::query_as!(Row)"), None);
    }
}
