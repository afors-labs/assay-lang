// @ts-check
// Starts the Assay language server. Highlighting works without it.
const vscode = require("vscode");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { LanguageClient } = require("vscode-languageclient/node");
const { GraphPanel } = require("./graph");

/** @type {LanguageClient | undefined} */
let client;

function findServer(context) {
  const configured = vscode.workspace.getConfiguration("assay").get("server.path");
  const exe = process.platform === "win32" ? "assay-lsp.exe" : "assay-lsp";
  if (typeof configured === "string") {
    const trimmed = configured.trim();
    if (trimmed && !trimmed.includes("/") && !trimmed.includes("\\")) {
      return trimmed; // bare command name: rely on PATH
    }
  }
  const candidates = [
    typeof configured === "string" ? configured.trim() : "",
    path.join(context.extensionPath, "server", exe),
    path.join(os.homedir(), ".cargo", "bin", exe),
  ].filter(Boolean);
  for (const c of candidates) {
    if (fs.existsSync(c)) {
      if (c.startsWith(context.extensionPath) && process.platform !== "win32") {
        try { fs.chmodSync(c, 0o755); } catch (_) {}
      }
      return c;
    }
  }
  return exe; // rely on PATH
}

async function start(context) {
  const command = findServer(context);
  const next = new LanguageClient(
    "assay",
    "Assay",
    { command, args: [] },
    {
      documentSelector: [{ scheme: "file", language: "assay" }],
      synchronize: { fileEvents: vscode.workspace.createFileSystemWatcher("**/{*.assay,assay.toml}") },
    }
  );
  client = next;
  try {
    await next.start();
  } catch (e) {
    if (client === next) client = undefined;
    vscode.window.showWarningMessage(
      `Assay language server could not start (${command}). Highlighting still works. Set "assay.server.path" or run: cargo install --path crates/assay-lsp`
    );
  }
}

async function activate(context) {
  context.subscriptions.push(
    vscode.commands.registerCommand("assay.restartServer", async () => {
      if (client) {
        const prev = client;
        client = undefined;
        await prev.stop();
      }
      await start(context);
      if (GraphPanel.current) GraphPanel.current.refresh();
    }),
    vscode.commands.registerCommand("assay.showGraph", () => GraphPanel.show(() => client, context.extensionUri))
  );
  await start(context);
}

async function deactivate() {
  if (GraphPanel.current) GraphPanel.current.panel.dispose();
  if (client) {
    const prev = client;
    client = undefined;
    await prev.stop();
  }
}

module.exports = { activate, deactivate };
