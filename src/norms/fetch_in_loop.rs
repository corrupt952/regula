use super::nodes::{accessed_member, bare, code_slice, generic_shadows, has_modifier_child, node_range, node_text};
use super::safety::is_iterated_sequence;
use super::strings;
use super::types::{Types, ungroup};
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::swiftparse::parser::DeclKind as PortKind;
use crate::syntax::{NodeKind, SourceFile};

pub(super) struct FetchInLoop;

impl Norm for FetchInLoop {
    norm_meta! {
        id: "fetch-in-loop",
        group: Safety,
        description: "Avoid executing Core Data (`NSManagedObjectContext.fetch` / `count(for:)`) or SwiftData (`ModelContext.fetch` / `fetchCount` / `fetchIdentifiers`) queries inside loops or iterating closures (N+1 fetches); batch-fetch once outside the loop and index the results in memory",
        references: &[
            "https://developer.apple.com/documentation/coredata/nsmanagedobjectcontext/1506642-fetch",
            "https://developer.apple.com/documentation/coredata/nsmanagedobjectcontext/1506818-count",
            "https://developer.apple.com/documentation/swiftdata/modelcontext/fetch(_:)",
            "https://developer.apple.com/documentation/swiftdata/modelcontext/fetchcount(_:)",
            "https://developer.apple.com/documentation/swiftdata/modelcontext/fetchidentifiers(_:)",
        ],
        source: Community,
        on_by_default: false,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("fetch") && !file.text.contains("count") {
            return Ok(());
        }
        let syntax = &file.syntax;
        for call in syntax.of_kind(NodeKind::FunctionCallExpr) {
            let Some(callee) = syntax.children(call).first() else { continue };
            if syntax.kind(callee) != NodeKind::MemberAccessExpr {
                continue;
            }
            let Some(method) = accessed_member(file, callee) else { continue };
            let Some(call_kind) = match_method(file, call, method) else { continue };
            let Some(receiver) = syntax.children(callee).first() else { continue };
            let Some(ctx) = resolve_context(file, ungroup(file, receiver), 0) else { continue };
            if !call_kind.matches(ctx.kind) {
                continue;
            }
            let at = node_range(file, callee).0;
            if file.bindings().hides(ctx.root, at) || generic_shadows(file, call, ctx.root) {
                continue;
            }
            let loops = enclosing_loops(file, call);
            let Some(&innermost_loop) = loops.first() else { continue };
            if updates_fetch_offset_in_loop(file, innermost_loop) {
                continue;
            }
            let (start, end) = node_range(file, call);
            let message = match ctx.kind {
                ContextKind::CoreData => format!(
                    "Avoid calling `NSManagedObjectContext.{method}` inside a loop; batch the fetch with a single predicate (e.g., `IN`) before the loop to prevent N+1 queries."
                ),
                ContextKind::SwiftData => format!(
                    "Avoid calling `ModelContext.{method}` inside a loop; batch the fetch with a single `FetchDescriptor` before the loop to prevent N+1 queries."
                ),
            };
            reporter.report(start, end, message);
            reporter.unless(Query::Global(ctx.root.to_string()));
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "import CoreData\nfunc load(_ ctx: NSManagedObjectContext, _ req: NSFetchRequest<NSManagedObject>) {\n  let items = (try? ctx.fetch(req)) ?? []\n  for item in items { _ = item }\n}",
                "import CoreData\nfunc loadPaged(_ ctx: NSManagedObjectContext, _ req: NSFetchRequest<NSManagedObject>) {\n  var keep = true\n  while keep {\n    let batch = (try? ctx.fetch(req)) ?? []\n    req.fetchOffset += batch.count\n    keep = !batch.isEmpty\n  }\n}",
                "struct APIClient { func fetch(_ id: String) {} }\nfunc load(_ client: APIClient, _ ids: [String]) {\n  for id in ids { client.fetch(id) }\n}",
                "struct ModelContext { func fetch(_ x: Int) {} }\nfunc load(_ mc: ModelContext, _ ids: [Int]) {\n  for id in ids { mc.fetch(id) }\n}",
                "import CoreData\nfunc load(_ ctx: NSManagedObjectContext, _ req: NSFetchRequest<NSManagedObject>, _ opt: Int?) {\n  _ = opt.map { _ in try? ctx.fetch(req) }\n}",
            ]),
            invalid: strings(&[
                "import CoreData\nfunc load(_ ctx: NSManagedObjectContext, _ ids: [String], _ req: NSFetchRequest<NSManagedObject>) {\n  for _ in ids {\n    _ = try? ctx.fetch(req)\n  }\n}",
                "import CoreData\nfunc countAll(_ ctx: NSManagedObjectContext, _ ids: [String], _ req: NSFetchRequest<NSManagedObject>) {\n  ids.forEach { _ in\n    _ = try? ctx.count(for: req)\n  }\n}",
                "import SwiftData\nfunc load<T: PersistentModel>(_ mc: ModelContext, _ ids: [String], _ desc: FetchDescriptor<T>) {\n  for _ in ids {\n    _ = try? mc.fetch(desc)\n  }\n}",
            ]),
            ..Examples::default()
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContextKind {
    CoreData,
    SwiftData,
}

#[derive(Clone, Copy)]
struct ResolvedContext {
    kind: ContextKind,
    root: &'static str,
}

#[derive(Clone, Copy)]
enum FetchMethod {
    /// `fetch(_:)` on both `NSManagedObjectContext` and `ModelContext`
    FetchSingle,
    /// `fetch(_:batchSize:)` on `ModelContext`
    SwiftDataBatchFetch,
    /// `count(for:)` on `NSManagedObjectContext`
    CoreDataCount,
    /// `fetchCount(_:)` on `ModelContext`
    SwiftDataCount,
    /// `fetchIdentifiers(_:)` or `fetchIdentifiers(_:batchSize:)` on `ModelContext`
    SwiftDataIdentifiers,
}

impl FetchMethod {
    fn matches(self, kind: ContextKind) -> bool {
        matches!(
            (self, kind),
            (Self::FetchSingle, _)
                | (Self::CoreDataCount, ContextKind::CoreData)
                | (
                    Self::SwiftDataBatchFetch | Self::SwiftDataCount | Self::SwiftDataIdentifiers,
                    ContextKind::SwiftData
                )
        )
    }
}

fn match_method(file: &SourceFile, call: usize, method: &str) -> Option<FetchMethod> {
    let labels = argument_labels(file, call)?;
    match method {
        "fetch" => match labels.as_slice() {
            [None] => Some(FetchMethod::FetchSingle),
            [None, Some("batchSize")] => Some(FetchMethod::SwiftDataBatchFetch),
            _ => None,
        },
        "count" => match labels.as_slice() {
            [Some("for")] => Some(FetchMethod::CoreDataCount),
            _ => None,
        },
        "fetchCount" => match labels.as_slice() {
            [None] => Some(FetchMethod::SwiftDataCount),
            _ => None,
        },
        "fetchIdentifiers" => match labels.as_slice() {
            [None] | [None, Some("batchSize")] => Some(FetchMethod::SwiftDataIdentifiers),
            _ => None,
        },
        _ => None,
    }
}

fn argument_labels(file: &SourceFile, call: usize) -> Option<Vec<Option<&str>>> {
    let syntax = &file.syntax;
    let list = syntax.children(call).into_iter().find(|&part| syntax.kind(part) == NodeKind::ArgumentList)?;
    let mut labels = Vec::new();
    for arg in syntax.children(list) {
        if syntax.kind(arg) != NodeKind::LabeledExpr {
            continue;
        }
        let tokens = code_slice(file, arg);
        if let [label, colon, ..] = tokens
            && file.code_text(*colon) == ":"
        {
            labels.push(Some(bare(file.code_text(*label))));
        } else {
            labels.push(None);
        }
    }
    Some(labels)
}

const MAX_ALIAS_DEPTH: usize = 6;

fn resolve_context(file: &SourceFile, node: usize, depth: usize) -> Option<ResolvedContext> {
    if depth >= MAX_ALIAS_DEPTH {
        return None;
    }
    let syntax = &file.syntax;
    let node = unwrap_expr(file, node);
    match syntax.kind(node) {
        NodeKind::FunctionCallExpr => {
            let callee = syntax.children(node).first()?;
            context_from_type_text(node_text(file, callee))
        }
        NodeKind::MemberAccessExpr => {
            let member = accessed_member(file, node)?;
            if let Some(base) = syntax.children(node).first() {
                let base_node = unwrap_expr(file, base);
                if node_text(file, base_node).trim() == "self" {
                    return resolve_self_member(file, node, member, depth + 1);
                }
                return match member {
                    "viewContext" | "managedObjectContext" => {
                        Some(ResolvedContext { kind: ContextKind::CoreData, root: "NSManagedObjectContext" })
                    }
                    "mainContext" => Some(ResolvedContext { kind: ContextKind::SwiftData, root: "ModelContext" }),
                    _ => None,
                };
            }
            None
        }
        NodeKind::DeclReferenceExpr => {
            let name = bare(node_text(file, node).trim());
            let at = node_range(file, node).0;
            resolve_identifier(file, node, name, at, depth + 1)
        }
        _ => None,
    }
}

fn unwrap_expr(file: &SourceFile, mut node: usize) -> usize {
    let syntax = &file.syntax;
    loop {
        match syntax.kind(node) {
            NodeKind::TupleExpr if syntax.children(node).len() == 1 => {
                if let Some(inner) = syntax.children(node).first() {
                    node = inner;
                    continue;
                }
            }
            NodeKind::OptionalChainingExpr | NodeKind::ForceUnwrapExpr => {
                if let Some(inner) = syntax.children(node).first() {
                    node = inner;
                    continue;
                }
            }
            _ => {}
        }
        return node;
    }
}

fn resolve_identifier(file: &SourceFile, site: usize, name: &str, at: usize, depth: usize) -> Option<ResolvedContext> {
    let bindings = file.bindings();
    if let Some(parameter) = bindings.parameter_of(name, at) {
        return parameter_annotation_text(file, parameter).and_then(context_from_type_text);
    }
    if let Some(decl_index) = bindings.declared_by(name, at) {
        return resolve_decl_index_context(file, decl_index, name, depth);
    }
    resolve_self_member(file, site, name, depth)
}

fn resolve_decl_index_context(
    file: &SourceFile,
    decl_index: usize,
    name: &str,
    depth: usize,
) -> Option<ResolvedContext> {
    let decl = file.decls.get(decl_index)?;
    if let Some(env_ctx) = environment_context_from_decl_attrs(file, decl) {
        return Some(env_ctx);
    }
    if let Some(bound) = Types::bound_named(file, decl_index, name) {
        if let Some(ann) = bound.annotation {
            return context_from_type_text(node_text(file, ann));
        }
        if let Some(value) = bound.value {
            return resolve_context(file, value, depth);
        }
    }
    if let Some(ann) = decl.type_annotation.as_deref() {
        return context_from_type_text(ann);
    }
    None
}

fn environment_context_from_decl_attrs(file: &SourceFile, decl: &crate::syntax::Decl) -> Option<ResolvedContext> {
    for attr in &decl.attributes {
        if !matches!(attr.name.as_str(), "@Environment" | "@SwiftUI.Environment") {
            continue;
        }
        let start = file.tokens.get(attr.first)?.start();
        let end = file.tokens.get(attr.last)?.end();
        let compact: String = file.text.get(start..end)?.chars().filter(|c| !c.is_whitespace()).collect();
        #[expect(
            clippy::disallowed_methods,
            reason = "SwiftUI spells environment key paths as `\\.modelContext` and `\\.managedObjectContext`"
        )]
        if compact.contains(r"(\.modelContext)") {
            return Some(ResolvedContext { kind: ContextKind::SwiftData, root: "ModelContext" });
        } else if compact.contains(r"(\.managedObjectContext)") {
            return Some(ResolvedContext { kind: ContextKind::CoreData, root: "NSManagedObjectContext" });
        }
    }
    None
}

fn resolve_self_member(file: &SourceFile, site: usize, member: &str, depth: usize) -> Option<ResolvedContext> {
    let syntax = &file.syntax;
    let owner = syntax.ancestors(site).find(|&a| {
        matches!(
            syntax.kind(a),
            NodeKind::Decl(PortKind::Struct | PortKind::Class | PortKind::Enum | PortKind::Actor | PortKind::Extension)
        )
    })?;
    if let Some(found) = find_member_var_decl(file, owner, member) {
        return resolve_var_decl_context(file, found, member, depth);
    }
    if syntax.kind(owner) == NodeKind::Decl(PortKind::Extension)
        && let Some(ext_name) = type_header_name(file, owner)
    {
        for ty in syntax
            .of_kind(NodeKind::Decl(PortKind::Struct))
            .chain(syntax.of_kind(NodeKind::Decl(PortKind::Class)))
            .chain(syntax.of_kind(NodeKind::Decl(PortKind::Actor)))
        {
            if type_header_name(file, ty) == Some(ext_name)
                && let Some(found) = find_member_var_decl(file, ty, member)
            {
                return resolve_var_decl_context(file, found, member, depth);
            }
        }
    }
    None
}

fn find_member_var_decl(file: &SourceFile, owner: usize, member: &str) -> Option<usize> {
    let syntax = &file.syntax;
    let block = syntax.children(owner).into_iter().find(|&c| syntax.kind(c) == NodeKind::MemberBlock)?;
    for item in syntax.children(block) {
        if !matches!(syntax.kind(item), NodeKind::Decl(PortKind::Var | PortKind::Let)) {
            continue;
        }
        let matches_name = syntax
            .children(item)
            .into_iter()
            .filter(|&c| syntax.kind(c) == NodeKind::PatternBinding)
            .flat_map(|b| syntax.children(b))
            .filter(|&c| syntax.kind(c) == NodeKind::IdentifierPattern)
            .any(|pat| bare(node_text(file, pat).trim()) == member);
        if matches_name {
            return Some(item);
        }
    }
    None
}

fn type_header_name(file: &SourceFile, decl: usize) -> Option<&str> {
    let tokens = code_slice(file, decl);
    let kw = tokens
        .iter()
        .position(|&t| matches!(file.code_text(t), "struct" | "class" | "enum" | "actor" | "extension"))?;
    let mut last = None;
    for &tok in &tokens[kw + 1..] {
        let text = file.code_text(tok);
        if matches!(text, ":" | "{" | "where" | "<") {
            break;
        }
        if text != "." {
            last = Some(bare(text));
        }
    }
    last
}

fn resolve_var_decl_context(file: &SourceFile, decl_node: usize, name: &str, depth: usize) -> Option<ResolvedContext> {
    let syntax = &file.syntax;
    // Check @Environment(\.modelContext) / @Environment(\.managedObjectContext)
    if let Some(env_ctx) = environment_context_attr(file, decl_node) {
        return Some(env_ctx);
    }
    let binding = syntax
        .children(decl_node)
        .into_iter()
        .filter(|&c| syntax.kind(c) == NodeKind::PatternBinding)
        .find(|&b| {
            syntax
                .children(b)
                .into_iter()
                .filter(|&c| syntax.kind(c) == NodeKind::IdentifierPattern)
                .any(|pat| bare(node_text(file, pat).trim()) == name)
        })
        .or_else(|| syntax.children(decl_node).into_iter().find(|&c| syntax.kind(c) == NodeKind::PatternBinding))?;

    if let Some(ann) = syntax.children(binding).into_iter().find(|&c| syntax.kind(c) == NodeKind::TypeAnnotation) {
        // Explicit annotation is authoritative: reject if it names a different type.
        return context_from_type_text(node_text(file, ann));
    }

    if let Some(init) = syntax.children(binding).into_iter().find(|&c| syntax.kind(c) == NodeKind::InitializerClause)
        && let Some(value) = syntax.children(init).last()
    {
        return resolve_context(file, value, depth);
    }
    None
}

fn environment_context_attr(file: &SourceFile, decl_node: usize) -> Option<ResolvedContext> {
    let syntax = &file.syntax;
    for child in syntax.children(decl_node) {
        if syntax.kind(child) != NodeKind::Attribute {
            continue;
        }
        let compact: String = node_text(file, child).chars().filter(|c| !c.is_whitespace()).collect();
        #[expect(
            clippy::disallowed_methods,
            reason = "SwiftUI spells environment key paths as `\\.modelContext` and `\\.managedObjectContext`"
        )]
        if compact.starts_with("@Environment(") || compact.starts_with("@SwiftUI.Environment(") {
            if compact.contains(r"(\.modelContext)") {
                return Some(ResolvedContext { kind: ContextKind::SwiftData, root: "ModelContext" });
            } else if compact.contains(r"(\.managedObjectContext)") {
                return Some(ResolvedContext { kind: ContextKind::CoreData, root: "NSManagedObjectContext" });
            }
        }
    }
    None
}

fn parameter_annotation_text(file: &SourceFile, param_node: usize) -> Option<&str> {
    let syntax = &file.syntax;
    syntax
        .children(param_node)
        .into_iter()
        .find(|&c| syntax.kind(c) == NodeKind::TypeAnnotation)
        .map(|ann| node_text(file, ann))
        .or_else(|| {
            let code = code_slice(file, param_node);
            let colon = code.iter().position(|&t| file.code_text(t) == ":")?;
            let start = file.code_token(code[colon]).end();
            let end = node_range(file, param_node).1;
            file.text.get(start..end)
        })
}

#[expect(
    clippy::disallowed_methods,
    reason = "Swift spells type annotations with leading `:`, optional suffixes `?`/`!`, and module qualification `.`"
)]
fn context_from_type_text(raw: &str) -> Option<ResolvedContext> {
    let mut written = raw.trim();
    written = written.strip_prefix(':').unwrap_or(written).trim();
    while let Some(rest) = written.strip_suffix('?').or_else(|| written.strip_suffix('!')) {
        written = rest.trim();
    }
    written = written.split('=').next()?.trim();
    let compact: String = written.chars().filter(|c| !c.is_whitespace()).collect();
    let compact = compact.strip_suffix(".init").unwrap_or(&compact);
    match compact {
        "NSManagedObjectContext" => {
            Some(ResolvedContext { kind: ContextKind::CoreData, root: "NSManagedObjectContext" })
        }
        "CoreData.NSManagedObjectContext" => Some(ResolvedContext { kind: ContextKind::CoreData, root: "CoreData" }),
        "ModelContext" => Some(ResolvedContext { kind: ContextKind::SwiftData, root: "ModelContext" }),
        "SwiftData.ModelContext" => Some(ResolvedContext { kind: ContextKind::SwiftData, root: "SwiftData" }),
        _ => None,
    }
}

fn enclosing_loops(file: &SourceFile, node: usize) -> Vec<usize> {
    let syntax = &file.syntax;
    let mut loops = Vec::new();
    let mut below = node;
    for ancestor in syntax.ancestors(node) {
        let kind = syntax.kind(ancestor);
        match kind {
            NodeKind::Decl(PortKind::Var | PortKind::Let)
                if (has_modifier_child(file, ancestor, "lazy")
                    || has_modifier_child(file, ancestor, "static")
                    || has_modifier_child(file, ancestor, "class"))
                    && syntax.kind(below) == NodeKind::PatternBinding =>
            {
                return Vec::new();
            }
            NodeKind::Decl(
                PortKind::Func
                | PortKind::Init
                | PortKind::Deinit
                | PortKind::Subscript
                | PortKind::Class
                | PortKind::Struct
                | PortKind::Enum
                | PortKind::Actor
                | PortKind::Protocol
                | PortKind::Extension,
            ) => break,
            NodeKind::WhileStmt | NodeKind::RepeatStmt => loops.push(ancestor),
            NodeKind::ForStmt => {
                if !is_iterated_sequence(file, ancestor, below) {
                    loops.push(ancestor);
                }
            }
            NodeKind::ClosureExpr => {
                if iterates_closure(file, ancestor) {
                    loops.push(ancestor);
                } else {
                    break;
                }
            }
            _ => {}
        }
        below = ancestor;
    }
    loops
}

fn iterates_closure(file: &SourceFile, closure: usize) -> bool {
    let syntax = &file.syntax;
    let mut call = syntax.parent(closure);
    while let Some(node) = call.filter(|&node| {
        matches!(syntax.kind(node), NodeKind::LabeledExpr | NodeKind::ArgumentList | NodeKind::TrailingClosure)
    }) {
        call = syntax.parent(node);
    }
    let Some(call) = call.filter(|&node| syntax.kind(node) == NodeKind::FunctionCallExpr) else {
        return false;
    };
    let Some(callee) = syntax.children(call).first() else { return false };
    let Some(method) = accessed_member(file, callee) else { return false };
    match method {
        "forEach" | "filter" | "allSatisfy" | "removeAll" | "drop" | "prefix" | "firstIndex" | "lastIndex"
        | "sorted" | "sort" | "min" | "max" | "split" | "reduce" | "first" | "last" | "contains" => true,
        "map" | "compactMap" | "flatMap" => {
            let Some(base) = syntax.children(callee).first() else { return false };
            is_sequence_receiver(file, base)
        }
        _ => false,
    }
}

fn is_sequence_receiver(file: &SourceFile, base: usize) -> bool {
    let syntax = &file.syntax;
    let base = ungroup(file, base);
    match syntax.kind(base) {
        NodeKind::OptionalChainingExpr => false,
        NodeKind::CollectionExpr => true,
        NodeKind::SequenceExpr => syntax.children(base).iter().any(|part| {
            syntax.kind(part) == NodeKind::BinaryOperatorExpr && matches!(node_text(file, part).trim(), "..<" | "...")
        }),
        NodeKind::FunctionCallExpr => {
            let Some(callee) = syntax.children(base).first() else { return false };
            matches!(
                accessed_member(file, callee),
                Some(
                    "filter"
                        | "map"
                        | "compactMap"
                        | "flatMap"
                        | "enumerated"
                        | "reversed"
                        | "sorted"
                        | "prefix"
                        | "dropFirst"
                        | "dropLast"
                        | "split"
                )
            ) || matches!(node_text(file, callee).trim(), "Array" | "Set" | "ContiguousArray" | "zip")
        }
        _ => Types::of(file).nominal(base).is_some_and(|name| {
            matches!(
                name,
                "Array"
                    | "ArraySlice"
                    | "ContiguousArray"
                    | "Set"
                    | "Dictionary"
                    | "String"
                    | "Substring"
                    | "Range"
                    | "ClosedRange"
            )
        }),
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "in Swift's grammar an operator ending in `=` other than comparisons is an assignment operator"
)]
fn updates_fetch_offset_in_loop(file: &SourceFile, loop_node: usize) -> bool {
    let syntax = &file.syntax;
    for seq in syntax.of_kind_within(NodeKind::SequenceExpr, loop_node) {
        let parts = syntax.children(seq);
        let Some([target, op]) = parts.first_chunk() else { continue };
        let op_text = node_text(file, op).trim();
        let is_assign = syntax.kind(op) == NodeKind::AssignmentExpr
            || (syntax.kind(op) == NodeKind::BinaryOperatorExpr
                && op_text.ends_with('=')
                && !matches!(op_text, "==" | "!=" | "<=" | ">=" | "===" | "!=="));
        if !is_assign {
            continue;
        }
        let target = ungroup(file, target);
        let writes_offset = match syntax.kind(target) {
            NodeKind::MemberAccessExpr => accessed_member(file, target) == Some("fetchOffset"),
            NodeKind::DeclReferenceExpr => bare(node_text(file, target).trim()) == "fetchOffset",
            _ => false,
        };
        if writes_offset {
            return true;
        }
    }
    false
}
