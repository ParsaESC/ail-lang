"use strict";

const vscode = require("vscode");
const cp = require("child_process");

let client = null;
let serverProc = null;
let ailTerminal = null;

// Quote one argument for the integrated terminal's shell. POSIX shells
// and PowerShell both accept single-quoted strings; they differ only in
// how an embedded single quote is escaped.
function shellQuote(value) {
  if (process.platform === "win32") {
    return `'${String(value).replace(/'/g, "''")}'`;
  }
  return `'${String(value).replace(/'/g, `'\\''`)}'`;
}

// Resolve the file a run/test command should act on: the code-lens
// argument (a URI string from the LSP server), a vscode.Uri (command
// palette / menu), or the active editor. Returns a vscode.Uri or null.
function targetUri(arg) {
  if (typeof arg === "string" && arg) {
    try {
      return vscode.Uri.parse(arg);
    } catch (_err) {
      return null;
    }
  }
  if (arg && typeof arg === "object" && typeof arg.fsPath === "string") {
    return arg;
  }
  const editor = vscode.window.activeTextEditor;
  return editor ? editor.document.uri : null;
}

// `ail.runFile` / `ail.runTests`: run `ailc-rs run|test <file>` in a
// reused integrated terminal, using the same binary as the language
// server (`ail.server.path`, read at invocation time). A dirty open
// document is saved first so the CLI never runs stale on-disk text.
// `ailc-rs test` runs every @test/@prop in the file (the CLI has no
// per-test filter), which the command/lens titles state plainly.
async function runInTerminal(subcommand, arg) {
  const uri = targetUri(arg);
  if (!uri || uri.scheme !== "file") {
    vscode.window.showWarningMessage(
      "AIL: open a saved .ail file first (run/test need a file on disk)."
    );
    return;
  }
  const open = (vscode.workspace.textDocuments || []).find(
    (d) => d.uri && d.uri.toString() === uri.toString()
  );
  if (open && open.isDirty) {
    await open.save();
  }
  const command = vscode.workspace
    .getConfiguration("ail.server")
    .get("path", "ailc-rs");
  if (!ailTerminal || ailTerminal.exitStatus !== undefined) {
    ailTerminal = vscode.window.createTerminal("AIL");
  }
  ailTerminal.show();
  ailTerminal.sendText(
    `${shellQuote(command)} ${subcommand} ${shellQuote(uri.fsPath)}`
  );
}

function activate(context) {
  const cfg = vscode.workspace.getConfiguration("ail.server");
  const command = cfg.get("path", "ailc-rs");
  const args = cfg.get("args", ["lsp"]);

  // Run/test commands work whether or not the language client starts.
  context.subscriptions.push(
    vscode.commands.registerCommand("ail.runFile", (arg) =>
      runInTerminal("run", arg)
    ),
    vscode.commands.registerCommand("ail.runTests", (arg) =>
      runInTerminal("test", arg)
    )
  );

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
    // The compiler binary is installed separately (not bundled); surface a
    // clear hint instead of an unhandled rejection when it is missing.
    Promise.resolve(client.start()).catch((err) => {
      vscode.window.showWarningMessage(
        `AIL LSP ('${command} ${args.join(" ")}') failed to start: ${err && err.message ? err.message : err}. ` +
          "Install ailc-rs and/or set `ail.server.path` to the binary."
      );
    });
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
