//! The Assay language server: a thin LSP layer over `assay-ide`.

use assay_check::diagnostics::Severity;
use assay_check::line_index::Pos;
use assay_check::project::{Key, MANIFEST};
use assay_check::views;
use assay_check::{Analysis, FileId, Project, Workspace};
use assay_graph::contract_map::{contract_map, svg, Anchor, CKind, STYLE};
use assay_graph::flow;
use assay_graph::graph::{machine, machine_table, Mark};
use assay_graph::render;
use assay_graph::system_map::{has_system_map, system_map};
use assay_ide::completion::{complete, CKind as CompKind};
use assay_ide::hover::{definition, hover};
use assay_ide::refs::{prepare_rename, references, rename};
use assay_ide::semantic::{semantic_tokens, MODIFIERS, TYPES};
use assay_ide::symbols::{document_symbols, Symbol, SymbolKind as SK};
use assay_syntax::ast::{IfaceKind, ItemKind, Member};
use assay_syntax::Span;
use lsp_server::{Connection, Message, Notification, Request, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidChangeWatchedFiles, DidCloseTextDocument, DidOpenTextDocument, DidSaveTextDocument,
    Notification as _, PublishDiagnostics, ShowMessage,
};
use lsp_types::request::{
    CodeActionRequest, Completion, DocumentSymbolRequest, Formatting, GotoDeclaration, GotoDefinition, HoverRequest,
    PrepareRenameRequest, References, Rename, Request as _, SemanticTokensFullRequest,
};
use lsp_types::*;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::error::Error;
use std::path::{Path, PathBuf};

type R<T> = Result<T, Box<dyn Error + Sync + Send>>;

/// A custom request: `{ textDocument: { uri }, system?, flow?, position? }` → the contract map of
/// the file's package, or null when the file isn't known. With `system`, the map of its whole
/// project, if there's one to draw. With `flow`, the flow of that id, or of what `position` is
/// about when it's empty or gone.
const CONTRACT_MAP: &str = "assay/contractMap";

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContractMapParams {
    text_document: TextDocumentIdentifier,
    #[serde(default)]
    system: bool,
    flow: Option<String>,
    position: Option<Position>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ContractMapResponse {
    package: String,
    system: bool,
    has_system: bool,
    flow: Option<String>,
    flows: Vec<FlowSummary>,
    files: Vec<Url>,
    svg: String,
    style: &'static str,
    syntax_errors: usize,
    findings: Vec<String>,
    finding_items: Vec<FindingItem>,
    nodes: Vec<NodeItem>,
    promises: Vec<PromiseItem>,
    tables: BTreeMap<String, PromiseTableItem>,
    notes: Vec<LocationRef>,
    flow_grid: Option<GridTable>,
    flow_gaps: Vec<GapItem>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FlowSummary {
    id: String,
    title: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LocationRef {
    uri: Option<Url>,
    range: Range,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MachineSvg {
    title: String,
    svg: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RowItem {
    id: String,
    uri: Option<Url>,
    range: Range,
    also: Vec<LocationRef>,
    machines: Vec<MachineSvg>,
    bad: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NodeItem {
    id: String,
    label: String,
    inside: Option<String>,
    uri: Option<Url>,
    range: Range,
    rows: Vec<RowItem>,
    package: Option<String>,
    files: Vec<Url>,
    forms: Vec<FormTable>,
    bad: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PromiseItem {
    name: String,
    says: String,
    group: String,
    under: Option<String>,
    tol: Option<String>,
    bad: bool,
    anchors: Vec<Anchor>,
    binds: Vec<String>,
    uri: Option<Url>,
    range: Range,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProviderRef {
    id: String,
    label: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PromiseTableItem {
    title: String,
    providers: Vec<ProviderRef>,
    rows: Vec<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FindingItem {
    text: String,
    uri: Option<Url>,
    range: Range,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GapItem {
    label: String,
    detail: String,
    uri: Option<Url>,
    range: Range,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GridCell {
    text: String,
    mark: Mark,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GridTable {
    title: String,
    head: Vec<String>,
    rows: Vec<Vec<GridCell>>,
    key: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FormTable {
    title: String,
    head: Vec<String>,
    rows: Vec<Vec<GridCell>>,
}

fn main() -> R<()> {
    if std::env::args().any(|a| a == "--version") {
        println!("assay-lsp {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let (conn, io) = Connection::stdio();
    let caps = ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::FULL)),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        completion_provider: Some(CompletionOptions {
            trigger_characters: Some(vec![".".into(), "@".into(), ":".into()]),
            resolve_provider: Some(false),
            ..Default::default()
        }),
        definition_provider: Some(OneOf::Left(true)),
        references_provider: Some(OneOf::Left(true)),
        semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(
            SemanticTokensOptions {
                legend: SemanticTokensLegend {
                    token_types: TYPES.iter().map(|t| SemanticTokenType::new(t)).collect(),
                    token_modifiers: MODIFIERS.iter().map(|m| SemanticTokenModifier::new(m)).collect(),
                },
                full: Some(SemanticTokensFullOptions::Bool(true)),
                range: None,
                work_done_progress_options: Default::default(),
            },
        )),
        code_action_provider: Some(CodeActionProviderCapability::Options(CodeActionOptions {
            code_action_kinds: Some(vec![CodeActionKind::QUICKFIX]),
            resolve_provider: Some(false),
            work_done_progress_options: Default::default(),
        })),
        rename_provider: Some(OneOf::Right(RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: Default::default(),
        })),
        declaration_provider: Some(DeclarationCapability::Simple(true)),
        document_symbol_provider: Some(OneOf::Left(true)),
        document_formatting_provider: Some(OneOf::Left(true)),
        ..Default::default()
    };
    let init = conn.initialize(serde_json::to_value(caps)?)?;
    let params: InitializeParams = serde_json::from_value(init)?;
    let mut s =
        Server { ws: Workspace::new(), conn, open: HashMap::new(), published: HashMap::new(), roots: roots(&params) };
    s.scan();
    s.publish_all()?;
    s.run()?;
    // The writer thread ends when the connection is dropped.
    drop(s);
    io.join()?;
    Ok(())
}

/// A request refused for a reason the user should see, such as a rename that would break the
/// spec.
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

struct Server {
    ws: Workspace,
    conn: Connection,
    /// Open documents and their unsaved text.
    open: HashMap<PathBuf, String>,
    /// Files with published diagnostics, mapped to the project key that published them.
    published: HashMap<PathBuf, Key>,
    roots: Vec<PathBuf>,
}

/// Normalizes a filesystem path so symlinks and non-canonical segments match consistently.
/// Falls back to canonicalizing the parent directory when the file itself has been deleted.
fn norm(path: PathBuf) -> PathBuf {
    if let Ok(c) = path.canonicalize() {
        return c;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        if let Ok(cp) = parent.canonicalize() {
            return cp.join(name);
        }
    }
    path
}

fn uri_path(uri: &Url) -> Option<PathBuf> {
    uri.to_file_path().ok().map(norm)
}

fn roots(params: &InitializeParams) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(folders) = &params.workspace_folders {
        v.extend(folders.iter().filter_map(|f| uri_path(&f.uri)));
    }
    #[allow(deprecated)]
    if v.is_empty() {
        if let Some(u) = &params.root_uri {
            v.extend(uri_path(u));
        }
    }
    v
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    if depth > 12 || out.len() > 5000 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if name.starts_with('.') || matches!(name.as_str(), "target" | "node_modules" | "venv" | "__pycache__") {
                continue;
            }
            walk(&p, out, depth + 1);
        } else if name.ends_with(".assay") {
            out.push(norm(p));
        }
    }
}

fn lsp_diagnostic(an: &Analysis, file: FileId, d: &assay_check::diagnostics::Diagnostic) -> lsp_types::Diagnostic {
    lsp_types::Diagnostic {
        range: range(an, file, d.span),
        severity: Some(severity(d.severity)),
        code: Some(NumberOrString::String(d.code.to_string())),
        source: Some("assay".into()),
        message: d.message.clone(),
        ..Default::default()
    }
}

fn range(an: &Analysis, file: FileId, s: Span) -> Range {
    let fd = an.file(file);
    let a = fd.pos(s.start as usize);
    let b = fd.pos(s.end as usize);
    Range { start: Position { line: a.line, character: a.col }, end: Position { line: b.line, character: b.col } }
}

fn offset(an: &Analysis, file: FileId, p: Position) -> usize {
    an.file(file).offset(Pos { line: p.line, col: p.character })
}

fn uri(an: &Analysis, file: FileId) -> Option<Url> {
    Url::from_file_path(&an.file(file).path).ok()
}

fn severity(s: Severity) -> DiagnosticSeverity {
    match s {
        Severity::Error => DiagnosticSeverity::ERROR,
        Severity::Warning => DiagnosticSeverity::WARNING,
        Severity::Info => DiagnosticSeverity::INFORMATION,
        Severity::Hint => DiagnosticSeverity::HINT,
    }
}

fn short_finding(m: &str) -> String {
    let line = m.lines().next().unwrap_or("");
    let s = match line.find(". ") {
        Some(i) => &line[..i],
        None => line.trim_end_matches('.'),
    };
    let s = s.split(", which it requires").next().unwrap_or(s);
    let s = s.split(": what's entered").next().unwrap_or(s);
    s.to_string()
}

/// Builds per-view form-input coverage tables in O(view) without scanning the whole project.
fn view_forms(an: &Analysis, file: FileId, span: Span) -> Vec<FormTable> {
    let Some(id) = an.item_at(file, span.start as usize) else { return Vec::new() };
    let item = an.item(id);
    if item.span != span {
        return Vec::new();
    }
    let ItemKind::Iface { kind: IfaceKind::View, members, .. } = &item.kind else { return Vec::new() };
    let ctx = views::view_context(an, file, id);
    let mut tables = Vec::new();
    for m in members {
        let Member::Fn(f) = m else { continue };
        let Some(form) = views::form(an, file, &ctx, f) else { continue };
        if f.params.is_empty() && form.diags.is_empty() {
            continue;
        }
        let mut rows = Vec::new();
        for r in &form.rows {
            let (input, filled) = match &r.source {
                views::Source::Field(n, t) => (format!("{}: {}", r.input, r.input_ty), format!("{n}: {t}")),
                views::Source::Page(n) => (format!("{}: {}", r.input, r.input_ty), format!("page's {n}")),
                views::Source::Omitted => (format!("{}: {}", r.input, r.input_ty), "left out (optional)".into()),
                views::Source::Missing => (format!("{}: {}", r.input, r.input_ty), "nothing".into()),
                views::Source::Unused(n, t) => ("(none)".into(), format!("{n}: {t}")),
            };
            let bad = !r.findings.is_empty();
            let found: Vec<String> =
                r.findings.iter().map(|(c, msg)| format!("✗ {} ({c})", short_finding(msg))).collect();
            rows.push(vec![
                GridCell { text: input, mark: Mark::Plain, note: None },
                GridCell { text: filled, mark: if bad { Mark::Bad } else { Mark::Plain }, note: None },
                GridCell {
                    text: if bad { found.join("\n") } else { "✓".into() },
                    mark: if bad { Mark::Bad } else { Mark::Good },
                    note: None,
                },
            ]);
        }
        if !rows.is_empty() {
            tables.push(FormTable {
                title: format!("{}() → {}", form.name, form.call),
                head: vec!["Input".into(), "Filled by".into(), "Status".into()],
                rows,
            });
        }
    }
    tables
}

fn build_contract_map(proj: &Project, f: FileId, p: &ContractMapParams) -> ContractMapResponse {
    let an = &proj.an;
    let package = an.file(f).package.clone();
    let of = |pkg: &str| an.file_ids().into_iter().filter(|x| an.file(*x).package == pkg).collect::<Vec<FileId>>();
    let diags_of =
        |fs: &[FileId]| fs.iter().flat_map(|x| proj.diagnostics(*x).into_iter().map(|d| (*x, d))).collect::<Vec<_>>();
    let place = |file: FileId, span: Span| LocationRef { uri: uri(an, file), range: range(an, file, span) };

    let subjects: Vec<FlowSummary> = if let Some(id) = &p.flow {
        let flows = flow::flows(an);
        let summaries: Vec<FlowSummary> =
            flows.iter().map(|x| FlowSummary { id: x.id.clone(), title: x.title.clone() }).collect();
        let at = p.position.map(|q| offset(an, f, q));
        let wanted = flows.iter().position(|x| x.id == *id).or_else(|| flow::pick(an, &flows, f, at));
        if let Some(x) = wanted.map(|i| &flows[i]) {
            let nodes: Vec<NodeItem> = x
                .screens
                .iter()
                .flat_map(|s| {
                    let rows: Vec<RowItem> = s
                        .rows
                        .iter()
                        .map(|r| RowItem {
                            id: r.id.clone(),
                            uri: uri(an, s.file),
                            range: range(an, s.file, r.span),
                            also: Vec::new(),
                            machines: Vec::new(),
                            bad: false,
                        })
                        .collect();
                    let screen = NodeItem {
                        id: s.id.clone(),
                        label: s.label.clone(),
                        inside: None,
                        uri: uri(an, s.file),
                        range: range(an, s.file, s.span),
                        rows,
                        package: None,
                        files: Vec::new(),
                        forms: Vec::new(),
                        bad: s.lost,
                    };
                    let states = s.states.iter().map(|y| NodeItem {
                        id: y.id.clone(),
                        label: y.name.clone(),
                        inside: Some(s.id.clone()),
                        uri: uri(an, y.file),
                        range: range(an, y.file, y.span),
                        rows: Vec::new(),
                        package: None,
                        files: Vec::new(),
                        forms: Vec::new(),
                        bad: !y.refused.is_empty(),
                    });
                    std::iter::once(screen).chain(states).collect::<Vec<_>>()
                })
                .collect();
            let mut files: Vec<FileId> =
                x.screens.iter().map(|s| s.file).chain([x.machine.file, x.states_of.file]).collect();
            files.sort();
            files.dedup();
            let errors: usize = files.iter().map(|fid| an.file(*fid).parse.errors.len()).sum();
            let finding_items: Vec<FindingItem> = x
                .finding_items()
                .into_iter()
                .map(|fi| FindingItem { text: fi.text, uri: uri(an, fi.file), range: range(an, fi.file, fi.span) })
                .collect();
            let findings: Vec<String> = finding_items.iter().map(|fi| fi.text.clone()).collect();
            let flow_grid = machine_table(an, x.machine).map(|tbl| GridTable {
                title: format!("{} — state × action", x.title),
                head: tbl.head,
                rows: tbl
                    .rows
                    .into_iter()
                    .map(|r| r.into_iter().map(|c| GridCell { text: c.text, mark: c.mark, note: c.note }).collect())
                    .collect(),
                key: tbl.key,
            });
            let flow_gaps: Vec<GapItem> = x
                .gap_items()
                .into_iter()
                .map(|g| GapItem {
                    label: g.label,
                    detail: g.detail,
                    uri: uri(an, g.file),
                    range: range(an, g.file, g.span),
                })
                .collect();
            return ContractMapResponse {
                package: x.title.clone(),
                system: false,
                has_system: has_system_map(an),
                flow: Some(x.id.clone()),
                flows: summaries,
                files: files.iter().filter_map(|fid| uri(an, *fid)).collect(),
                svg: flow::svg(x, false),
                style: STYLE,
                syntax_errors: errors,
                findings,
                finding_items,
                nodes,
                promises: Vec::new(),
                tables: BTreeMap::new(),
                notes: Vec::new(),
                flow_grid,
                flow_gaps,
            };
        }
        summaries
    } else {
        flow::flow_summaries(an).into_iter().map(|(id, title)| FlowSummary { id, title }).collect()
    };

    let system = p.system.then(|| system_map(an, &diags_of(&an.file_ids()))).flatten();
    // Whether the panel can offer the other map: a project of one package has none.
    let has_system = system.is_some() || has_system_map(an);
    let files = if system.is_some() { an.file_ids() } else { of(&package) };
    // Things of other packages are drawn too, but what's reported there is theirs.
    let m = system.unwrap_or_else(|| contract_map(an, &package, &diags_of(&files)));
    let is_system = m.view == "system";
    let nodes: Vec<NodeItem> = m
        .nodes
        .iter()
        .map(|n| {
            let rows: Vec<RowItem> = n
                .rows
                .iter()
                .map(|r| {
                    let also: Vec<LocationRef> = r.also.iter().map(|i| place(i.file, an.item(*i).span)).collect();
                    let machines: Vec<MachineSvg> = r
                        .also
                        .iter()
                        .filter_map(|i| machine(an, *i))
                        .map(|g| {
                            let svg = render::svg(&g, false);
                            MachineSvg { title: g.title, svg }
                        })
                        .collect();
                    // A contract in its package's box has a file of its own.
                    let rf = r.file.unwrap_or(n.file);
                    RowItem {
                        id: r.id.clone(),
                        uri: uri(an, rf),
                        range: range(an, rf, r.span),
                        also,
                        machines,
                        bad: r.mark == Mark::Bad,
                    }
                })
                .collect();
            // A box for a package is where the cursor is, in any of its files.
            let node_files: Vec<Url> =
                n.stands_for.iter().flat_map(|pkg| of(pkg)).filter_map(|fid| uri(an, fid)).collect();
            let forms = if !is_system && n.kind == CKind::View { view_forms(an, n.file, n.span) } else { Vec::new() };
            let bad = n.mark == Mark::Bad || rows.iter().any(|r| r.bad);
            NodeItem {
                id: n.id.clone(),
                label: n.label.clone(),
                inside: n.inside.clone(),
                uri: uri(an, n.file),
                range: range(an, n.file, n.span),
                rows,
                package: n.stands_for.clone(),
                files: node_files,
                forms,
                bad,
            }
        })
        .collect();
    let promises: Vec<PromiseItem> = m
        .promises
        .iter()
        .map(|pr| PromiseItem {
            name: pr.name.clone(),
            says: pr.says.clone(),
            group: pr.group.clone(),
            under: pr.under.clone(),
            tol: pr.tol.clone(),
            bad: pr.mark == Mark::Bad,
            anchors: pr.anchors.clone(),
            binds: pr.binds.clone(),
            uri: uri(an, pr.file),
            range: range(an, pr.file, pr.span),
        })
        .collect();
    let label = |id: &String| m.node(id).map(|n| n.label.clone()).unwrap_or_default();
    let tables: BTreeMap<String, PromiseTableItem> = m
        .tables
        .iter()
        .map(|t| {
            let providers: Vec<ProviderRef> =
                t.providers.iter().map(|pr| ProviderRef { id: pr.clone(), label: label(pr) }).collect();
            (t.node.clone(), PromiseTableItem { title: t.title.clone(), providers, rows: t.rows.clone() })
        })
        .collect();
    let finding_items: Vec<FindingItem> = m
        .finding_items()
        .into_iter()
        .map(|fi| FindingItem { text: fi.text, uri: uri(an, fi.file), range: range(an, fi.file, fi.span) })
        .collect();
    let notes: Vec<LocationRef> = m.notes.iter().map(|n| place(n.file, n.span)).collect();

    ContractMapResponse {
        package: m.title().to_string(),
        system: is_system,
        has_system,
        flow: None,
        flows: subjects,
        // Whose edits and cursor the map follows.
        files: files.iter().filter_map(|fid| uri(an, *fid)).collect(),
        svg: svg(&m, false),
        style: STYLE,
        syntax_errors: m.syntax_errors,
        findings: m.findings,
        finding_items,
        nodes,
        promises,
        tables,
        notes,
        flow_grid: None,
        flow_gaps: Vec::new(),
    }
}

fn project_diagnostics(
    proj: &Project,
    open: &HashMap<PathBuf, String>,
    now: &mut HashSet<PathBuf>,
    batch: &mut Vec<PublishDiagnosticsParams>,
) {
    let an = &proj.an;
    let mut fids = an.file_ids();
    fids.sort_by(|a, b| an.file(*a).path.cmp(&an.file(*b).path));
    for f in fids {
        let Some(u) = uri(an, f) else { continue };
        // A project of an edition this tool doesn't check gets its note only while a file is open.
        if !proj.checked() && !open.contains_key(&an.file(f).path) {
            continue;
        }
        now.insert(an.file(f).path.clone());
        let diags: Vec<lsp_types::Diagnostic> = proj.diagnostics(f).iter().map(|d| lsp_diagnostic(an, f, d)).collect();
        batch.push(PublishDiagnosticsParams { uri: u, diagnostics: diags, version: None });
    }
    // A broken assay.toml is reported on the manifest itself.
    if let (Some(root), Some(err)) = (&proj.root, &proj.manifest_error) {
        let path = norm(root.join(MANIFEST));
        if let Ok(u) = Url::from_file_path(&path) {
            now.insert(path);
            let d = lsp_types::Diagnostic {
                range: Range::default(),
                severity: Some(DiagnosticSeverity::ERROR),
                code: Some(NumberOrString::String("E002".into())),
                source: Some("assay".into()),
                message: format!("assay.toml: {err}"),
                ..Default::default()
            };
            batch.push(PublishDiagnosticsParams { uri: u, diagnostics: vec![d], version: None });
        }
    }
}

impl Server {
    /// Reads every spec under the workspace folders in a single batch per project.
    /// Files outside a project are skipped unless open: they are only analysed while shown.
    fn scan(&mut self) {
        let mut files = Vec::new();
        for r in &self.roots {
            walk(r, &mut files, 0);
        }
        let mut batch: Vec<(PathBuf, String, bool)> = Vec::new();
        for f in files {
            if self.open.contains_key(&f) {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&f) {
                batch.push((f, text, false));
            }
        }
        for (p, t) in &self.open {
            batch.push((p.clone(), t.clone(), true));
        }
        self.ws.set_files(batch);
    }

    /// An `assay.toml` changed: files may have moved between projects, so start again.
    fn rescan(&mut self) {
        self.ws = Workspace::new();
        self.scan();
    }

    fn run(&mut self) -> R<()> {
        while let Ok(msg) = self.conn.receiver.recv() {
            match msg {
                Message::Request(req) => {
                    if self.conn.handle_shutdown(&req)? {
                        return Ok(());
                    }
                    let id = req.id.clone();
                    let resp = match self.request(req) {
                        Ok(v) => Response::new_ok(id, v),
                        // A request the user can't have (a rename that would break the spec) is
                        // shown to them; anything else is the server's fault.
                        Err(e) => match e.downcast_ref::<Refused>() {
                            Some(r) => Response::new_err(id, lsp_server::ErrorCode::RequestFailed as i32, r.0.clone()),
                            None => Response::new_err(id, lsp_server::ErrorCode::InternalError as i32, e.to_string()),
                        },
                    };
                    self.conn.sender.send(Message::Response(resp))?;
                }
                Message::Notification(n) => self.notification(n)?,
                Message::Response(_) => {}
            }
        }
        Ok(())
    }

    fn file_of(&self, uri: &Url) -> Option<(&Analysis, FileId)> {
        let (p, f) = self.ws.file(&uri_path(uri)?)?;
        Some((&p.an, f))
    }

    fn request(&mut self, req: Request) -> R<serde_json::Value> {
        let null = serde_json::Value::Null;
        match req.method.as_str() {
            HoverRequest::METHOD => {
                let p: HoverParams = serde_json::from_value(req.params)?;
                let pos = p.text_document_position_params;
                let Some((an, f)) = self.file_of(&pos.text_document.uri) else { return Ok(null) };
                let off = offset(an, f, pos.position);
                Ok(match hover(an, f, off) {
                    Some(t) => serde_json::to_value(Hover {
                        contents: HoverContents::Markup(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: t.markdown,
                        }),
                        range: Some(range(an, f, t.span)),
                    })?,
                    None => null,
                })
            }
            // Assay has no separate declarations and definitions: both go to the same place.
            GotoDefinition::METHOD | GotoDeclaration::METHOD => {
                let p: GotoDefinitionParams = serde_json::from_value(req.params)?;
                let pos = p.text_document_position_params;
                let Some((an, f)) = self.file_of(&pos.text_document.uri) else { return Ok(null) };
                let off = offset(an, f, pos.position);
                let locs: Vec<Location> = definition(an, f, off)
                    .into_iter()
                    .filter_map(|(df, span)| Some(Location { uri: uri(an, df)?, range: range(an, df, span) }))
                    .collect();
                Ok(match locs.len() {
                    0 => null,
                    1 => serde_json::to_value(GotoDefinitionResponse::Scalar(locs.into_iter().next().unwrap()))?,
                    _ => serde_json::to_value(GotoDefinitionResponse::Array(locs))?,
                })
            }
            References::METHOD => {
                let p: ReferenceParams = serde_json::from_value(req.params)?;
                let pos = p.text_document_position;
                let Some((an, f)) = self.file_of(&pos.text_document.uri) else { return Ok(null) };
                let off = offset(an, f, pos.position);
                let refs = references(an, f, off);
                let skip = usize::from(!p.context.include_declaration && !refs.is_empty());
                let locs: Vec<Location> = refs[skip..]
                    .iter()
                    .filter_map(|&(rf, span)| Some(Location { uri: uri(an, rf)?, range: range(an, rf, span) }))
                    .collect();
                Ok(serde_json::to_value(locs)?)
            }
            PrepareRenameRequest::METHOD => {
                let p: TextDocumentPositionParams = serde_json::from_value(req.params)?;
                let Some((an, f)) = self.file_of(&p.text_document.uri) else { return Ok(null) };
                let off = offset(an, f, p.position);
                match prepare_rename(an, f, off) {
                    Ok(span) => Ok(serde_json::to_value(PrepareRenameResponse::Range(range(an, f, span)))?),
                    Err(why) => Err(Box::new(Refused(why))),
                }
            }
            Rename::METHOD => {
                let p: RenameParams = serde_json::from_value(req.params)?;
                let pos = p.text_document_position;
                let Some((an, f)) = self.file_of(&pos.text_document.uri) else { return Ok(null) };
                let off = offset(an, f, pos.position);
                let edits = rename(an, f, off, &p.new_name).map_err(Refused)?;
                let mut changes: HashMap<Url, Vec<TextEdit>> = HashMap::new();
                for (ef, spans) in edits {
                    let Some(u) = uri(an, ef) else { continue };
                    changes.entry(u).or_default().extend(
                        spans.into_iter().map(|s| TextEdit { range: range(an, ef, s), new_text: p.new_name.clone() }),
                    );
                }
                Ok(serde_json::to_value(WorkspaceEdit { changes: Some(changes), ..Default::default() })?)
            }
            // The fixes of the diagnostics the range touches, each as a quick fix.
            CodeActionRequest::METHOD => {
                let p: CodeActionParams = serde_json::from_value(req.params)?;
                let Some(path) = uri_path(&p.text_document.uri) else { return Ok(null) };
                let Some((proj, f)) = self.ws.file(&path) else { return Ok(null) };
                let an = &proj.an;
                let (lo, hi) = (offset(an, f, p.range.start) as u32, offset(an, f, p.range.end) as u32);
                let mut actions = Vec::new();
                for d in proj.diagnostics(f) {
                    if d.fixes.is_empty() || d.span.start > hi || d.span.end < lo {
                        continue;
                    }
                    let diag = lsp_diagnostic(an, f, &d);
                    // The first is the likeliest: a near name before a new declaration.
                    for (i, fix) in d.fixes.iter().enumerate() {
                        let edits = fix
                            .edits
                            .iter()
                            .map(|(s, t)| TextEdit { range: range(an, f, *s), new_text: t.clone() })
                            .collect();
                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: fix.title.clone(),
                            kind: Some(CodeActionKind::QUICKFIX),
                            diagnostics: Some(vec![diag.clone()]),
                            edit: Some(WorkspaceEdit {
                                changes: Some(HashMap::from([(p.text_document.uri.clone(), edits)])),
                                ..Default::default()
                            }),
                            is_preferred: Some(i == 0),
                            ..Default::default()
                        }));
                    }
                }
                Ok(serde_json::to_value(actions)?)
            }
            SemanticTokensFullRequest::METHOD => {
                let p: SemanticTokensParams = serde_json::from_value(req.params)?;
                let Some((an, f)) = self.file_of(&p.text_document.uri) else { return Ok(null) };
                // Each token relative to the one before, in UTF-16 columns.
                let (mut line, mut col) = (0, 0);
                let mut data = Vec::new();
                for t in semantic_tokens(an, f) {
                    let r = range(an, f, t.span);
                    if r.start.line != r.end.line {
                        continue;
                    }
                    let delta_line = r.start.line - line;
                    let delta_start = if delta_line == 0 { r.start.character - col } else { r.start.character };
                    data.push(SemanticToken {
                        delta_line,
                        delta_start,
                        length: r.end.character - r.start.character,
                        token_type: t.kind,
                        token_modifiers_bitset: t.modifiers,
                    });
                    (line, col) = (r.start.line, r.start.character);
                }
                Ok(serde_json::to_value(SemanticTokensResult::Tokens(SemanticTokens { result_id: None, data }))?)
            }
            Completion::METHOD => {
                let p: CompletionParams = serde_json::from_value(req.params)?;
                let pos = p.text_document_position;
                let Some((an, f)) = self.file_of(&pos.text_document.uri) else { return Ok(null) };
                let off = offset(an, f, pos.position);
                // A single `:` only triggers completion as part of `::`.
                if let Some(ctx) = &p.context {
                    if ctx.trigger_character.as_deref() == Some(":")
                        && !an.file(f).text.get(..off).is_some_and(|s| s.ends_with("::"))
                    {
                        return Ok(null);
                    }
                }
                let items: Vec<CompletionItem> = complete(an, f, off).into_iter().map(to_item).collect();
                Ok(serde_json::to_value(CompletionResponse::List(CompletionList { is_incomplete: false, items }))?)
            }
            DocumentSymbolRequest::METHOD => {
                let p: DocumentSymbolParams = serde_json::from_value(req.params)?;
                let Some((an, f)) = self.file_of(&p.text_document.uri) else { return Ok(null) };
                let syms: Vec<DocumentSymbol> =
                    document_symbols(an, f).into_iter().map(|s| to_symbol(an, f, s)).collect();
                Ok(serde_json::to_value(DocumentSymbolResponse::Nested(syms))?)
            }
            // The whole document, replaced by its formatted text (`assay fmt`).
            Formatting::METHOD => {
                let p: DocumentFormattingParams = serde_json::from_value(req.params)?;
                let Some((an, f)) = self.file_of(&p.text_document.uri) else { return Ok(null) };
                let text = an.file(f).text.clone();
                let whole = range(an, f, Span::new(0, text.len()));
                match assay_syntax::format::format(&text) {
                    Ok(out) if out != text => Ok(serde_json::to_value(vec![TextEdit { range: whole, new_text: out }])?),
                    Ok(_) => Ok(serde_json::to_value(Vec::<TextEdit>::new())?),
                    Err(e) => {
                        self.notify::<ShowMessage>(ShowMessageParams {
                            typ: MessageType::WARNING,
                            message: format!("Assay: not formatted: {e}"),
                        })?;
                        Ok(null)
                    }
                }
            }
            // The editor's live map of a package (reference §17): an SVG, and where everything
            // in it is declared, so the editor can follow a click or the cursor.
            CONTRACT_MAP => {
                let p: ContractMapParams = serde_json::from_value(req.params)?;
                let Some(path) = uri_path(&p.text_document.uri) else { return Ok(null) };
                let Some((proj, f)) = self.ws.file(&path) else { return Ok(null) };
                Ok(serde_json::to_value(build_contract_map(proj, f, &p))?)
            }
            _ => Ok(null),
        }
    }

    fn notification(&mut self, n: Notification) -> R<()> {
        match n.method.as_str() {
            DidOpenTextDocument::METHOD => {
                let p: DidOpenTextDocumentParams = serde_json::from_value(n.params)?;
                if let Some(path) = uri_path(&p.text_document.uri) {
                    let old = self.ws.project_key_of(&path).cloned();
                    self.open.insert(path.clone(), p.text_document.text.clone());
                    self.ws.set_file(path.clone(), p.text_document.text, true);
                    let new = self.ws.project_key_of(&path).cloned();
                    self.publish_keys(old, new)?;
                }
            }
            DidChangeTextDocument::METHOD => {
                let p: DidChangeTextDocumentParams = serde_json::from_value(n.params)?;
                if let (Some(path), Some(change)) =
                    (uri_path(&p.text_document.uri), p.content_changes.into_iter().last())
                {
                    let old = self.ws.project_key_of(&path).cloned();
                    self.open.insert(path.clone(), change.text.clone());
                    self.ws.set_file(path.clone(), change.text, true);
                    let new = self.ws.project_key_of(&path).cloned();
                    self.publish_keys(old, new)?;
                }
            }
            DidCloseTextDocument::METHOD => {
                let p: DidCloseTextDocumentParams = serde_json::from_value(n.params)?;
                if let Some(path) = uri_path(&p.text_document.uri) {
                    let old = self.ws.project_key_of(&path).cloned();
                    self.open.remove(&path);
                    match std::fs::read_to_string(&path) {
                        Ok(text) => {
                            self.ws.set_file(path.clone(), text, false);
                        }
                        Err(_) => self.ws.remove_file(&path),
                    }
                    let new = self.ws.project_key_of(&path).cloned();
                    self.publish_keys(old, new)?;
                }
            }
            DidSaveTextDocument::METHOD => {}
            DidChangeWatchedFiles::METHOD => {
                let p: DidChangeWatchedFilesParams = serde_json::from_value(n.params)?;
                let mut manifest_changed = false;
                let mut batch = Vec::new();
                for ch in p.changes {
                    let Some(path) = uri_path(&ch.uri) else { continue };
                    if path.file_name().is_some_and(|n| n == MANIFEST) {
                        manifest_changed = true;
                        continue;
                    }
                    if self.open.contains_key(&path) {
                        continue;
                    }
                    if ch.typ == FileChangeType::DELETED {
                        self.ws.remove_file(&path);
                    } else if let Ok(text) = std::fs::read_to_string(&path) {
                        batch.push((path, text, false));
                    }
                }
                if manifest_changed {
                    self.rescan();
                } else if !batch.is_empty() {
                    self.ws.set_files(batch);
                }
                self.publish_all()?;
            }
            _ => {}
        }
        Ok(())
    }

    fn publish_keys(&mut self, old: Option<Key>, new: Option<Key>) -> R<()> {
        if let Some(old_key) = &old {
            if new.as_ref() != Some(old_key) {
                self.publish_project(old_key)?;
            }
        }
        if let Some(new_key) = &new {
            self.publish_project(new_key)?;
        }
        Ok(())
    }

    /// Recomputes and publishes diagnostics only for `key`, clearing any disappeared files that
    /// belonged to `key` without disturbing diagnostics from other open projects.
    fn publish_project(&mut self, key: &Key) -> R<()> {
        let mut now = HashSet::new();
        let mut batch = Vec::new();
        if let Some(proj) = self.ws.projects.get(key) {
            project_diagnostics(proj, &self.open, &mut now, &mut batch);
        }
        for b in batch {
            self.notify::<PublishDiagnostics>(b)?;
        }
        let gone: Vec<PathBuf> =
            self.published.iter().filter(|(p, k)| *k == key && !now.contains(*p)).map(|(p, _)| p.clone()).collect();
        for p in gone {
            self.published.remove(&p);
            if let Ok(u) = Url::from_file_path(&p) {
                self.notify::<PublishDiagnostics>(PublishDiagnosticsParams {
                    uri: u,
                    diagnostics: vec![],
                    version: None,
                })?;
            }
        }
        for p in now {
            self.published.insert(p, key.clone());
        }
        Ok(())
    }

    /// Diagnostics depend on other files (imports, duplicates), so publish for every project.
    fn publish_all(&mut self) -> R<()> {
        let mut now = HashMap::new();
        let mut batch = Vec::new();
        for (key, proj) in &self.ws.projects {
            let mut proj_now = HashSet::new();
            project_diagnostics(proj, &self.open, &mut proj_now, &mut batch);
            for p in proj_now {
                now.insert(p, key.clone());
            }
        }
        batch.sort_by(|a, b| a.uri.as_str().cmp(b.uri.as_str()));
        for b in batch {
            self.notify::<PublishDiagnostics>(b)?;
        }
        // Clear files that went away.
        let gone: Vec<PathBuf> = self.published.keys().filter(|p| !now.contains_key(*p)).cloned().collect();
        for p in gone {
            if let Ok(u) = Url::from_file_path(&p) {
                self.notify::<PublishDiagnostics>(PublishDiagnosticsParams {
                    uri: u,
                    diagnostics: vec![],
                    version: None,
                })?;
            }
        }
        self.published = now;
        Ok(())
    }

    fn notify<N: lsp_types::notification::Notification>(&self, params: N::Params) -> R<()> {
        self.conn.sender.send(Message::Notification(Notification::new(N::METHOD.to_string(), params)))?;
        Ok(())
    }
}

#[allow(deprecated)]
fn to_symbol(an: &Analysis, f: FileId, s: Symbol) -> DocumentSymbol {
    DocumentSymbol {
        name: s.name,
        detail: s.detail,
        kind: match s.kind {
            SK::Package => SymbolKind::PACKAGE,
            SK::Struct => SymbolKind::STRUCT,
            SK::Enum => SymbolKind::ENUM,
            SK::EnumMember => SymbolKind::ENUM_MEMBER,
            SK::Interface => SymbolKind::INTERFACE,
            SK::Class => SymbolKind::CLASS,
            SK::Module => SymbolKind::MODULE,
            SK::Field => SymbolKind::FIELD,
            SK::Method => SymbolKind::METHOD,
            SK::Property => SymbolKind::PROPERTY,
            SK::Constant => SymbolKind::CONSTANT,
            SK::Event => SymbolKind::EVENT,
            SK::Namespace => SymbolKind::NAMESPACE,
            SK::TypeParameter => SymbolKind::TYPE_PARAMETER,
            SK::String => SymbolKind::STRING,
        },
        tags: None,
        deprecated: None,
        range: range(an, f, s.span),
        selection_range: range(an, f, s.selection),
        children: Some(s.children.into_iter().map(|c| to_symbol(an, f, c)).collect()),
    }
}

fn to_item(c: assay_ide::completion::Completion) -> CompletionItem {
    let kind = match c.kind {
        CompKind::Keyword => CompletionItemKind::KEYWORD,
        CompKind::Snippet => CompletionItemKind::SNIPPET,
        CompKind::Field => CompletionItemKind::FIELD,
        CompKind::Method => CompletionItemKind::METHOD,
        CompKind::Variable => CompletionItemKind::VARIABLE,
        CompKind::Function => CompletionItemKind::FUNCTION,
        CompKind::Type => CompletionItemKind::TYPE_PARAMETER,
        CompKind::Module => CompletionItemKind::MODULE,
        CompKind::EnumMember => CompletionItemKind::ENUM_MEMBER,
        CompKind::Property => CompletionItemKind::PROPERTY,
        CompKind::Interface => CompletionItemKind::INTERFACE,
        CompKind::Class => CompletionItemKind::CLASS,
        CompKind::Struct => CompletionItemKind::STRUCT,
        CompKind::Enum => CompletionItemKind::ENUM,
        CompKind::Value => CompletionItemKind::VALUE,
        CompKind::Unit => CompletionItemKind::UNIT,
        CompKind::Text => CompletionItemKind::TEXT,
    };
    CompletionItem {
        label: c.label.clone(),
        kind: Some(kind),
        detail: c.detail,
        documentation: c
            .doc
            .map(|d| Documentation::MarkupContent(MarkupContent { kind: MarkupKind::Markdown, value: d })),
        sort_text: Some(format!("{:02}{}", c.sort, c.label)),
        insert_text_format: c.snippet.as_ref().map(|_| InsertTextFormat::SNIPPET),
        insert_text: c.snippet,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params_for(path: &Path, system: bool, flow: Option<&str>) -> ContractMapParams {
        ContractMapParams {
            text_document: TextDocumentIdentifier { uri: Url::from_file_path(path).unwrap() },
            system,
            flow: flow.map(str::to_string),
            position: None,
        }
    }

    #[test]
    fn contract_map_package_forms_and_flow_payloads() {
        let mut ws = Workspace::new();
        let path = PathBuf::from("/tmp/assay_lsp_test_pkg.assay");
        let src = r#"package shop
enum Status { Draft, Open, Done }
machine Status {
    Draft -> Open
    Open -> Done
}
record Order { status: Status }
interface Api {
    fn publish(o: Order, note: string) -> Order @to(Open)
    fn finish(o: Order) -> Order @to(Done)
}
view Page @entry {
    param order: Order
    fn publish(note: string) @calls(Api.publish) @when(order.status == Draft)
}
"#;
        ws.set_files([(path.clone(), src.to_string(), true)]);
        let (proj, f) = ws.file(&path).expect("file tracked");

        // Package mode: fast flow summaries, view forms populated, no flow grid/gaps.
        let pkg_resp = build_contract_map(proj, f, &params_for(&path, false, None));
        assert_eq!(pkg_resp.package, "shop");
        assert!(!pkg_resp.system);
        assert!(!pkg_resp.has_system);
        assert!(pkg_resp.flow.is_none());
        assert_eq!(pkg_resp.flows.len(), 1);
        assert!(pkg_resp.flow_grid.is_none());
        assert!(pkg_resp.flow_gaps.is_empty());
        let page_node = pkg_resp.nodes.iter().find(|n| n.label == "Page").expect("Page view node");
        assert_eq!(page_node.forms.len(), 1);
        assert_eq!(page_node.forms[0].head, vec!["Input", "Filled by", "Status"]);
        assert!(!page_node.forms[0].rows.is_empty());

        // Flow mode: flow grid & gaps & clickable finding items populated.
        let flow_resp = build_contract_map(proj, f, &params_for(&path, false, Some("")));
        assert_eq!(flow_resp.flow.as_deref(), Some("shop::Status"));
        let grid = flow_resp.flow_grid.expect("state x action grid");
        assert_eq!(grid.head, vec!["Action", "Calls", "Draft", "Open", "Done"]);
        assert_eq!(grid.rows.len(), 1);
        // Open -> Done has no view action offering it, so it's reported as a gap.
        assert!(!flow_resp.flow_gaps.is_empty());
        assert!(flow_resp.flow_gaps.iter().any(|g| g.label.contains("Open") && g.label.contains("Done")));
    }

    #[test]
    fn publish_project_is_scoped_to_single_project() {
        let (server_conn, client_conn) = Connection::memory();
        let mut s = Server {
            ws: Workspace::new(),
            conn: server_conn,
            open: HashMap::new(),
            published: HashMap::new(),
            roots: Vec::new(),
        };
        let p1 = PathBuf::from("/tmp/assay_lsp_scoped_a.assay");
        let p2 = PathBuf::from("/tmp/assay_lsp_scoped_b.assay");
        s.open.insert(p1.clone(), "package a\ninterface A { fn f() }\n".into());
        s.open.insert(p2.clone(), "package b\ninterface B { fn g() }\n".into());
        s.ws.set_files([(p1.clone(), s.open[&p1].clone(), true), (p2.clone(), s.open[&p2].clone(), true)]);
        s.publish_all().unwrap();
        // Drain initial publish_all notifications (2 files).
        let mut init_uris = Vec::new();
        while let Ok(msg) = client_conn.receiver.try_recv() {
            if let Message::Notification(n) = msg {
                let params: PublishDiagnosticsParams = serde_json::from_value(n.params).unwrap();
                init_uris.push(params.uri);
            }
        }
        assert_eq!(init_uris.len(), 2);

        // Now publish only p1's project; p2 must NOT be re-published or cleared.
        let k1 = s.ws.project_key_of(&p1).cloned().unwrap();
        s.publish_project(&k1).unwrap();
        let mut scoped_uris = Vec::new();
        while let Ok(msg) = client_conn.receiver.try_recv() {
            if let Message::Notification(n) = msg {
                let params: PublishDiagnosticsParams = serde_json::from_value(n.params).unwrap();
                scoped_uris.push(params.uri);
            }
        }
        assert_eq!(scoped_uris, vec![Url::from_file_path(&p1).unwrap()]);
        assert!(s.published.contains_key(&p2));

        // Closing loose file p1 clears only p1, leaving p2 published.
        let old = s.ws.project_key_of(&p1).cloned();
        s.open.remove(&p1);
        s.ws.remove_file(&p1);
        let new = s.ws.project_key_of(&p1).cloned();
        s.publish_keys(old, new).unwrap();
        let mut close_uris = Vec::new();
        while let Ok(msg) = client_conn.receiver.try_recv() {
            if let Message::Notification(n) = msg {
                let params: PublishDiagnosticsParams = serde_json::from_value(n.params).unwrap();
                close_uris.push(params.uri);
            }
        }
        assert_eq!(close_uris, vec![Url::from_file_path(&p1).unwrap()]);
        assert!(!s.published.contains_key(&p1));
        assert!(s.published.contains_key(&p2));
    }
}
