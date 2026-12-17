pub(crate) mod json;

use crate::cli::{LspWorkspace, build_lsp_workspace};
use crate::engine::{self, Placed};
use crate::lsp::json::{Incoming, read_message, write_message};
use crate::module::UNPLACED;
use crate::norm::{Edit, Finding, Severity};
use crate::syntax::{Context, Decl, DeclKind, LanguageMode, SourceFile};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const ENGINE: &str = "regula";

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Position {
    line: u32,
    character: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Range {
    start: Position,
    end: Position,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TextEdit {
    range: Range,
    new_text: String,
}

#[derive(Debug, Clone, Serialize)]
struct WorkspaceEdit {
    changes: BTreeMap<String, Vec<TextEdit>>,
}

#[derive(Debug, Clone, Serialize)]
struct Diagnostic {
    range: Range,
    severity: u8,
    code: String,
    source: &'static str,
    message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DocumentSymbol {
    name: String,
    kind: u8,
    range: Range,
    selection_range: Range,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<DocumentSymbol>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CodeAction {
    title: String,
    kind: &'static str,
    is_preferred: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    diagnostics: Vec<Diagnostic>,
    edit: WorkspaceEdit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitializeParams {
    root_uri: Option<String>,
    root_path: Option<String>,
    workspace_folders: Option<Vec<WorkspaceFolder>>,
}

#[derive(Deserialize)]
struct WorkspaceFolder {
    uri: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextDocumentItem {
    uri: String,
    version: Option<i64>,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DidOpenParams {
    text_document: TextDocumentItem,
}

#[derive(Deserialize)]
struct VersionedTextDocumentIdentifier {
    uri: String,
    version: Option<i64>,
}

#[derive(Deserialize)]
struct TextDocumentContentChangeEvent {
    range: Option<Range>,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DidChangeParams {
    text_document: VersionedTextDocumentIdentifier,
    content_changes: Vec<TextDocumentContentChangeEvent>,
}

#[derive(Deserialize)]
struct TextDocumentIdentifier {
    uri: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DidSaveParams {
    text_document: TextDocumentIdentifier,
    text: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DidCloseParams {
    text_document: TextDocumentIdentifier,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DocumentDiagnosticParams {
    text_document: TextDocumentIdentifier,
    previous_result_id: Option<String>,
}

#[derive(Deserialize)]
struct PreviousResultId {
    uri: String,
    value: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct WorkspaceDiagnosticParams {
    #[serde(default)]
    previous_result_ids: Vec<PreviousResultId>,
}

#[derive(Deserialize)]
struct CodeActionContext {
    #[serde(default)]
    only: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeActionParams {
    text_document: TextDocumentIdentifier,
    range: Option<Range>,
    context: Option<CodeActionContext>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DocumentSymbolParams {
    text_document: TextDocumentIdentifier,
}

struct CheckedDoc {
    findings: Vec<Finding>,
    safe: Vec<bool>,
    readable: bool,
    line_starts: Vec<u32>,
    symbols: Vec<DocumentSymbol>,
    result_id: u64,
}

struct OpenDoc {
    version: Option<i64>,
    text: String,
    result_id: u64,
    findings: Vec<Finding>,
    safe: Vec<bool>,
    readable: bool,
    line_starts: Vec<u32>,
    symbols: Vec<DocumentSymbol>,
}

struct Server {
    config_override: Option<PathBuf>,
    root: Option<PathBuf>,
    workspace: Option<LspWorkspace>,
    sdk_cache: Option<Arc<crate::sdk::Facts>>,
    open_docs: HashMap<String, OpenDoc>,
    closed_results: HashMap<String, (String, u64)>,
    next_result_id: u64,
    shutting_down: bool,
    exit_code: Option<i32>,
}

impl Server {
    fn new(config_override: Option<PathBuf>) -> Self {
        Self {
            config_override,
            root: None,
            workspace: None,
            sdk_cache: None,
            open_docs: HashMap::new(),
            closed_results: HashMap::new(),
            next_result_id: 1,
            shutting_down: false,
            exit_code: None,
        }
    }

    fn ensure_workspace(&mut self, fallback_file: Option<&Path>) -> Option<&mut LspWorkspace> {
        if self.workspace.is_none() {
            let root = self
                .root
                .clone()
                .or_else(|| fallback_file.and_then(|p| p.parent().map(Path::to_path_buf)))
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            match build_lsp_workspace(&root, self.config_override.as_deref(), self.sdk_cache.clone()) {
                Ok(ws) => {
                    self.sdk_cache = ws.sdk.clone();
                    self.workspace = Some(ws);
                }
                Err(error) => {
                    eprintln!("regula lsp: failed to load workspace: {error}");
                    return None;
                }
            }
        }
        self.workspace.as_mut()
    }

    fn refresh_workspace(&mut self, out: &mut impl Write) -> Result<(), String> {
        let Some(root) = self.root.clone() else { return Ok(()) };
        let sdk = self.sdk_cache.clone();
        match build_lsp_workspace(&root, self.config_override.as_deref(), sdk) {
            Ok(ws) => {
                self.sdk_cache = ws.sdk.clone();
                self.workspace = Some(ws);
                self.closed_results.clear();
                Ok(())
            }
            Err(error) => {
                eprintln!("regula lsp: {error}");
                let message = format!("regula: {error}; diagnostics keep the settings read before");
                write_message(
                    out,
                    &json!({ "jsonrpc": "2.0", "method": "window/showMessage", "params": { "type": 1, "message": message } }),
                )
            }
        }
    }

    fn republish_open_docs(&mut self, out: &mut impl Write) -> Result<(), String> {
        let mut docs: Vec<(String, Option<i64>, String)> =
            self.open_docs.iter().map(|(uri, doc)| (uri.clone(), doc.version, doc.text.clone())).collect();
        docs.sort_by(|a, b| a.0.cmp(&b.0));
        for (uri, version, text) in docs {
            self.update_and_publish(&uri, version, text, out)?;
        }
        Ok(())
    }

    fn check_document(&mut self, uri: &str, text: String) -> Option<CheckedDoc> {
        let path = uri_to_path(uri)?;
        let ws = self.ensure_workspace(Some(&path))?;
        let placed = relative_path(&ws.config.root, &path);
        let relative = placed.clone().unwrap_or_else(|| path.to_string_lossy().into_owned());
        let slot = ws.slots.get(&relative).copied().unwrap_or(UNPLACED);
        let mode = ws.modes.get(&relative).copied().unwrap_or(LanguageMode::Unknown);
        let file = SourceFile::parse_in(&relative, text, mode);
        let line_starts = file.line_starts().to_vec();
        let symbols = build_document_symbols(&file, &line_starts);
        let readable = !file.has_errors();
        if placed.is_none()
            || crate::glob::any(&ws.config.exclude, &relative)
            || !crate::glob::any(&ws.config.include, &relative)
            || crate::generated::is_generated(&file.text, &ws.config.generated)
        {
            let result_id = self.next_result_id;
            self.next_result_id += 1;
            return Some(CheckedDoc {
                findings: Vec::new(),
                safe: Vec::new(),
                readable,
                line_starts,
                symbols,
                result_id,
            });
        }
        let selected = ws.variants.pick(&ws.norms, &ws.config, &relative);
        let engine_error = |message: String| Finding {
            norm: ENGINE.to_string(),
            severity: Severity::Error,
            start: 0,
            end: 0,
            message,
            fix: Vec::new(),
            measured: Vec::new(),
            unless: None,
        };
        let mut findings = match engine::raw_file(selected, &file)
            .and_then(|raw| engine::check_file(selected, &file, Some(Placed { index: &ws.index, slot, raw })))
        {
            Ok(mut list) => {
                list.sort_by(|a, b| (a.start, &a.norm).cmp(&(b.start, &b.norm)));
                list
            }
            Err(message) => {
                eprintln!("regula lsp: {relative}: {message}");
                vec![engine_error(message)]
            }
        };
        for hit in ws.config.lua_limits.take_hits() {
            eprintln!("{}", hit.line());
            findings.insert(0, engine_error(format!("{}: {}", hit.norm, hit.message())));
        }
        for finding in &mut findings {
            if !engine::can_fix(selected, finding, true) {
                finding.fix.clear();
            }
        }
        let safe = findings.iter().map(|finding| engine::can_fix(selected, finding, false)).collect();
        let result_id = self.next_result_id;
        self.next_result_id += 1;
        Some(CheckedDoc { findings, safe, readable, line_starts, symbols, result_id })
    }

    fn handle_message(&mut self, msg: Value, out: &mut impl Write) -> Result<(), String> {
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);

        if self.shutting_down && method != "exit" {
            if let Some(id) = id {
                write_message(out, &response_error(id, -32600, "the server is shutting down"))?;
            }
            return Ok(());
        }
        match method {
            "initialize" => {
                if let Ok(init) = serde_json::from_value::<InitializeParams>(params) {
                    self.root = extract_root(&init);
                }
                if let Some(id) = id {
                    let result = json!({
                        "capabilities": server_capabilities(),
                        "serverInfo": {
                            "name": "regula",
                            "version": crate::VERSION,
                        },
                    });
                    write_message(out, &response_ok(id, result))?;
                }
            }
            "initialized" => {
                let _ = self.ensure_workspace(None);
            }
            "shutdown" => {
                self.shutting_down = true;
                if let Some(id) = id {
                    write_message(out, &response_ok(id, Value::Null))?;
                }
            }
            "exit" => {
                self.exit_code = Some(if self.shutting_down { 0 } else { 1 });
            }
            "textDocument/didOpen" => {
                if let Ok(p) = serde_json::from_value::<DidOpenParams>(params) {
                    self.update_and_publish(&p.text_document.uri, p.text_document.version, p.text_document.text, out)?;
                }
            }
            "textDocument/didChange" => {
                if let Ok(p) = serde_json::from_value::<DidChangeParams>(params) {
                    let uri = &p.text_document.uri;
                    let mut text = self
                        .open_docs
                        .get(uri)
                        .map(|d| d.text.clone())
                        .or_else(|| uri_to_path(uri).and_then(|path| std::fs::read_to_string(path).ok()))
                        .unwrap_or_default();
                    for change in p.content_changes {
                        if let Some(range) = change.range {
                            apply_incremental_change(&mut text, range, &change.text);
                        } else {
                            text = change.text;
                        }
                    }
                    self.update_and_publish(&p.text_document.uri, p.text_document.version, text, out)?;
                }
            }
            "textDocument/didSave" => {
                if let Ok(p) = serde_json::from_value::<DidSaveParams>(params) {
                    self.refresh_workspace(out)?;
                    let uri = &p.text_document.uri;
                    let text = p
                        .text
                        .or_else(|| self.open_docs.get(uri).map(|d| d.text.clone()))
                        .or_else(|| uri_to_path(uri).and_then(|path| std::fs::read_to_string(path).ok()));
                    let version = self.open_docs.get(uri).and_then(|d| d.version);
                    if let Some(text) = text {
                        self.update_and_publish(uri, version, text, out)?;
                    }
                }
            }
            "textDocument/didClose" => {
                if let Ok(p) = serde_json::from_value::<DidCloseParams>(params) {
                    self.open_docs.remove(&p.text_document.uri);
                    let notif = publish_diagnostics_notification(&p.text_document.uri, None, Vec::new());
                    write_message(out, &notif)?;
                }
            }
            "textDocument/diagnostic" => {
                if let Some(id) = id {
                    let result = match serde_json::from_value::<DocumentDiagnosticParams>(params) {
                        Ok(p) => self.handle_pull_diagnostic(&p),
                        Err(_) => json!({ "kind": "full", "items": [] }),
                    };
                    write_message(out, &response_ok(id, result))?;
                }
            }
            "workspace/diagnostic" => {
                if let Some(id) = id {
                    let params = serde_json::from_value::<WorkspaceDiagnosticParams>(params).unwrap_or_default();
                    let result = self.handle_workspace_diagnostic(&params);
                    write_message(out, &response_ok(id, result))?;
                }
            }
            "textDocument/documentSymbol" => {
                if let Some(id) = id {
                    let symbols = match serde_json::from_value::<DocumentSymbolParams>(params) {
                        Ok(p) => self.handle_document_symbol(&p),
                        Err(_) => Vec::new(),
                    };
                    write_message(out, &response_ok(id, json!(symbols)))?;
                }
            }
            "textDocument/codeAction" => {
                if let Some(id) = id {
                    let actions = match serde_json::from_value::<CodeActionParams>(params) {
                        Ok(p) => self.handle_code_action(&p),
                        Err(_) => Vec::new(),
                    };
                    write_message(out, &response_ok(id, json!(actions)))?;
                }
            }
            "workspace/didChangeWatchedFiles" | "workspace/didChangeConfiguration" => {
                self.refresh_workspace(out)?;
                self.republish_open_docs(out)?;
            }
            _ => {
                if let Some(id) = id {
                    write_message(out, &response_error(id, -32601, &format!("method not found: {method}")))?;
                }
            }
        }
        Ok(())
    }

    fn update_and_publish(
        &mut self,
        uri: &str,
        version: Option<i64>,
        text: String,
        out: &mut impl Write,
    ) -> Result<(), String> {
        let Some(checked) = self.check_document(uri, text.clone()) else {
            return Ok(());
        };
        let diagnostics = findings_to_diagnostics(&text, &checked.line_starts, &checked.findings);
        self.open_docs.insert(
            uri.to_string(),
            OpenDoc {
                version,
                text,
                result_id: checked.result_id,
                findings: checked.findings,
                safe: checked.safe,
                readable: checked.readable,
                line_starts: checked.line_starts,
                symbols: checked.symbols,
            },
        );
        let notif = publish_diagnostics_notification(uri, version, diagnostics);
        write_message(out, &notif)
    }

    fn forget_documents(&mut self, error: &str, out: &mut impl Write) -> Result<(), String> {
        let message = format!(
            "regula: {error}, so it was dropped; regula no longer knows the text of the open documents and clears their diagnostics until each is edited or opened again"
        );
        write_message(
            out,
            &json!({ "jsonrpc": "2.0", "method": "window/showMessage", "params": { "type": 1, "message": message } }),
        )?;
        let mut uris: Vec<String> = self.open_docs.keys().cloned().collect();
        uris.sort();
        for uri in uris {
            let result_id = self.next_result_id;
            self.next_result_id += 1;
            if let Some(doc) = self.open_docs.get_mut(&uri) {
                doc.findings.clear();
                doc.safe.clear();
                doc.readable = false;
                doc.result_id = result_id;
            }
            write_message(out, &publish_diagnostics_notification(&uri, None, Vec::new()))?;
        }
        Ok(())
    }

    fn handle_document_symbol(&mut self, params: &DocumentSymbolParams) -> Vec<DocumentSymbol> {
        let uri = &params.text_document.uri;
        if let Some(doc) = self.open_docs.get(uri) {
            return doc.symbols.clone();
        }
        let Some(path) = uri_to_path(uri) else { return Vec::new() };
        let Ok(text) = std::fs::read_to_string(&path) else { return Vec::new() };
        let rel = self
            .workspace
            .as_ref()
            .and_then(|ws| relative_path(&ws.config.root, &path))
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let mode = self.workspace.as_ref().and_then(|ws| ws.modes.get(&rel).copied()).unwrap_or(LanguageMode::Unknown);
        let file = SourceFile::parse_in(&rel, text, mode);
        build_document_symbols(&file, file.line_starts())
    }

    fn handle_workspace_diagnostic(&mut self, params: &WorkspaceDiagnosticParams) -> Value {
        let Some(ws) = self.ensure_workspace(None) else {
            return json!({ "items": [] });
        };
        let root = ws.config.root.clone();
        let mut relatives: Vec<String> = ws.slots.keys().cloned().collect();
        relatives.sort();
        let previous: HashMap<&str, &str> =
            params.previous_result_ids.iter().map(|known| (known.uri.as_str(), known.value.as_str())).collect();
        let mut items = Vec::with_capacity(relatives.len());
        for rel in relatives {
            let full = root.join(&rel);
            let uri = path_to_uri(&full);
            let unchanged = |result_id: u64, version: Value| json!({ "uri": uri, "version": version, "kind": "unchanged", "resultId": result_id.to_string() });
            if let Some(doc) = self.open_docs.get(&uri) {
                if previous.get(uri.as_str()) == Some(&doc.result_id.to_string().as_str()) {
                    items.push(unchanged(doc.result_id, json!(doc.version)));
                    continue;
                }
                let diags = findings_to_diagnostics(&doc.text, &doc.line_starts, &doc.findings);
                items.push(json!({
                    "uri": uri,
                    "version": doc.version,
                    "kind": "full",
                    "resultId": doc.result_id.to_string(),
                    "items": diags,
                }));
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&full) else { continue };
            if let Some((known, result_id)) = self.closed_results.get(&uri)
                && *known == text
                && previous.get(uri.as_str()) == Some(&result_id.to_string().as_str())
            {
                items.push(unchanged(*result_id, Value::Null));
                continue;
            }
            if let Some(checked) = self.check_document(&uri, text.clone()) {
                let diags = findings_to_diagnostics(&text, &checked.line_starts, &checked.findings);
                items.push(json!({
                    "uri": uri,
                    "version": Value::Null,
                    "kind": "full",
                    "resultId": checked.result_id.to_string(),
                    "items": diags,
                }));
                self.closed_results.insert(uri, (text, checked.result_id));
            }
        }
        json!({ "items": items })
    }

    fn handle_pull_diagnostic(&mut self, params: &DocumentDiagnosticParams) -> Value {
        let uri = &params.text_document.uri;
        if let Some(doc) = self.open_docs.get(uri) {
            let id_str = doc.result_id.to_string();
            if params.previous_result_id.as_deref() == Some(id_str.as_str()) {
                return json!({ "kind": "unchanged", "resultId": id_str });
            }
            let items = findings_to_diagnostics(&doc.text, &doc.line_starts, &doc.findings);
            return json!({ "kind": "full", "resultId": id_str, "items": items });
        }
        let Some(path) = uri_to_path(uri) else {
            return json!({ "kind": "full", "items": [] });
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return json!({ "kind": "full", "items": [] });
        };
        let Some(checked) = self.check_document(uri, text.clone()) else {
            return json!({ "kind": "full", "items": [] });
        };
        let items = findings_to_diagnostics(&text, &checked.line_starts, &checked.findings);
        json!({ "kind": "full", "resultId": checked.result_id.to_string(), "items": items })
    }

    fn handle_code_action(&mut self, params: &CodeActionParams) -> Vec<CodeAction> {
        let uri = &params.text_document.uri;
        let requested_only: &[String] = params.context.as_ref().map_or(&[], |c| c.only.as_slice());
        let want_fix_all = requested_only.is_empty()
            || requested_only.iter().any(|k| k == "source" || k == "source.fixAll" || k == "source.fixAll.regula");
        let want_quickfix =
            requested_only.is_empty() || requested_only.iter().any(|k| k == "quickfix" || k.starts_with("quickfix."));

        let (text, line_starts, findings, safe, readable) = if let Some(doc) = self.open_docs.get(uri) {
            (doc.text.clone(), doc.line_starts.clone(), doc.findings.clone(), doc.safe.clone(), doc.readable)
        } else {
            let Some(path) = uri_to_path(uri) else { return Vec::new() };
            let Ok(text) = std::fs::read_to_string(&path) else { return Vec::new() };
            let Some(checked) = self.check_document(uri, text.clone()) else {
                return Vec::new();
            };
            (text, checked.line_starts, checked.findings, checked.safe, checked.readable)
        };

        let req_range = params.range.map(|r| lsp_range_to_bytes(&text, &line_starts, r));
        let mut actions = Vec::new();

        if want_quickfix {
            for (finding, &is_safe) in findings.iter().zip(&safe) {
                if let Some((r_start, r_end)) = req_range
                    && (finding.end < r_start || finding.start > r_end)
                {
                    continue;
                }
                let diag = finding_to_diagnostic(&text, &line_starts, finding);
                if readable && !finding.fix.is_empty() {
                    let edits: Vec<TextEdit> =
                        finding.fix.iter().map(|edit| edit_to_text_edit(&text, &line_starts, edit)).collect();
                    let mut changes = BTreeMap::new();
                    changes.insert(uri.clone(), edits);
                    let title = if is_safe {
                        format!("Fix [{}]: {}", finding.norm, finding.message)
                    } else {
                        format!("Fix (unsafe) [{}]: {}", finding.norm, finding.message)
                    };
                    actions.push(CodeAction {
                        title,
                        kind: "quickfix",
                        is_preferred: is_safe,
                        diagnostics: vec![diag.clone()],
                        edit: WorkspaceEdit { changes },
                    });
                }
                if finding.norm != ENGINE
                    && let Some(suppress_edit) = disable_next_line_edit(&text, &line_starts, finding)
                {
                    let mut changes = BTreeMap::new();
                    changes.insert(uri.clone(), vec![suppress_edit]);
                    actions.push(CodeAction {
                        title: format!("Suppress [{}] on this line", finding.norm),
                        kind: "quickfix",
                        is_preferred: false,
                        diagnostics: vec![diag],
                        edit: WorkspaceEdit { changes },
                    });
                }
            }
        }

        if want_fix_all && readable {
            let (mut non_overlapping, _) = engine::non_overlapping_fixes(
                findings.iter().zip(&safe).filter(|(_, safe)| **safe).map(|(finding, _)| finding),
            );
            non_overlapping.sort_by_key(|edit| (edit.start, edit.end));
            if !non_overlapping.is_empty() {
                let text_edits: Vec<TextEdit> =
                    non_overlapping.into_iter().map(|e| edit_to_text_edit(&text, &line_starts, e)).collect();
                let mut changes = BTreeMap::new();
                changes.insert(uri.clone(), text_edits);
                actions.push(CodeAction {
                    title: "Fix all safe regula issues".to_string(),
                    kind: "source.fixAll.regula",
                    is_preferred: true,
                    diagnostics: Vec::new(),
                    edit: WorkspaceEdit { changes },
                });
            }
        }

        actions
    }
}

pub(crate) fn run(config_override: Option<PathBuf>) -> i32 {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    serve(config_override, &mut reader, &mut writer)
}

pub(crate) fn serve(config_override: Option<PathBuf>, reader: &mut impl BufRead, writer: &mut impl Write) -> i32 {
    let mut server = Server::new(config_override);
    loop {
        let msg = match read_message(reader) {
            Ok(Incoming::Message(msg)) => msg,
            Ok(Incoming::End) => return if server.shutting_down { 0 } else { 1 },
            Ok(Incoming::Invalid(error)) => {
                eprintln!("regula lsp: {error}");
                if let Err(error) = write_message(writer, &response_error(Value::Null, -32700, &error)) {
                    eprintln!("regula lsp: write error: {error}");
                    return 1;
                }
                continue;
            }
            Ok(Incoming::TooLarge(error)) => {
                eprintln!("regula lsp: {error}");
                if let Err(error) = server.forget_documents(&error, writer) {
                    eprintln!("regula lsp: write error: {error}");
                    return 1;
                }
                continue;
            }
            Err(error) => {
                eprintln!("regula lsp: read error: {error}");
                return 1;
            }
        };
        if let Err(error) = server.handle_message(msg, writer) {
            eprintln!("regula lsp: write error: {error}");
            return 1;
        }
        if let Some(code) = server.exit_code {
            return code;
        }
    }
}

fn server_capabilities() -> Value {
    json!({
        "positionEncoding": "utf-16",
        "textDocumentSync": {
            "openClose": true,
            "change": 2,
            "save": { "includeText": true },
        },
        "diagnosticProvider": {
            "identifier": "regula",
            "interFileDependencies": true,
            "workspaceDiagnostics": true,
        },
        "documentSymbolProvider": true,
        "codeActionProvider": {
            "codeActionKinds": ["quickfix", "source.fixAll", "source.fixAll.regula"],
        },
    })
}

fn response_ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn response_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn publish_diagnostics_notification(uri: &str, version: Option<i64>, diagnostics: Vec<Diagnostic>) -> Value {
    match version {
        Some(v) => json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": { "uri": uri, "version": v, "diagnostics": diagnostics },
        }),
        None => json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": { "uri": uri, "diagnostics": diagnostics },
        }),
    }
}

fn extract_root(init: &InitializeParams) -> Option<PathBuf> {
    if let Some(uri) = init.root_uri.as_deref()
        && let Some(path) = uri_to_path(uri)
    {
        return Some(path);
    }
    if let Some(folders) = init.workspace_folders.as_deref()
        && let Some(first) = folders.first()
        && let Some(path) = uri_to_path(&first.uri)
    {
        return Some(path);
    }
    init.root_path.as_deref().map(PathBuf::from)
}

fn relative_path(root: &Path, path: &Path) -> Option<String> {
    let lexical = |path: &Path| {
        let mut out = PathBuf::new();
        for component in path.components() {
            match component {
                std::path::Component::ParentDir => {
                    out.pop();
                }
                std::path::Component::CurDir => {}
                other => out.push(other),
            }
        }
        out
    };
    let real = |path: &Path| {
        std::fs::canonicalize(path).ok().or_else(|| {
            let parent = std::fs::canonicalize(path.parent()?).ok()?;
            Some(parent.join(path.file_name()?))
        })
    };
    if let Ok(rest) = lexical(path).strip_prefix(lexical(root)) {
        return Some(engine::slash_path(rest));
    }
    let (root, path) = (real(root)?, real(path)?);
    path.strip_prefix(root).ok().map(engine::slash_path)
}

pub(crate) fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path_str = rest.strip_prefix("localhost").unwrap_or(rest);
    let mut bytes = Vec::with_capacity(path_str.len());
    let raw = path_str.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && i + 2 < raw.len()
            && let Ok(hex) = std::str::from_utf8(&raw[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            bytes.push(byte);
            i += 3;
            continue;
        }
        bytes.push(raw[i]);
        i += 1;
    }
    String::from_utf8(bytes).ok().map(PathBuf::from)
}

fn byte_offset_to_utf16_position(text: &str, line_starts: &[u32], offset: usize) -> Position {
    let clamped = offset.min(text.len());
    let line_idx = line_starts.partition_point(|&start| (start as usize) <= clamped).saturating_sub(1);
    let line_start = line_starts.get(line_idx).copied().unwrap_or(0) as usize;
    let slice = text.get(line_start..clamped).unwrap_or("");
    let utf16_col: u32 = slice.chars().map(|c| c.len_utf16() as u32).sum();
    Position { line: line_idx as u32, character: utf16_col }
}

fn utf16_position_to_byte_offset(text: &str, line_starts: &[u32], pos: Position) -> usize {
    let line_idx = pos.line as usize;
    let Some(&start_u32) = line_starts.get(line_idx) else {
        return text.len();
    };
    let line_start = start_u32 as usize;
    let next_line = line_starts.get(line_idx + 1).map_or(text.len(), |&next| next as usize);
    let slice = text.get(line_start..next_line).unwrap_or("").trim_end_matches(['\n', '\r']);
    let line_end = line_start + slice.len();
    let mut utf16 = 0u32;
    for (byte_idx, ch) in slice.char_indices() {
        if utf16 >= pos.character {
            return line_start + byte_idx;
        }
        utf16 += ch.len_utf16() as u32;
    }
    line_end
}

fn lsp_range_to_bytes(text: &str, line_starts: &[u32], range: Range) -> (usize, usize) {
    (
        utf16_position_to_byte_offset(text, line_starts, range.start),
        utf16_position_to_byte_offset(text, line_starts, range.end),
    )
}

fn apply_incremental_change(text: &mut String, range: Range, new_text: &str) {
    let line_starts = crate::syntax::line_starts_of(text.as_bytes());
    let (start, end) = lsp_range_to_bytes(text, &line_starts, range);
    text.replace_range(start.min(end)..start.max(end), new_text);
}

fn lsp_range(text: &str, line_starts: &[u32], start: usize, end: usize) -> Range {
    Range {
        start: byte_offset_to_utf16_position(text, line_starts, start),
        end: byte_offset_to_utf16_position(text, line_starts, end.max(start)),
    }
}

fn edit_to_text_edit(text: &str, line_starts: &[u32], edit: &Edit) -> TextEdit {
    TextEdit { range: lsp_range(text, line_starts, edit.start, edit.end), new_text: edit.text.clone() }
}

fn finding_to_diagnostic(text: &str, line_starts: &[u32], finding: &Finding) -> Diagnostic {
    let severity = match finding.severity {
        Severity::Error => 1,
        Severity::Warning => 2,
        Severity::Info => 3,
    };
    Diagnostic {
        range: lsp_range(text, line_starts, finding.start, finding.end),
        severity,
        code: finding.norm.clone(),
        source: "regula",
        message: finding.message.clone(),
    }
}

fn path_to_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::from("file://");
    for byte in raw.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~' | b':') {
            out.push(*byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn disable_next_line_edit(text: &str, line_starts: &[u32], finding: &Finding) -> Option<TextEdit> {
    let line_idx = line_starts.partition_point(|&start| (start as usize) <= finding.start).saturating_sub(1);
    let line_start = *line_starts.get(line_idx)? as usize;
    let line_end = line_starts.get(line_idx + 1).map_or(text.len(), |&next| next as usize);
    let line = text.get(line_start..line_end)?;
    let indent_len = line.bytes().take_while(|&b| matches!(b, b' ' | b'\t')).count();
    let indent = &line[..indent_len];
    let pos = Position { line: line_idx as u32, character: 0 };
    Some(TextEdit {
        range: Range { start: pos, end: pos },
        new_text: format!("{indent}// regula:disable-next-line {} -- TODO: reason\n", finding.norm),
    })
}

fn symbol_kind(decl: &Decl) -> Option<u8> {
    match decl.kind {
        DeclKind::Class | DeclKind::Actor => Some(5),
        DeclKind::Struct => Some(23),
        DeclKind::Enum => Some(10),
        DeclKind::Protocol => Some(11),
        DeclKind::Extension => Some(3),
        DeclKind::Func => Some(if decl.context == Context::TypeBody { 6 } else { 12 }),
        DeclKind::Init | DeclKind::Deinit => Some(9),
        DeclKind::Subscript => Some(6),
        DeclKind::Var => Some(if decl.context == Context::TypeBody { 7 } else { 13 }),
        DeclKind::Let => Some(if decl.context == Context::TypeBody { 7 } else { 14 }),
        DeclKind::Case => Some(22),
        DeclKind::Typealias | DeclKind::AssociatedType => Some(26),
        DeclKind::Macro => Some(12),
        _ => None,
    }
}

fn decl_symbol_name(file: &SourceFile, decl: &Decl) -> Option<String> {
    if let Some(name) = decl.name.as_deref()
        && !name.is_empty()
    {
        return Some(name.to_string());
    }
    match decl.kind {
        DeclKind::Init => Some("init".to_string()),
        DeclKind::Deinit => Some("deinit".to_string()),
        DeclKind::Subscript => Some("subscript".to_string()),
        _ => {
            let tok = decl.name_token?;
            let text = file.token_text(tok);
            (!text.is_empty()).then(|| text.to_string())
        }
    }
}

fn build_decl_symbol(file: &SourceFile, line_starts: &[u32], index: usize) -> Option<DocumentSymbol> {
    let decl = &file.decls[index];
    let kind = symbol_kind(decl)?;
    let name = decl_symbol_name(file, decl)?;
    let start = file.decl_start(decl);
    let end = file.decl_end(decl);
    let (sel_start, sel_end) = match decl.name_token {
        Some(tok) => (file.tokens[tok].start(), file.tokens[tok].end()),
        None => (file.tokens[decl.keyword].start(), file.tokens[decl.keyword].end()),
    };
    let children: Vec<DocumentSymbol> =
        decl.children.iter().filter_map(|&child| build_decl_symbol(file, line_starts, child)).collect();
    Some(DocumentSymbol {
        name,
        kind,
        range: lsp_range(&file.text, line_starts, start, end),
        selection_range: lsp_range(&file.text, line_starts, sel_start.max(start), sel_end.min(end.max(sel_start))),
        children,
    })
}

fn build_document_symbols(file: &SourceFile, line_starts: &[u32]) -> Vec<DocumentSymbol> {
    file.decls
        .iter()
        .enumerate()
        .filter(|(_, decl)| decl.parent.is_none())
        .filter_map(|(index, _)| build_decl_symbol(file, line_starts, index))
        .collect()
}

fn findings_to_diagnostics(text: &str, line_starts: &[u32], findings: &[Finding]) -> Vec<Diagnostic> {
    findings.iter().map(|f| finding_to_diagnostic(text, line_starts, f)).collect()
}

#[cfg(test)]
mod tests {
    use super::{
        Position, Range, apply_incremental_change, byte_offset_to_utf16_position, serve, server_capabilities,
        uri_to_path,
    };
    use crate::lsp::json::{Incoming, read_message, write_message};
    use serde_json::{Value, json};
    use std::io::Cursor;

    fn range(start: (u32, u32), end: (u32, u32)) -> Range {
        Range { start: Position { line: start.0, character: start.1 }, end: Position { line: end.0, character: end.1 } }
    }

    #[test]
    fn server_capabilities_ask_for_incremental_changes() {
        assert_eq!(server_capabilities()["textDocumentSync"]["change"], json!(2));
    }

    #[test]
    fn apply_incremental_change_with_a_reversed_or_overlong_range_still_applies_it() {
        let mut reversed = "let a = 1\nlet b = 2\n".to_string();
        let mut overlong = "let a = 1\nlet b = 2\n".to_string();

        apply_incremental_change(&mut reversed, range((1, 5), (0, 4)), "x");
        apply_incremental_change(&mut overlong, range((0, 8), (9, 0)), "3\n");

        assert_eq!(reversed, "let x = 2\n");
        assert_eq!(overlong, "let a = 3\n");
    }

    #[test]
    fn utf16_position_handles_ascii_japanese_and_emoji_surrogates() {
        let text = "let a = \"😀あ\"\nlet b = 1\n";
        let line_starts = vec![0, 17];
        let p0 = byte_offset_to_utf16_position(text, &line_starts, 9);
        assert_eq!((p0.line, p0.character), (0, 9));
        let p1 = byte_offset_to_utf16_position(text, &line_starts, 13);
        assert_eq!((p1.line, p1.character), (0, 11));
        let p2 = byte_offset_to_utf16_position(text, &line_starts, 16);
        assert_eq!((p2.line, p2.character), (0, 12));
        let p3 = byte_offset_to_utf16_position(text, &line_starts, 17);
        assert_eq!((p3.line, p3.character), (1, 0));
    }

    #[test]
    fn uri_to_path_decodes_percent_encoded_spaces() {
        let path = uri_to_path("file:///tmp/my%20project/File.swift").expect("path");
        assert_eq!(path.to_str(), Some("/tmp/my project/File.swift"));
    }

    #[test]
    fn lsp_session_handles_initialize_push_pull_diagnostics_code_actions_and_exit() {
        let dir = std::env::temp_dir().join(format!("regula-lsp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let swift_path = dir.join("Sample.swift");
        let initial = "let x = foo as! Int\nlet y = bar as! String\n";
        std::fs::write(&swift_path, initial).expect("write swift");
        let root_uri = format!("file://{}", dir.display());
        let file_uri = format!("file://{}", swift_path.display());

        let mut input = Vec::new();
        let mut send = |v: Value| write_message(&mut input, &v).expect("encode");
        send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": root_uri}}));
        send(json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
        send(json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": file_uri,
                    "languageId": "swift",
                    "version": 1,
                    "text": initial,
                }
            }
        }));
        send(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/diagnostic",
            "params": {"textDocument": {"uri": file_uri}}
        }));
        send(json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": {"uri": file_uri, "version": 2},
                "contentChanges": [{"text": "func f(_ flag: Bool) {\n  if (flag) { return }\n}\n"}]
            }
        }));
        send(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/codeAction",
            "params": {
                "textDocument": {"uri": file_uri},
                "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 20}},
                "context": {"diagnostics": []}
            }
        }));
        send(json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didClose",
            "params": {"textDocument": {"uri": file_uri}}
        }));
        send(json!({"jsonrpc": "2.0", "id": 4, "method": "shutdown"}));
        send(json!({"jsonrpc": "2.0", "method": "exit"}));

        let mut reader = Cursor::new(input);
        let mut output = Vec::new();
        let code = serve(None, &mut reader, &mut output);
        assert_eq!(code, 0);

        let mut out_cursor = Cursor::new(output);
        let mut messages = Vec::new();
        while let Incoming::Message(msg) = read_message(&mut out_cursor).expect("read out") {
            messages.push(msg);
        }
        assert_eq!(messages[0]["id"], 1);
        assert!(messages[0]["result"]["capabilities"].is_object());
        assert_eq!(messages[1]["method"], "textDocument/publishDiagnostics");
        let diags = messages[1]["params"]["diagnostics"].as_array().expect("diags");
        assert_eq!(diags.iter().filter(|d| d["code"] == "no-force-cast").count(), 2);
        assert_eq!(messages[2]["id"], 2);
        assert_eq!(messages[2]["result"]["kind"], "full");
        assert_eq!(messages[3]["method"], "textDocument/publishDiagnostics");
        assert_eq!(messages[4]["id"], 3);
        let actions = messages[4]["result"].as_array().expect("actions");
        assert!(actions.iter().any(|a| a["kind"] == "quickfix"), "{actions:?}");
        assert!(actions.iter().any(|a| a["kind"] == "source.fixAll.regula"), "{actions:?}");
        assert_eq!(messages[5]["method"], "textDocument/publishDiagnostics");
        assert!(messages[5]["params"]["diagnostics"].as_array().is_some_and(Vec::is_empty));
        assert_eq!(messages[6]["id"], 4);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
