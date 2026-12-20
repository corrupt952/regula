use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct LspClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl LspClient {
    fn spawn() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_regula"))
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn regula lsp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        Self { child, stdin, stdout }
    }

    fn send(&mut self, msg: &Value) {
        let body = serde_json::to_vec(msg).expect("serialize");
        write!(self.stdin, "Content-Length: {}\r\n\r\n", body.len()).expect("header");
        self.stdin.write_all(&body).expect("body");
        self.stdin.flush().expect("flush");
    }

    fn recv(&mut self) -> Value {
        let mut content_length = None;
        let mut line = String::new();
        loop {
            line.clear();
            let n = self.stdout.read_line(&mut line).expect("read header");
            assert!(n > 0, "unexpected EOF from regula lsp");
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((name, val)) = trimmed.split_once(':')
                && name.trim().eq_ignore_ascii_case("Content-Length")
            {
                content_length = Some(val.trim().parse::<usize>().expect("valid length"));
            }
        }
        let len = content_length.expect("Content-Length header");
        let mut body = vec![0u8; len];
        std::io::Read::read_exact(&mut self.stdout, &mut body).expect("read body");
        serde_json::from_slice(&body).expect("valid JSON response")
    }

    fn wait(mut self) -> i32 {
        self.child.wait().expect("wait").code().unwrap_or(-1)
    }

    fn wait_with_stderr(mut self) -> (i32, String) {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut self.child.stderr.take().expect("stderr"), &mut text).expect("read stderr");
        (self.wait(), text)
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("regula-lsp-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn lsp_binary_supports_incremental_pull_code_actions_config_reload_and_errors() {
    let dir = temp_dir("full");
    let swift_path = dir.join("Sample.swift");
    let unopened_path = dir.join("Other.swift");
    std::fs::write(&swift_path, "let x = foo as! Int\n").expect("write Sample.swift");
    std::fs::write(&unopened_path, "let y = bar as! String\n").expect("write Other.swift");

    let root_uri = format!("file://{}", dir.display());
    let file_uri = format!("file://{}", swift_path.display());
    let other_uri = format!("file://{}", unopened_path.display());

    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": root_uri}}));
    let init = client.recv();
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["capabilities"]["positionEncoding"], "utf-16");

    client.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {
            "textDocument": {
                "uri": file_uri,
                "languageId": "swift",
                "version": 1,
                "text": "let x = foo as! Int\n",
            }
        }
    }));
    let open_pub = client.recv();
    assert_eq!(open_pub["method"], "textDocument/publishDiagnostics");
    let open_diags = open_pub["params"]["diagnostics"].as_array().expect("diags");
    assert!(open_diags.iter().any(|d| d["code"] == "no-force-cast"));

    // Pull diagnostic: full then unchanged with previousResultId.
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "textDocument/diagnostic",
        "params": {"textDocument": {"uri": file_uri}}
    }));
    let pull_full = client.recv();
    assert_eq!(pull_full["result"]["kind"], "full");
    let result_id = pull_full["result"]["resultId"].as_str().expect("resultId").to_string();

    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "textDocument/diagnostic",
        "params": {"textDocument": {"uri": file_uri}, "previousResultId": result_id}
    }));
    let pull_unchanged = client.recv();
    assert_eq!(pull_unchanged["result"]["kind"], "unchanged");

    // Pull diagnostic on an unopened file on disk (AI agent workflow).
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "textDocument/diagnostic",
        "params": {"textDocument": {"uri": other_uri}}
    }));
    let pull_unopened = client.recv();
    assert_eq!(pull_unopened["result"]["kind"], "full");
    assert!(pull_unopened["result"]["items"].as_array().expect("items").iter().any(|d| d["code"] == "no-force-cast"));

    // Incremental didChange replacing `as!` with `as?` and adding a fixable `if (flag)`.
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didChange",
        "params": {
            "textDocument": {"uri": file_uri, "version": 2},
            "contentChanges": [{
                "range": {"start": {"line": 0, "character": 12}, "end": {"line": 0, "character": 15}},
                "text": "as?"
            }, {
                "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 0}},
                "text": "func f(_ flag: Bool) { if (flag) { return } }\n"
            }]
        }
    }));
    let inc_pub = client.recv();
    let inc_diags = inc_pub["params"]["diagnostics"].as_array().expect("inc diags");
    assert!(!inc_diags.iter().any(|d| d["code"] == "no-force-cast"));
    assert!(inc_diags.iter().any(|d| d["code"] == "control-statement-parens"));

    // CodeAction with `only: ["source.fixAll"]` returns only source.fixAll.regula.
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "textDocument/codeAction",
        "params": {
            "textDocument": {"uri": file_uri},
            "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 45}},
            "context": {"only": ["source.fixAll"], "diagnostics": []}
        }
    }));
    let ca_fix_all = client.recv();
    let actions = ca_fix_all["result"].as_array().expect("actions");
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0]["kind"], "source.fixAll.regula");

    // QuickFix codeAction includes both actual fix and suppress-next-line action.
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 51,
        "method": "textDocument/codeAction",
        "params": {
            "textDocument": {"uri": file_uri},
            "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 45}},
            "context": {"only": ["quickfix"], "diagnostics": []}
        }
    }));
    let ca_qf = client.recv();
    let qf_actions = ca_qf["result"].as_array().expect("qf actions");
    assert!(
        qf_actions.iter().any(|a| a["title"] == "Suppress [control-statement-parens] on this line"),
        "{qf_actions:?}"
    );

    // DocumentSymbol returns hierarchical declarations for the file.
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 52,
        "method": "textDocument/documentSymbol",
        "params": {"textDocument": {"uri": file_uri}}
    }));
    let sym_resp = client.recv();
    let syms = sym_resp["result"].as_array().expect("symbols");
    assert!(syms.iter().any(|s| s["name"] == "f" && s["kind"] == 12), "{syms:?}");

    // Workspace pull diagnostics returns diagnostics for all workspace files.
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 53,
        "method": "workspace/diagnostic",
        "params": {"previousResultIds": []}
    }));
    let ws_diag = client.recv();
    let ws_items = ws_diag["result"]["items"].as_array().expect("ws items");
    assert_eq!(ws_items.len(), 2, "{ws_items:?}");

    // Config reload via workspace/didChangeWatchedFiles disables control-statement-parens and republishes.
    std::fs::write(dir.join("regula.toml"), "[norms.control-statement-parens]\nenabled = false\n").expect("write toml");
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "workspace/didChangeWatchedFiles",
        "params": {"changes": [{"uri": format!("file://{}/regula.toml", dir.display()), "type": 1}]}
    }));
    let reloaded_pub = client.recv();
    assert_eq!(reloaded_pub["method"], "textDocument/publishDiagnostics");
    let reloaded_diags = reloaded_pub["params"]["diagnostics"].as_array().expect("reloaded diags");
    assert!(!reloaded_diags.iter().any(|d| d["code"] == "control-statement-parens"), "{reloaded_diags:?}");

    // Unknown method returns JSON-RPC MethodNotFound (-32601).
    client.send(&json!({"jsonrpc": "2.0", "id": 6, "method": "textDocument/unknownMethod", "params": {}}));
    let err = client.recv();
    assert_eq!(err["id"], 6);
    assert_eq!(err["error"]["code"], -32601);

    client.send(&json!({"jsonrpc": "2.0", "id": 7, "method": "shutdown"}));
    assert_eq!(client.recv()["id"], 7);
    client.send(&json!({"jsonrpc": "2.0", "method": "exit"}));
    assert_eq!(client.wait(), 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lsp_binary_reports_a_failing_lua_norm_as_a_diagnostic() {
    let dir = temp_dir("failing-norm");
    std::fs::write(dir.join("regula.toml"), "builtins = false\nlua = [\"n.lua\"]\n").expect("write regula.toml");
    std::fs::write(dir.join("n.lua"), "regula.norm { id = \"boom\", check = function(file) error(\"boom\") end }\n")
        .expect("write n.lua");
    let swift_path = dir.join("A.swift");
    std::fs::write(&swift_path, "let a = 1\n").expect("write A.swift");

    let mut client = LspClient::spawn();
    let root_uri = format!("file://{}", dir.display());
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": root_uri}}));
    client.recv();
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {"uri": format!("file://{}", swift_path.display()), "languageId": "swift", "version": 1, "text": "let a = 1\n"}}
    }));
    let published = client.recv();
    let diagnostics = published["params"]["diagnostics"].as_array().expect("diagnostics");
    assert!(diagnostics.iter().any(|d| d["code"] == "regula" && d["severity"] == 1), "{published}");
}

#[test]
fn lsp_binary_serves_a_lua_norm_of_a_built_in_id_with_the_built_in() {
    let dir = temp_dir("shadowed-norm");
    std::fs::write(dir.join("regula.toml"), "lua = [\"n.lua\"]\n").expect("write regula.toml");
    std::fs::write(
        dir.join("n.lua"),
        "regula.norm { id = \"duplicate-imports\", check = function(file) file:report { start = 0, finish = 0, message = \"LUA COPY\" } end }\n",
    )
    .expect("write n.lua");
    let text = "import Foundation\nimport Foundation\n";
    let swift_path = dir.join("A.swift");
    std::fs::write(&swift_path, text).expect("write A.swift");

    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": format!("file://{}", dir.display())}}));
    client.recv();
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {"uri": format!("file://{}", swift_path.display()), "languageId": "swift", "version": 1, "text": text}}
    }));
    let published = client.recv();

    let diagnostics = published["params"]["diagnostics"].as_array().expect("diagnostics");
    assert!(diagnostics.iter().any(|d| d["code"] == "duplicate-imports"), "{published}");
    assert!(diagnostics.iter().all(|d| d["message"] != "LUA COPY"), "{published}");
}

struct Served {
    published: Value,
    pulled: Value,
    reloaded: Value,
    code: i32,
    stderr: String,
}

fn serve_reload_and_exit(dir: &std::path::Path, text: &str) -> Served {
    let swift_uri = format!("file://{}", dir.join("A.swift").display());
    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": format!("file://{}", dir.display())}}));
    client.recv();
    client.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {"uri": swift_uri, "languageId": "swift", "version": 1, "text": text}}
    }));
    let published = client.recv();
    client.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/diagnostic", "params": {"textDocument": {"uri": swift_uri}}}));
    let pulled = client.recv();
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "workspace/didChangeWatchedFiles",
        "params": {"changes": [{"uri": format!("file://{}", dir.join("regula.toml").display()), "type": 2}]}
    }));
    let reloaded = client.recv();
    client.send(&json!({"jsonrpc": "2.0", "id": 3, "method": "shutdown"}));
    assert_eq!(client.recv()["id"], 3);
    client.send(&json!({"jsonrpc": "2.0", "method": "exit"}));
    let (code, stderr) = client.wait_with_stderr();
    Served { published, pulled, reloaded, code, stderr }
}

#[test]
fn lsp_binary_with_a_lua_norm_of_a_built_in_id_publishes_the_built_in_diagnostics_and_warns_once() {
    let text = "import Foundation\nimport Foundation\n";
    let copy = "regula.norm { id = \"duplicate-imports\", severity = \"error\", check = function(file) file:report { start = 0, finish = 0, message = \"LUA COPY\" } end }\n";
    let dir = temp_dir("shadowed-built-in");
    std::fs::write(dir.join("regula.toml"), "lua = [\"n.lua\"]\n").expect("write regula.toml");
    std::fs::write(dir.join("n.lua"), copy).expect("write n.lua");
    std::fs::write(dir.join("A.swift"), text).expect("write A.swift");
    let control = temp_dir("shadowed-built-in-control");
    std::fs::write(control.join("regula.toml"), "").expect("write regula.toml");
    std::fs::write(control.join("A.swift"), text).expect("write A.swift");

    let served = serve_reload_and_exit(&dir, text);
    let alone = serve_reload_and_exit(&control, text);

    let expected = json!([{
        "code": "duplicate-imports",
        "message": "Remove this duplicate import of `Foundation`.",
        "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 17}},
        "severity": 2,
        "source": "regula"
    }]);
    assert_eq!(served.published["params"]["diagnostics"], expected, "{}", served.published);
    assert_eq!(served.published["params"]["diagnostics"], alone.published["params"]["diagnostics"]);
    assert_eq!(served.pulled["result"]["items"], expected, "{}", served.pulled);
    assert_eq!(served.pulled["result"]["items"], alone.pulled["result"]["items"]);
    assert_eq!(served.reloaded["params"]["diagnostics"], expected, "{}", served.reloaded);
    assert_eq!(served.reloaded["params"]["diagnostics"], alone.reloaded["params"]["diagnostics"]);
    let lua = dir.canonicalize().expect("canonical").join("n.lua");
    assert_eq!(
        served.stderr,
        format!(
            "regula: the Lua norm \"duplicate-imports\" in {} has the id of a built-in norm, which takes its place and runs only when it is enabled; rename the Lua norm or remove it from {}\n",
            lua.display(),
            lua.display()
        )
    );
    assert_eq!(alone.stderr, "");
    assert_eq!(served.code, 0);
    assert_eq!(alone.code, 0);

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&control);
}

#[test]
fn lsp_binary_with_an_option_only_the_skipped_lua_norm_declares_warns_once_across_a_reload() {
    let text = "import Foundation\nimport Foundation\n";
    let copy = "regula.norm { id = \"duplicate-imports\", options = { word = \"string\" }, check = function(file) file:report { start = 0, finish = 0, message = \"LUA COPY\" } end }\n";
    let dir = temp_dir("shadowed-option");
    std::fs::write(dir.join("regula.toml"), "lua = [\"n.lua\"]\n\n[norms.duplicate-imports]\nword = \"x\"\n")
        .expect("write regula.toml");
    std::fs::write(dir.join("n.lua"), copy).expect("write n.lua");
    std::fs::write(dir.join("A.swift"), text).expect("write A.swift");

    let served = serve_reload_and_exit(&dir, text);

    let lua = dir.canonicalize().expect("canonical").join("n.lua");
    assert_eq!(served.reloaded["params"]["diagnostics"][0]["code"], "duplicate-imports", "{}", served.reloaded);
    assert_eq!(
        served.stderr,
        format!(
            "regula: the Lua norm \"duplicate-imports\" in {path} has the id of a built-in norm, which takes its place and runs only when it is enabled; rename the Lua norm or remove it from {path}\n\
             regula: regula.toml: norms.duplicate-imports: word is an option of the skipped Lua norm \"duplicate-imports\" in {path}, not of the built-in norm, so it is left out\n",
            path = lua.display()
        )
    );
    assert_eq!(served.code, 0);

    let _ = std::fs::remove_dir_all(&dir);
}

fn open_and_fix_all(dir: &std::path::Path, name: &str, text: &str) -> (Value, Value) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&path, text).expect("write swift");
    let uri = format!("file://{}", path.display());
    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": format!("file://{}", dir.display())}}));
    client.recv();
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {"uri": uri, "languageId": "swift", "version": 1, "text": text}}
    }));
    let published = client.recv();
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "textDocument/codeAction",
        "params": {
            "textDocument": {"uri": uri},
            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
            "context": {"only": ["source.fixAll"], "diagnostics": []}
        }
    }));
    (published, client.recv())
}

#[test]
fn lsp_binary_leaves_an_excluded_file_alone() {
    let dir = temp_dir("excluded");
    std::fs::write(dir.join("regula.toml"), "exclude = [\"Generated/**\"]\n").expect("write regula.toml");

    let (published, actions) = open_and_fix_all(&dir, "Generated/A.swift", "fileprivate let x = foo as! Int\n");

    assert_eq!(published["params"]["diagnostics"], json!([]), "{published}");
    assert_eq!(actions["result"], json!([]), "{actions}");
}

#[test]
fn lsp_binary_refuses_requests_after_shutdown() {
    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}));
    client.recv();
    client.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "shutdown"}));
    client.recv();
    client.send(&json!({"jsonrpc": "2.0", "id": 3, "method": "textDocument/documentSymbol", "params": {"textDocument": {"uri": "file:///nowhere/A.swift"}}}));

    let refused = client.recv();
    client.send(&json!({"jsonrpc": "2.0", "method": "exit"}));

    assert_eq!(refused["id"], 3, "{refused}");
    assert_eq!(refused["error"]["code"], -32600, "{refused}");
    assert_eq!(client.wait(), 0);
}

#[test]
fn lsp_binary_answers_unchanged_to_a_workspace_pull_with_the_last_result_ids() {
    let dir = temp_dir("workspace-unchanged");
    std::fs::write(dir.join("regula.toml"), "[norms.fileprivate-at-file-scope]\nenabled = true\n").expect("write");
    std::fs::write(dir.join("A.swift"), "fileprivate let x = 1\n").expect("write A.swift");
    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": format!("file://{}", dir.display())}}));
    client.recv();
    client.send(
        &json!({"jsonrpc": "2.0", "id": 2, "method": "workspace/diagnostic", "params": {"previousResultIds": []}}),
    );
    let first = client.recv();
    let item = first["result"]["items"][0].clone();
    let previous = json!([{"uri": item["uri"], "value": item["resultId"]}]);
    client.send(&json!({"jsonrpc": "2.0", "id": 3, "method": "workspace/diagnostic", "params": {"previousResultIds": previous}}));
    let second = client.recv();
    std::fs::write(dir.join("A.swift"), "fileprivate let y = 2\n").expect("rewrite A.swift");
    client.send(&json!({"jsonrpc": "2.0", "id": 4, "method": "workspace/diagnostic", "params": {"previousResultIds": previous}}));
    let third = client.recv();

    assert_eq!(item["kind"], "full", "{first}");
    assert_eq!(second["result"]["items"][0]["kind"], "unchanged", "{second}");
    assert_eq!(second["result"]["items"][0]["resultId"], item["resultId"], "{second}");
    assert_eq!(third["result"]["items"][0]["kind"], "full", "{third}");
}

#[test]
fn lsp_binary_says_so_when_a_changed_configuration_cannot_be_read() {
    let dir = temp_dir("broken-reload");
    std::fs::write(dir.join("regula.toml"), "").expect("write regula.toml");
    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": format!("file://{}", dir.display())}}));
    client.recv();
    client.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
    std::fs::write(dir.join("regula.toml"), "include = 1\n").expect("break regula.toml");
    client.send(&json!({"jsonrpc": "2.0", "method": "workspace/didChangeWatchedFiles", "params": {"changes": []}}));
    client.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "shutdown"}));

    let mut before = Vec::new();
    loop {
        let message = client.recv();
        if message["id"] == 2 {
            break;
        }
        before.push(message);
    }

    assert!(
        before.iter().any(|message| message["method"] == "window/showMessage" && message["params"]["type"] == 1),
        "{before:?}"
    );
}

#[test]
fn lsp_binary_applies_a_ranged_change_on_crlf_text_and_clamps_a_column_past_the_line() {
    let dir = temp_dir("crlf-change");
    std::fs::write(dir.join("regula.toml"), "[norms.fileprivate-at-file-scope]\nenabled = true\n").expect("write");
    let path = dir.join("A.swift");
    let uri = format!("file://{}", path.display());
    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": format!("file://{}", dir.display())}}));
    client.recv();
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {"uri": uri, "languageId": "swift", "version": 1, "text": "let a = 1\rlet b = 2\r\nfileprivate let c = 3\r\n"}}
    }));
    client.recv();
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didChange",
        "params": {
            "textDocument": {"uri": uri, "version": 2},
            "contentChanges": [{"range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 99}}, "text": "fileprivate let b = 2"}]
        }
    }));

    let published = client.recv();

    let diagnostics = published["params"]["diagnostics"].as_array().expect("diagnostics");
    let starts: Vec<&Value> = diagnostics.iter().map(|diagnostic| &diagnostic["range"]["start"]).collect();
    assert_eq!(starts, [&json!({"line": 1, "character": 0}), &json!({"line": 2, "character": 0})], "{published}");
}

#[test]
fn lsp_binary_leaves_a_generated_file_alone() {
    let dir = temp_dir("generated");
    std::fs::write(
        dir.join("regula.toml"),
        "generated = [\"@generated\"]\n\n[norms.fileprivate-at-file-scope]\nenabled = true\n",
    )
    .expect("write regula.toml");

    let (published, actions) = open_and_fix_all(&dir, "A.swift", "// @generated\nfileprivate let x = 1\n");

    assert_eq!(published["params"]["diagnostics"], json!([]), "{published}");
    assert_eq!(actions["result"], json!([]), "{actions}");
}

#[test]
fn lsp_binary_reads_the_settings_whatever_the_spelling_of_the_root() {
    let dir = temp_dir("root-spelling");
    std::fs::create_dir_all(dir.join("src")).expect("mkdir src");
    std::fs::write(
        dir.join("regula.toml"),
        "exclude = [\"Sources/**\"]\n\n[norms.fileprivate-at-file-scope]\nenabled = true\n",
    )
    .expect("write regula.toml");
    let path = dir.join("Sources/A.swift");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    let text = "fileprivate let x = 1\n";
    std::fs::write(&path, text).expect("write swift");
    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": format!("file://{}/src/..", dir.display())}}));
    client.recv();
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {"uri": format!("file://{}", path.display()), "languageId": "swift", "version": 1, "text": text}}
    }));

    let published = client.recv();

    assert_eq!(published["params"]["diagnostics"], json!([]), "{published}");
}

#[test]
fn lsp_binary_reports_a_lua_norm_stopped_at_a_limit_without_a_suppression() {
    let dir = temp_dir("lua-limit");
    std::fs::write(dir.join("regula.toml"), "builtins = false\nlua = [\"n.lua\"]\nlua_timeout = 1\n").expect("write");
    std::fs::write(dir.join("n.lua"), "regula.norm { id = \"spin\", check = function(file) while true do end end }\n")
        .expect("write n.lua");
    let path = dir.join("A.swift");
    std::fs::write(&path, "let a = 1\n").expect("write A.swift");
    let uri = format!("file://{}", path.display());
    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": format!("file://{}", dir.display())}}));
    client.recv();
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {"uri": uri, "languageId": "swift", "version": 1, "text": "let a = 1\n"}}
    }));
    let published = client.recv();
    let diagnostics = published["params"]["diagnostics"].clone();
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "textDocument/codeAction",
        "params": {
            "textDocument": {"uri": uri},
            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
            "context": {"diagnostics": diagnostics}
        }
    }));

    let actions = client.recv();

    let found = published["params"]["diagnostics"].as_array().expect("diagnostics");
    assert!(
        found
            .iter()
            .any(|d| d["code"] == "regula"
                && d["message"] == "spin: stopped after running longer than 1 s (lua_timeout)"),
        "{published}"
    );
    assert_eq!(actions["result"], json!([]), "{actions}");
}

#[test]
fn lsp_binary_clears_the_documents_after_a_message_over_the_limit() {
    let dir = temp_dir("oversized");
    std::fs::write(dir.join("regula.toml"), "[norms.fileprivate-at-file-scope]\nenabled = true\n").expect("write");
    let path = dir.join("A.swift");
    std::fs::write(&path, "fileprivate let x = 1\n").expect("write A.swift");
    let uri = format!("file://{}", path.display());
    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": format!("file://{}", dir.display())}}));
    client.recv();
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {"uri": uri, "languageId": "swift", "version": 1, "text": "fileprivate let x = 1\n"}}
    }));
    client.recv();
    let size = 64 * 1024 * 1024 + 1;
    write!(client.stdin, "Content-Length: {size}\r\n\r\n").expect("header");
    let chunk = vec![b' '; 1024 * 1024];
    let mut left = size;
    while left > 0 {
        let take = left.min(chunk.len());
        client.stdin.write_all(&chunk[..take]).expect("body");
        left -= take;
    }
    client.stdin.flush().expect("flush");

    client.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/diagnostic", "params": {"textDocument": {"uri": uri}}}));
    let mut before = Vec::new();
    let pulled = loop {
        let message = client.recv();
        if message["id"] == 2 {
            break message;
        }
        before.push(message);
    };

    assert_eq!(before.len(), 2, "{before:?}");
    assert_eq!(before[0]["method"], "window/showMessage", "{before:?}");
    assert_eq!(before[1]["method"], "textDocument/publishDiagnostics", "{before:?}");
    assert_eq!(before[1]["params"]["diagnostics"], json!([]), "{before:?}");
    assert_eq!(pulled["result"]["items"], json!([]), "{pulled}");
}

#[test]
fn lsp_binary_leaves_a_file_outside_the_root_alone() {
    let dir = temp_dir("outside");
    let root = dir.join("root");
    std::fs::create_dir_all(&root).expect("mkdir root");
    std::fs::write(root.join("regula.toml"), "[norms.fileprivate-at-file-scope]\nenabled = true\n").expect("write");
    let path = dir.join("other/O.swift");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir other");
    let text = "fileprivate let x = 1\n";
    std::fs::write(&path, text).expect("write swift");
    let uri = format!("file://{}", path.display());
    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": format!("file://{}", root.display())}}));
    client.recv();
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {"uri": uri, "languageId": "swift", "version": 1, "text": text}}
    }));

    let published = client.recv();

    assert_eq!(published["params"]["diagnostics"], json!([]), "{published}");
}

#[test]
fn lsp_binary_follows_an_override_that_turns_a_fix_off() {
    let dir = temp_dir("fix-none");
    std::fs::write(
        dir.join("regula.toml"),
        "[norms.fileprivate-at-file-scope]\nenabled = true\n\n[[overrides]]\nfiles = [\"Sources/**\"]\n\n[overrides.norms.fileprivate-at-file-scope]\nfix = \"none\"\n",
    )
    .expect("write regula.toml");

    let (published, actions) = open_and_fix_all(&dir, "Sources/A.swift", "fileprivate let x = 1\n");

    let diagnostics = published["params"]["diagnostics"].as_array().expect("diagnostics");
    assert!(diagnostics.iter().any(|d| d["code"] == "fileprivate-at-file-scope"), "{published}");
    assert_eq!(actions["result"], json!([]), "{actions}");
}

#[test]
fn lsp_binary_answers_a_bad_body_with_a_parse_error_and_keeps_serving() {
    let mut client = LspClient::spawn();
    write!(client.stdin, "Content-Length: 5\r\n\r\n{{abc}}").expect("bad frame");
    client.stdin.flush().expect("flush");
    let error = client.recv();
    assert_eq!(error["id"], Value::Null);
    assert_eq!(error["error"]["code"], -32700);

    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "shutdown"}));
    assert_eq!(client.recv()["id"], 1);
    client.send(&json!({"jsonrpc": "2.0", "method": "exit"}));
    assert_eq!(client.wait(), 0);
}

#[test]
fn lsp_binary_exits_one_when_exit_arrives_without_shutdown() {
    let mut client = LspClient::spawn();
    client.send(&json!({"jsonrpc": "2.0", "method": "exit"}));
    assert_eq!(client.wait(), 1);
}

#[test]
fn lsp_binary_reloads_dependency_scan_needs_when_config_enables_norm() {
    let dir = temp_dir("reload-scan-needs");
    let dep = dir.join("DepPkg");
    let app = dir.join("App");
    std::fs::create_dir_all(dep.join("Sources/DepPkg")).expect("mkdir dep");
    std::fs::create_dir_all(app.join("Sources/App")).expect("mkdir app");
    std::fs::write(
        dep.join("Package.swift"),
        "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"DepPkg\", products: [.library(name: \"DepPkg\", targets: [\"DepPkg\"])], targets: [.target(name: \"DepPkg\")])\n",
    )
    .expect("write dep manifest");
    std::fs::write(
        dep.join("Sources/DepPkg/Dep.swift"),
        "public struct RemoteStore {\n    public let items: [Int]\n}\n",
    )
    .expect("write dep swift");
    std::fs::write(
        app.join("Package.swift"),
        "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"App\", dependencies: [.package(path: \"../DepPkg\")], targets: [.target(name: \"App\", dependencies: [\"DepPkg\"])])\n",
    )
    .expect("write app manifest");
    std::fs::write(app.join("regula.toml"), "builtins = false\n").expect("write initial regula.toml");
    let source_path = app.join("Sources/App/Holder.swift");
    let text = "import DepPkg\nfunc scan(_ store: RemoteStore, _ values: [Int]) -> Int {\n    var hits = 0\n    for v in values {\n        if store.items.contains(v) { hits += 1 }\n    }\n    return hits\n}\n";
    std::fs::write(&source_path, text).expect("write app swift");
    let uri = format!("file://{}", source_path.display());

    let mut client = LspClient::spawn();
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"rootUri": format!("file://{}", app.display())}
    }));
    client.recv();
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {"uri": uri, "languageId": "swift", "version": 1, "text": text}}
    }));
    let initial = client.recv();
    assert_eq!(initial["params"]["diagnostics"], json!([]), "{initial}");

    std::fs::write(app.join("regula.toml"), "builtins = false\n[norms.array-contains-in-loop]\nenabled = true\n")
        .expect("write updated regula.toml");
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "workspace/didChangeWatchedFiles",
        "params": {"changes": []}
    }));
    let reloaded = client.recv();
    let diagnostics = reloaded["params"]["diagnostics"].as_array().expect("diagnostics");
    assert!(
        diagnostics.iter().any(|d| d["code"] == "array-contains-in-loop"),
        "expected array-contains-in-loop after config reload with ScanNeeds::NOMINALS, got {reloaded}"
    );
}
