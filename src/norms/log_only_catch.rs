use super::control_flow::has_comment_between;
use super::nodes::{accessed_member, bare, code_slice, node_range, node_text};
use super::strings;
use super::types::{Types, ungroup};
use crate::norm::{Examples, Norm, OptionSpec, Options, Reporter};
use crate::syntax::{NodeKind, SourceFile};

const DEFAULT_LOGGERS: &[&str] = &["Logger", "log", "logger"];
const LOGGER_METHODS: &[&str] = &["log", "debug", "info", "notice", "warning", "error", "fault", "critical", "trace"];
const FREE_LOG_FUNCTIONS: &[&str] = &["print", "debugPrint", "dump", "NSLog", "os_log"];

pub(super) struct LogOnlyCatch;

impl Norm for LogOnlyCatch {
    norm_meta! {
        id: "log-only-catch",
        group: Lint,
        description: "Flag `catch` clauses whose non-empty body only calls logging functions without propagating, returning, or changing state; empty `catch` clauses are handled by `empty-catch` (options: loggers, allow_comment)",
        source: Community,
        on_by_default: false,
        options: &[
            OptionSpec::strings("loggers", DEFAULT_LOGGERS),
            OptionSpec::boolean("allow_comment", true),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let loggers = options.strings("loggers", DEFAULT_LOGGERS);
        let allow_comment = options.boolean("allow_comment", true);
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("catch") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let types = Types::of(file);
        for clause in syntax.of_kind(NodeKind::CatchClause) {
            let parts = syntax.children(clause);
            let Some(block) = parts.last().filter(|&node| syntax.kind(node) == NodeKind::CodeBlock) else {
                continue;
            };
            let statements = syntax.children(block);
            if statements.is_empty() {
                continue;
            }
            if allow_comment {
                let (start, end) = node_range(file, block);
                if has_comment_between(file, start, end) {
                    continue;
                }
            }
            if !statements.iter().all(|stmt| is_log_call(file, &types, stmt, &loggers)) {
                continue;
            }
            let (keyword, _) = node_range(file, clause);
            let message = if allow_comment {
                "Handle or propagate the error here instead of only logging it; if dropping it after logging is intentional, explain why in a comment."
            } else {
                "Handle or propagate the error here instead of only logging it."
            };
            reporter.report(keyword, keyword + 5, message);
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "do { try f() } catch { }",
                "do { try f() } catch {\n  // best effort, caller retries later\n  print(error)\n}",
                "do { try f() } catch { print(error); throw error }",
                "func f() { do { try work() } catch { logger.error(\"\\(error)\"); return } }",
                "do { try f() } catch { logger.error(\"\\(error)\"); failed = true }",
                "do { try f() } catch { logger.error(\"\\(error)\"); onError(error) }",
                "do { try f() } catch { other.error(\"\\(error)\") }",
            ]),
            invalid: strings(&[
                "do { try f() } catch { print(error) }",
                "do { try f() } catch { debugPrint(error) }",
                "do { try f() } catch { dump(error) }",
                "do { try f() } catch { NSLog(\"%@\", error.localizedDescription) }",
                "do { try f() } catch { os_log(\"failed\") }",
                "do { try f() } catch { logger.error(\"\\(error)\") }",
                "do { try f() } catch let e {\n  log.warning(\"\\(e)\")\n  logger.debug(\"done\")\n}",
            ]),
            ..Examples::default()
        }
    }
}

fn is_log_call(file: &SourceFile, types: &Types<'_>, node: usize, loggers: &[&str]) -> bool {
    let syntax = &file.syntax;
    let mut expr = ungroup(file, node);
    while matches!(syntax.kind(expr), NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr) {
        let Some(inner) = syntax.children(expr).first() else { return false };
        expr = ungroup(file, inner);
    }
    if syntax.kind(expr) != NodeKind::FunctionCallExpr {
        return false;
    }
    let parts = syntax.children(expr);
    let Some(callee) = parts.first() else { return false };
    let at = node_range(file, callee).0;

    if is_free_log_callee(file, callee, at) {
        return true;
    }
    if syntax.kind(callee) != NodeKind::MemberAccessExpr {
        return false;
    }
    let Some(method) = accessed_member(file, callee) else { return false };
    if !LOGGER_METHODS.contains(&method) {
        return false;
    }
    let Some(receiver) = syntax.children(callee).first() else { return false };
    is_logger_receiver(file, types, receiver, loggers)
}

fn is_free_log_callee(file: &SourceFile, callee: usize, at: usize) -> bool {
    let tokens = code_slice(file, callee);
    let texts: Vec<&str> = tokens.iter().map(|&t| file.code_text(t)).collect();
    match texts.as_slice() {
        [name] => {
            let bare_name = bare(name);
            FREE_LOG_FUNCTIONS.contains(&bare_name) && !file.bindings().hides(bare_name, at)
        }
        ["Swift", ".", "print" | "debugPrint" | "dump"]
        | ["Foundation", ".", "NSLog"]
        | ["os" | "OSLog", ".", "os_log"] => true,
        _ => false,
    }
}

fn is_logger_receiver(file: &SourceFile, types: &Types<'_>, node: usize, loggers: &[&str]) -> bool {
    let syntax = &file.syntax;
    let mut expr = ungroup(file, node);
    while matches!(syntax.kind(expr), NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr) {
        let Some(inner) = syntax.children(expr).first() else { return false };
        expr = ungroup(file, inner);
    }
    let at = node_range(file, expr).0;
    match syntax.kind(expr) {
        NodeKind::DeclReferenceExpr => {
            let name = bare(node_text(file, expr).trim());
            if name == "Logger" && file.bindings().hides("Logger", at) {
                return false;
            }
            if loggers.contains(&name) {
                return true;
            }
            types.nominal(expr).is_some_and(|ty| matches!(ty, "Logger" | "OSLog"))
        }
        NodeKind::FunctionCallExpr => {
            let Some(callee) = syntax.children(expr).first() else { return false };
            let tokens = code_slice(file, callee);
            let texts: Vec<&str> = tokens.iter().map(|&t| file.code_text(t)).collect();
            let trimmed = match texts.as_slice() {
                [head @ .., ".", "init"] => head,
                all => all,
            };
            match trimmed {
                ["Logger"] => !file.bindings().hides("Logger", at),
                ["os", ".", "Logger"] => true,
                _ => false,
            }
        }
        NodeKind::MemberAccessExpr => {
            let Some(member) = accessed_member(file, expr) else { return false };
            if loggers.contains(&member) {
                return true;
            }
            if let Some(base) = syntax.children(expr).first() {
                let base_tokens = code_slice(file, base);
                let base_texts: Vec<&str> = base_tokens.iter().map(|&t| file.code_text(t)).collect();
                if matches!(base_texts.as_slice(), ["Logger"] | ["os", ".", "Logger"]) {
                    return base_texts.as_slice() != ["Logger"] || !file.bindings().hides("Logger", at);
                }
                if is_logger_receiver(file, types, base, loggers) {
                    return true;
                }
            }
            types.nominal(expr).is_some_and(|ty| matches!(ty, "Logger" | "OSLog"))
        }
        _ => false,
    }
}
