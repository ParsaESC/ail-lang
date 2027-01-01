"use strict";
/* Launch-logic smoke test: stubs `vscode` and `vscode-languageclient/node`
 * via Module._load, so it runs under plain node (`npm test`), no VS Code. */
const assert = require("node:assert");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const Module = require("node:module");

const extPath = path.join(__dirname, "..", "extension.js");
const realLoad = Module._load;
let stubs = {};

Module._load = function (request, ...rest) {
  if (Object.prototype.hasOwnProperty.call(stubs, request)) {
    const s = stubs[request];
    if (s instanceof Error) throw s;
    return s;
  }
  return realLoad.call(this, request, ...rest);
};

function loadExtension({ settings, clientStub }) {
  const warnings = [];
  const commandHandlers = {};
  const terminals = [];
  stubs = {
    vscode: {
      Uri: {
        parse: (s) => ({
          scheme: "file",
          fsPath: decodeURIComponent(s.replace(/^file:\/\//, "")),
          toString: () => s,
        }),
      },
      commands: {
        registerCommand: (id, handler) => {
          commandHandlers[id] = handler;
          return { dispose: () => delete commandHandlers[id] };
        },
      },
      workspace: {
        textDocuments: [],
        getConfiguration: () => ({
          get: (key, dflt) => (key in settings ? settings[key] : dflt),
        }),
      },
      window: {
        activeTextEditor: undefined,
        showWarningMessage: (m) => warnings.push(m),
        createTerminal: (name) => {
          const term = {
            name,
            exitStatus: undefined,
            sent: [],
            shown: false,
            show() { this.shown = true; },
            sendText(t) { this.sent.push(t); },
          };
          terminals.push(term);
          return term;
        },
      },
    },
    "vscode-languageclient/node": clientStub,
  };
  delete require.cache[extPath];
  const ext = require(extPath);
  const context = { subscriptions: [] };
  return { ext, context, warnings, commandHandlers, terminals };
}

const tick = () => new Promise((r) => setTimeout(r, 30));

(async () => {
  // 1. Happy path: LanguageClient constructed with configured command/args.
  let ctorArgs = null;
  let stopped = false;
  class FakeClient {
    constructor(...a) { ctorArgs = a; }
    start() { return Promise.resolve(); }
    stop() { stopped = true; return Promise.resolve(); }
  }
  {
    const { ext, context, warnings } = loadExtension({
      settings: { path: "/opt/ail/ailc-rs", args: ["lsp"] },
      clientStub: { LanguageClient: FakeClient, TransportKind: { stdio: 0 } },
    });
    ext.activate(context);
    assert.strictEqual(ctorArgs[0], "ailc-lsp");
    assert.deepStrictEqual(ctorArgs[2], { command: "/opt/ail/ailc-rs", args: ["lsp"], transport: 0 });
    assert.deepStrictEqual(ctorArgs[3].documentSelector, [{ scheme: "file", language: "ail" }]);
    assert.strictEqual(context.subscriptions.length, 3); // 2 commands + client/fallback
    await ext.deactivate();
    assert.strictEqual(stopped, true);
    assert.deepStrictEqual(warnings, []);
    console.log("ok 1 - LanguageClient launch options + deactivate");
  }

  // 2. Defaults: bare `ailc-rs` on PATH, args ["lsp"].
  {
    const { ext, context } = loadExtension({
      settings: {},
      clientStub: { LanguageClient: FakeClient, TransportKind: { stdio: 0 } },
    });
    ext.activate(context);
    assert.strictEqual(ctorArgs[2].command, "ailc-rs");
    assert.deepStrictEqual(ctorArgs[2].args, ["lsp"]);
    await ext.deactivate();
    console.log("ok 2 - default ail.server.path/args");
  }

  // 3. Missing binary: start() rejection becomes a warning, not a crash.
  class FailingClient {
    start() { return Promise.reject(new Error("spawn ailc-rs ENOENT")); }
    stop() { return Promise.resolve(); }
  }
  {
    const { ext, context, warnings } = loadExtension({
      settings: {},
      clientStub: { LanguageClient: FailingClient, TransportKind: { stdio: 0 } },
    });
    ext.activate(context);
    await tick();
    assert.strictEqual(warnings.length, 1);
    assert.match(warnings[0], /ailc-rs lsp.*ENOENT/);
    assert.match(warnings[0], /ail\.server\.path/);
    await ext.deactivate();
    console.log("ok 3 - missing binary warns with ail.server.path hint");
  }

  // 4. Fallback (no vscode-languageclient): spawns, dispose kills the child.
  {
    const marker = path.join(os.tmpdir(), `ail-ext-smoke-${process.pid}.pid`);
    const script =
      `require("fs").writeFileSync(${JSON.stringify(marker)}, String(process.pid));` +
      "setTimeout(() => {}, 30000);";
    const { ext, context, warnings } = loadExtension({
      settings: { path: process.execPath, args: ["-e", script] },
      clientStub: new Error("Cannot find module 'vscode-languageclient/node'"),
    });
    ext.activate(context);
    for (let i = 0; i < 100 && !fs.existsSync(marker); i++) await tick();
    const pid = Number(fs.readFileSync(marker, "utf8"));
    assert.ok(pid > 0, "fallback child wrote its pid");
    process.kill(pid, 0); // alive
    assert.strictEqual(context.subscriptions.length, 3); // 2 commands + client/fallback
    context.subscriptions[2].dispose(); // fallback child disposer
    let dead = false;
    for (let i = 0; i < 100 && !dead; i++) {
      await tick();
      try { process.kill(pid, 0); } catch { dead = true; }
    }
    assert.ok(dead, "dispose killed the fallback child");
    assert.deepStrictEqual(warnings, []);
    fs.unlinkSync(marker);
    console.log("ok 4 - require-fallback spawn + dispose kill");
  }

  // 5. Fallback with a missing binary: spawn error becomes a warning.
  {
    const { ext, context, warnings } = loadExtension({
      settings: { path: "/nonexistent/ailc-rs-xyz", args: ["lsp"] },
      clientStub: new Error("Cannot find module 'vscode-languageclient/node'"),
    });
    ext.activate(context);
    await tick();
    assert.strictEqual(warnings.length, 1);
    assert.match(warnings[0], /failed to start/);
    ext.deactivate();
    console.log("ok 5 - fallback missing-binary warning");
  }

  // 6. Code-lens commands: registered, and invoking them with the LSP
  // URI-string argument runs `ailc-rs run|test <file>` (shell-quoted)
  // in one reused terminal.
  {
    const { ext, context, warnings, commandHandlers, terminals } =
      loadExtension({
        settings: { path: "/opt/ail/ailc-rs", args: ["lsp"] },
        clientStub: { LanguageClient: FakeClient, TransportKind: { stdio: 0 } },
      });
    ext.activate(context);
    assert.strictEqual(typeof commandHandlers["ail.runFile"], "function");
    assert.strictEqual(typeof commandHandlers["ail.runTests"], "function");
    await commandHandlers["ail.runFile"]("file:///tmp/my%20proj/main.ail");
    await commandHandlers["ail.runTests"]("file:///tmp/my%20proj/main.ail");
    assert.strictEqual(terminals.length, 1, "terminal is reused");
    assert.deepStrictEqual(terminals[0].sent, [
      "'/opt/ail/ailc-rs' run '/tmp/my proj/main.ail'",
      "'/opt/ail/ailc-rs' test '/tmp/my proj/main.ail'",
    ]);
    // No argument and no active editor: warning, no terminal command.
    await commandHandlers["ail.runFile"](undefined);
    assert.strictEqual(warnings.length, 1);
    assert.match(warnings[0], /open a saved \.ail file/);
    assert.strictEqual(terminals[0].sent.length, 2);
    await ext.deactivate();
    console.log("ok 6 - ail.runFile/ail.runTests code-lens commands");
  }

  console.log("launch-smoke: all 6 scenarios passed");
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
