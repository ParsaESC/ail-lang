"use strict";

const vscode = require("vscode");
const cp = require("child_process");

let client = null;
let serverProc = null;

function activate(context) {
  const cfg = vscode.workspace.getConfiguration("ail.server");
  const command = cfg.get("path", "ailc-rs");
  const args = cfg.get("args", ["lsp"]);

  try {
    const { LanguageClient, TransportKind } = require("vscode-languageclient/node");
    const serverOptions = {
      command,
      args,
      transport: TransportKind.stdio,
    };
    const clientOptions = {
      documentSelector: [{ scheme: "file", language: "ail" }],
    };
    client = new LanguageClient("ailc-lsp", "AIL Language Server", serverOptions, clientOptions);
    client.start();
    context.subscriptions.push(client);
  } catch (_err) {
    // Fallback when vscode-languageclient is not installed: verify binary availability cleanly
    serverProc = cp.spawn(command, args, { stdio: "pipe" });
    serverProc.on("error", (err) => {
      vscode.window.showWarningMessage(`AIL LSP ('${command} lsp') failed to start: ${err.message}`);
    });
    context.subscriptions.push({
      dispose: () => {
        if (serverProc && !serverProc.killed) {
          serverProc.kill();
        }
      },
    });
  }
}

function deactivate() {
  if (client) {
    return client.stop();
  }
  if (serverProc && !serverProc.killed) {
    serverProc.kill();
  }
  return undefined;
}

module.exports = { activate, deactivate };
