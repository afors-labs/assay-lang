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
    /// Where each function, struct, enum, union and trait is named, and how it is declared.
    pub vis: Vec<(Pos, Visibility)>,
    /// Functions with no visibility of their own: a trait's methods, and a trait implementation's.
    pub inherits: Vec<Pos>,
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
        in_trait_impl: false,
    };
    v.visit_file(&file);
    Ok(v.out)
}

struct Visitor<'a> {
    lines: Vec<&'a str>,
    out: Syntax,
    stmt_end: Vec<Pos>,
    block_end: Vec<Pos>,
    binding: Vec<Option<(String, Pos)>>,
    in_trait_impl: bool,
}

impl Visitor<'_> {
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
        attrs: &[syn::Attribute],
        sig: &syn::Signature,
        body: Option<&syn::Block>,
        span: proc_macro2::Span,
    ) {
        let name = self.pos(sig.ident.span().start());
        self.out.fns.push((name, sig.asyncness.is_some()));
        match vis {
            Some(v) => self.out.vis.push((name, visibility(v))),
            None => self.out.inherits.push(name),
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
        self.function(Some(&f.vis), &f.attrs, &f.sig, Some(&f.block), f.span());
        visit::visit_item_fn(self, f);
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        // `impl Trait for T { fn … }` takes its visibility from the trait and the type.
        let v = if self.in_trait_impl { None } else { Some(&f.vis) };
        self.function(v, &f.attrs, &f.sig, Some(&f.block), f.span());
        visit::visit_impl_item_fn(self, f);
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        let before = std::mem::replace(&mut self.in_trait_impl, i.trait_.is_some());
        visit::visit_item_impl(self, i);
        self.in_trait_impl = before;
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

    fn visit_item_trait(&mut self, i: &'ast syn::ItemTrait) {
        self.named(&i.ident, &i.vis);
        visit::visit_item_trait(self, i);
    }

    fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
        self.function(None, &f.attrs, &f.sig, f.default.as_ref(), f.span());
        visit::visit_trait_item_fn(self, f);
    }

    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        if Self::is_test(&m.attrs) {
            self.out.tests.push(self.range(m.span()));
        }
        visit::visit_item_mod(self, m);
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

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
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
}
