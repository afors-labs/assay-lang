// @ts-check
// The live contract map beside the editor (reference §17): the active file's package as its
// contracts, who calls and provides them, and what they promise. The server draws it
// (`assay/contractMap`); this panel shows it, follows the cursor through every file of the
// package, lists the promises of the contract it's in, and opens what you click. It can also
// show the whole project, a box per subsystem or package (System), and what happens to one
// thing as people use the screens (Flow).
const vscode = require("vscode");
const crypto = require("crypto");

const DEBOUNCE_MS = 150;
const MAX_HISTORY = 50;

class GraphPanel {
  /** @type {GraphPanel | undefined} */
  static current;

  /**
   * @param {() => import("vscode-languageclient/node").LanguageClient | undefined} getClient
   * @param {vscode.Uri} extensionUri
   */
  static show(getClient, extensionUri) {
    if (GraphPanel.current) {
      GraphPanel.current.panel.reveal(undefined, true);
      GraphPanel.current.follow(activeAssayEditor());
      return;
    }
    const panel = vscode.window.createWebviewPanel(
      "assay.graph",
      "Assay graph",
      { viewColumn: vscode.ViewColumn.Beside, preserveFocus: true },
      {
        enableScripts: true,
        retainContextWhenHidden: true,
        localResourceRoots: [vscode.Uri.joinPath(extensionUri, "webview")],
      }
    );
    GraphPanel.current = new GraphPanel(panel, getClient, extensionUri);
  }

  /**
   * @param {vscode.WebviewPanel} panel
   * @param {() => any} getClient
   * @param {vscode.Uri} extensionUri
   */
  constructor(panel, getClient, extensionUri) {
    this.panel = panel;
    this.getClient = getClient;
    this.extensionUri = extensionUri;
    /** @type {vscode.Uri | undefined} */
    this.uri = undefined;
    /** The files of the package drawn: moving between them only moves the highlight. */
    this.files = new Set();
    /** @type {string | undefined} */
    this.pkg = undefined;
    /** @type {vscode.ViewColumn | undefined} */
    this.column = undefined;
    /** What's shown: the active file's package, the whole project, or one thing's flow.
     * @type {"package" | "system" | "flow"} */
    this.mode = "package";
    /** The flow shown, kept while you move between files. Empty: the one the cursor is about. */
    this.flow = "";
    /** When pinned, editor switches do not change the displayed package/view. */
    this.pinned = false;
    /** Navigation history for the Back button.
     * @type {{ mode: "package" | "system" | "flow", uri: string, flow: string }[]} */
    this.history = [];
    /** Guards against double-recording history during panel-initiated navigation. */
    this.navigating = false;
    /** @type {NodeJS.Timeout | undefined} */
    this.timer = undefined;
    /** The map last drawn without syntax errors. */
    this.good = undefined;
    /** Where the cursor last was in the file. @type {{ line: number, character: number } | undefined} */
    this.at = undefined;
    this.seq = 0;
    /** @type {vscode.Disposable[]} */
    this.subs = [];

    panel.webview.html = page(panel.webview, extensionUri, nonce());
    panel.iconPath = new vscode.ThemeIcon("type-hierarchy");
    panel.onDidDispose(() => this.dispose(), null, this.subs);
    panel.webview.onDidReceiveMessage((m) => this.onMessage(m), null, this.subs);
    const isAssay = (/** @type {vscode.TextDocument} */ d) => d.languageId === "assay";
    vscode.window.onDidChangeActiveTextEditor((e) => this.follow(e), null, this.subs);
    // Any spec edit can change who provides or calls what's drawn, so any real edit redraws it.
    vscode.workspace.onDidChangeTextDocument(
      (e) => isAssay(e.document) && e.contentChanges.length > 0 && this.schedule(),
      null,
      this.subs
    );
    vscode.workspace.onDidSaveTextDocument((d) => isAssay(d) && this.schedule(), null, this.subs);
    vscode.window.onDidChangeTextEditorSelection((e) => this.cursor(e.textEditor), null, this.subs);
    this.follow(activeAssayEditor());
  }

  /** @returns {{ mode: "package" | "system" | "flow", uri: string, flow: string } | null} */
  snapshot() {
    if (!this.uri) return null;
    return { mode: this.mode, uri: this.uri.toString(), flow: this.flow };
  }

  pushHistory() {
    const snap = this.snapshot();
    if (!snap) return;
    const top = this.history[this.history.length - 1];
    if (top && top.mode === snap.mode && top.uri === snap.uri && top.flow === snap.flow) return;
    this.history.push(snap);
    if (this.history.length > MAX_HISTORY) this.history.shift();
  }

  postNav() {
    this.post({ type: "nav", pinned: this.pinned, canBack: this.history.length > 0 });
  }

  /** Shows the package of `editor`'s file, if it's a spec. Other editors leave the graph as it is. */
  follow(/** @type {vscode.TextEditor | undefined} */ editor) {
    if (!editor || editor.document.languageId !== "assay") return;
    this.column = editor.viewColumn;
    if (this.navigating) return;
    const nextUri = editor.document.uri;
    const nextStr = nextUri.toString();
    if (this.pinned && this.uri) {
      if (this.files.has(nextStr)) this.cursor(editor);
      return;
    }
    const alreadyInGraph = this.files.has(nextStr);
    if (this.uri && !alreadyInGraph && this.uri.toString() !== nextStr) {
      this.pushHistory();
      this.postNav();
    }
    this.uri = nextUri;
    this.keep(editor);
    if (alreadyInGraph) {
      this.cursor(editor);
      return;
    }
    this.refresh();
  }

  /** Remembers the cursor: pressing a button in the panel takes the focus off the editor. */
  keep(/** @type {vscode.TextEditor} */ editor) {
    if (!this.uri || editor.document.uri.toString() !== this.uri.toString()) return;
    const p = editor.selection.active;
    this.at = { line: p.line, character: p.character };
  }

  schedule() {
    if (this.timer) clearTimeout(this.timer);
    this.timer = setTimeout(() => this.refresh(), DEBOUNCE_MS);
  }

  async refresh() {
    const client = this.getClient();
    const uri = this.uri;
    if (!uri) return;
    if (!client || !client.isRunning()) {
      this.post({ type: "message", text: "The Assay language server isn't running." });
      return;
    }
    const seq = ++this.seq;
    let g;
    try {
      const flow = this.mode === "flow" ? { flow: this.flow, position: this.at } : {};
      g = await client.sendRequest("assay/contractMap", {
        textDocument: { uri: uri.toString() },
        system: this.mode === "system",
        ...flow,
      });
      if (g) sameUris(g);
    } catch (e) {
      this.post({ type: "message", text: `The graph couldn't be drawn: ${e && e.message ? e.message : e}` });
      return;
    }
    // An answer to an older request, or for a package we've since left.
    if (seq !== this.seq || !this.uri) return;
    if (this.uri.toString() !== uri.toString() && !(g && g.files.includes(this.uri.toString()))) return;
    if (!g) {
      this.post({ type: "message", text: "This file isn't in a project the server has read." });
      return;
    }
    this.files = new Set(g.files);
    // A project of one package has no system map, and one without screens no flow: its
    // package's map is shown.
    this.mode = g.flow ? "flow" : g.system ? "system" : "package";
    this.flow = g.flow || "";
    g.flows = g.flows || [];
    g.findingItems = g.findingItems || [];
    g.flowGaps = g.flowGaps || [];
    g.key = g.flow ? `flow ${g.flow}` : g.package;
    // A half-typed edit doesn't parse: keep the last good map of this, marked stale.
    if (g.syntaxErrors > 0 && this.good === g.key && this.pkg === g.key) {
      this.post({ type: "stale", stale: true });
      return;
    }
    if (g.syntaxErrors === 0) this.good = g.key;
    this.pkg = g.key;
    this.panel.title = g.flow ? `Flow: ${g.package}` : `Graph: ${g.package || "(no package)"}`;
    this.post({
      type: "graph",
      graph: g,
      stale: g.syntaxErrors > 0,
      pinned: this.pinned,
      canBack: this.history.length > 0,
    });
    const editor = vscode.window.visibleTextEditors.find((e) => !!this.uri && e.document.uri.toString() === this.uri.toString());
    if (editor) this.cursor(editor);
  }

  cursor(/** @type {vscode.TextEditor} */ editor) {
    this.keep(editor);
    const uri = editor.document.uri.toString();
    if (!this.files.has(uri)) return;
    const p = editor.selection.active;
    this.post({ type: "cursor", uri, line: p.line, character: p.character });
  }

  async onMessage(/** @type {any} */ m) {
    if (!m) return;
    if (m.type === "pin") {
      this.pinned = typeof m.pinned === "boolean" ? m.pinned : !this.pinned;
      this.postNav();
      return;
    }
    if (m.type === "back") {
      const prev = this.history.pop();
      if (!prev) {
        this.postNav();
        return;
      }
      this.mode = prev.mode;
      this.flow = prev.flow || "";
      this.uri = vscode.Uri.parse(prev.uri);
      this.files = new Set();
      this.postNav();
      await this.refresh();
      return;
    }
    if (m.type === "view") {
      const nextFlow = m.flow || "";
      if (this.mode !== m.view || (m.view === "flow" && this.flow !== nextFlow)) {
        this.pushHistory();
      }
      this.mode = m.view;
      this.flow = nextFlow;
      this.files = new Set();
      this.postNav();
      await this.refresh();
      return;
    }
    if (m.type !== "open" || !m.uri) return;
    const uri = vscode.Uri.parse(m.uri);
    const r = m.range;
    const range = r && r.start
      ? new vscode.Range(r.start.line, r.start.character, r.start.line, r.start.character)
      : new vscode.Range(0, 0, 0, 0);
    // A package's box leads to its own map.
    if (m.enter) {
      this.pushHistory();
      this.mode = "package";
      this.flow = "";
      this.files = new Set();
      this.uri = uri;
      this.postNav();
      this.navigating = true;
      try {
        await vscode.window.showTextDocument(uri, { viewColumn: this.column || vscode.ViewColumn.One, selection: range });
      } finally {
        this.navigating = false;
      }
      await this.refresh();
      return;
    }
    await vscode.window.showTextDocument(uri, { viewColumn: this.column || vscode.ViewColumn.One, selection: range });
  }

  post(/** @type {any} */ m) {
    this.panel.webview.postMessage(m);
  }

  dispose() {
    GraphPanel.current = undefined;
    if (this.timer) clearTimeout(this.timer);
    for (const s of this.subs) s.dispose();
    this.subs = [];
  }
}

function activeAssayEditor() {
  const active = vscode.window.activeTextEditor;
  if (active && active.document.languageId === "assay") return active;
  return vscode.window.visibleTextEditors.find((e) => e.document.languageId === "assay");
}

/** Writes every uri as the editor does (it escapes more than the server), so they compare. */
function sameUris(/** @type {any} */ g) {
  const fix = (/** @type {string | null | undefined} */ u) => (u ? vscode.Uri.parse(u).toString() : u);
  g.files = (g.files || []).filter(Boolean).map(fix);
  const items = [
    ...(g.nodes || []),
    ...(g.promises || []),
    ...(g.notes || []),
    ...(g.findingItems || []),
    ...(g.flowGaps || []),
  ];
  for (const x of items) {
    if (x && x.uri) x.uri = fix(x.uri);
  }
  for (const n of g.nodes || []) {
    n.files = (n.files || []).filter(Boolean).map(fix);
    for (const r of n.rows || []) {
      r.uri = fix(r.uri || n.uri);
      for (const a of r.also || []) {
        if (a && a.uri) a.uri = fix(a.uri);
      }
    }
  }
}

function nonce() {
  return crypto.randomBytes(16).toString("base64");
}

/**
 * The webview shell: loads external stylesheet & script with a strict CSP.
 * @param {vscode.Webview} webview
 * @param {vscode.Uri} extensionUri
 * @param {string} n
 */
function page(webview, extensionUri, n) {
  const cssUri = webview.asWebviewUri(vscode.Uri.joinPath(extensionUri, "webview", "graph.css"));
  const jsUri = webview.asWebviewUri(vscode.Uri.joinPath(extensionUri, "webview", "graph.js"));
  return `<!doctype html>
<html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src ${webview.cspSource} 'unsafe-inline'; script-src 'nonce-${n}';">
<meta name="viewport" content="width=device-width, initial-scale=1">
<link rel="stylesheet" href="${cssUri}">
<style id="graph-style"></style></head>
<body>
<div id="bar">
  <button id="back" title="Back" disabled>←</button>
  <span id="modes"><button data-view="package" title="The contracts of this file's package">Package</button><button data-view="system" title="The whole project, a box per package">System</button><button data-view="flow" title="What happens to one thing as people use the screens">Flow</button></span>
  <select id="subject" title="What to follow"></select>
  <span id="path"></span>
  <span id="stale" title="There are syntax errors: this is the last map drawn without them">stale</span>
  <button id="findings" hidden title="Show findings"></button>
  <button id="only-findings" hidden title="Filter graph to items with findings">Findings</button>
  <span class="grow"></span>
  <span id="search-wrap"><input id="search" type="search" placeholder="Filter (/)…" aria-label="Filter graph"><span id="search-count"></span></span>
  <button id="pin" title="Pin graph to current view">Pin</button>
  <button id="out" title="Zoom out (−)">−</button><span id="zoom" title="Zoom (1: actual size)">100%</span><button id="in" title="Zoom in (+)">+</button>
  <button id="fit" title="Fit the whole map (0)">Fit</button>
</div>
<div id="findings-drawer">
  <div id="findings-head"><span id="findings-title">Findings</span><span class="grow"></span><button id="findings-close" title="Close findings">×</button></div>
  <div id="findings-list"></div>
</div>
<div id="msg">Open an .assay file to see the contracts of its package.</div>
<div id="port" tabindex="0"><div id="view"></div></div>
<div id="promises">
  <div id="phead">
    <button id="ptitle" title="Show or hide details"><span id="pmark">▾</span><span id="pname"></span></button>
    <button id="popen" hidden title="Open declaration in editor">Open ↗</button>
  </div>
  <div id="ptable"></div>
</div>
<script nonce="${n}" src="${jsUri}"></script>
</body></html>`;
}

module.exports = { GraphPanel };
