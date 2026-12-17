use super::nodes::{accessed_member, bare, code_slice, node_range, node_text};
use super::strings;
use super::types::{ExpressionType, FLOATING_TYPES, Types, binary_precedence, ungroup};
use crate::module::Query;
use crate::norm::{Examples, Norm, Options, Reporter};
use crate::syntax::{NodeKind, SourceFile, TokenKind};

enum Nan<'a> {
    No,
    Typed(&'a str),
    Inferred,
    Bare,
    BareSignaling,
    Stored(String, String, bool),
    Returned(String, bool),
}

fn nan_of(file: &SourceFile, node: usize) -> Nan<'_> {
    let node = ungroup(file, node);
    if file.syntax.kind(node) != NodeKind::MemberAccessExpr {
        return Nan::No;
    }
    let text = node_text(file, node);
    let Some((base, member)) = text.rsplit_once('.') else { return Nan::No };
    match (base.trim(), member.trim()) {
        ("", "nan") => Nan::Bare,
        ("", "signalingNaN") => Nan::BareSignaling,
        (_, "nan" | "signalingNaN") if file.types().expression_type(node).is_some_and(|ty| ty.is_floating()) => {
            code_slice(file, node).first().map_or(Nan::No, |&token| Nan::Typed(bare(file.code_text(token))))
        }
        _ => Nan::No,
    }
}

pub(super) fn member_expression<'a>(
    file: &'a SourceFile,
    types: &Types<'_>,
    expression: usize,
) -> Option<(String, &'a str)> {
    let syntax = &file.syntax;
    let expression = ungroup(file, expression);
    let access = if syntax.kind(expression) == NodeKind::FunctionCallExpr {
        syntax.children(expression).first()?
    } else {
        expression
    };
    let member = accessed_member(file, access)?;
    let [base] = syntax.children(access).exact()?;
    let base = ungroup(file, base);
    if let Some(owner) = super::metrics::operand_owner(file, types, base) {
        return Some((owner, member));
    }
    let receiver = if syntax.kind(base) == NodeKind::FunctionCallExpr { syntax.children(base).first()? } else { base };
    if !matches!(syntax.kind(receiver), NodeKind::DeclReferenceExpr | NodeKind::MemberAccessExpr) {
        return None;
    }
    let tokens = code_slice(file, receiver);
    let first = *tokens.first()?;
    let name = bare(file.code_text(first));
    let at = file.code_token(first).start();
    if file.bindings().hides(name, at)
        && !file.bindings().declared_by(name, at).is_some_and(|decl| file.decls[decl].kind.is_type())
    {
        return None;
    }
    tokens
        .iter()
        .enumerate()
        .all(|(at, &token)| {
            if at % 2 == 0 {
                matches!(file.code_token(token).kind, TokenKind::Ident | TokenKind::RawIdent)
            } else {
                file.code_text(token) == "."
            }
        })
        .then(|| (tokens.iter().map(|&token| bare(file.code_text(token))).collect(), member))
}

fn bare_against(file: &SourceFile, types: &Types<'_>, bare: &Nan<'_>, other: usize, optional: bool) -> Nan<'static> {
    if let Some(ty) = types.expression_type(other) {
        return typed_against(&ty, optional);
    }
    let other = ungroup(file, other);
    if types.nominal(other).is_some() {
        return Nan::No;
    }
    let syntax = &file.syntax;
    if let Some((owner, member)) = member_expression(file, types, other) {
        return Nan::Stored(owner, member.to_string(), matches!(bare, Nan::Bare));
    }
    if syntax.kind(other) == NodeKind::FunctionCallExpr
        && let Some(callee) = syntax.children(other).first()
        && syntax.kind(callee) == NodeKind::DeclReferenceExpr
    {
        let function = node_text(file, callee).trim().to_string();
        return Nan::Returned(function, matches!(bare, Nan::Bare));
    }
    if matches!(bare, Nan::Bare) { Nan::Bare } else { Nan::No }
}

fn comparison_boundary(file: &SourceFile, node: usize) -> bool {
    match file.syntax.kind(node) {
        NodeKind::AssignmentExpr | NodeKind::TernaryExpr => true,
        NodeKind::BinaryOperatorExpr => binary_precedence(node_text(file, node)).is_some_and(|level| level <= 5),
        _ => false,
    }
}

fn against(file: &SourceFile, bare: &Nan<'_>, parts: &[usize], optional: bool) -> Nan<'static> {
    let types = file.types();
    if let [only] = parts {
        return bare_against(file, &types, bare, *only, optional);
    }
    match types.sequence_type(parts) {
        Some(ty) => typed_against(&ty, optional),
        None if matches!(bare, Nan::Bare) => Nan::Bare,
        None => Nan::No,
    }
}

fn typed_against(ty: &ExpressionType<'_>, optional: bool) -> Nan<'static> {
    if ty.is_floating() || optional && ty.unwrapped().is_some_and(ExpressionType::is_floating) {
        Nan::Inferred
    } else {
        Nan::No
    }
}

fn pattern_subject(file: &SourceFile, pattern: usize) -> Option<usize> {
    let syntax = &file.syntax;
    let holder = syntax
        .ancestors(pattern)
        .find(|&ancestor| matches!(syntax.kind(ancestor), NodeKind::ConditionElement | NodeKind::SwitchCaseLabel))?;
    if syntax.kind(holder) == NodeKind::ConditionElement {
        let parts = syntax.children(holder);
        let subject = parts.last()?;
        let tokens = code_slice(file, holder);
        let value =
            tokens.partition_point(|&token| file.code_token(token).start() < syntax.nodes[subject].start as usize);
        return (parts.first() == Some(pattern)
            && file.code_text(*tokens.first()?) == "case"
            && file.code_text(*tokens.get(value.checked_sub(1)?)?) == "=")
            .then_some(subject);
    }
    let switch = syntax.ancestors(holder).find(|&ancestor| syntax.kind(ancestor) == NodeKind::SwitchExpr)?;
    syntax.children(switch).first()
}

fn report(reporter: &mut Reporter, nan: &Nan<'_>, start: usize, end: usize, message: String) {
    if matches!(nan, Nan::No) {
        return;
    }
    reporter.report(start, end, message);
    match nan {
        Nan::Typed(root) => reporter.unless(Query::Global((*root).to_string())),
        Nan::Bare => reporter.unless(Query::DeclaresMember("nan")),
        Nan::Stored(owner, member, bare) => {
            let written = FLOATING_TYPES.iter().map(|name| (*name).to_string()).collect();
            let if_unknown = bare.then(|| Box::new(Query::Not(Box::new(Query::DeclaresMember("nan")))));
            let typed = Query::StoredOfType { owner: owner.clone(), member: member.clone(), written, if_unknown };
            reporter.unless(Query::Not(Box::new(typed)));
        }
        Nan::Returned(function, bare) => {
            let floating = FLOATING_TYPES.iter().map(|name| (*name).to_string()).collect();
            let typed = Query::ReturnsType(function.clone(), floating);
            let shown = if *bare {
                Query::Either(Box::new(typed), Box::new(Query::Not(Box::new(Query::DeclaresMember("nan")))))
            } else {
                typed
            };
            reporter.unless(Query::Not(Box::new(shown)));
        }
        _ => {}
    }
}

pub(super) struct NanComparison;

impl Norm for NanComparison {
    norm_meta! {
        id: "nan-comparison",
        known_problems: &[
            "When the other value has an unresolved type, `.nan` is checked only if the run declares no member named `nan`, and `.signalingNaN` is left alone because `FloatingPointClassification` also has that case. Member types can be read from project declarations and available Swift SDK interfaces. Types may still be unresolved for members declared only in C or Objective-C headers, closures without a supported written signature, and expressions that require overload or contextual type resolution. Write `Double.nan` or annotate the other value to make the floating-point type explicit.",
        ],
        group: Lint,
        description: "Test for NaN with `.isNaN`; NaN is unequal to everything, itself included, so comparing with `.nan` or matching a `case .nan` never holds",
        source: Community,
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        #[expect(clippy::disallowed_methods, reason = "a quick rejection; the tree decides")]
        if !file.text.contains("nan") && !file.text.contains("NaN") {
            return Ok(());
        }
        let syntax = &file.syntax;
        let first_finding = reporter.findings.len();
        for sequence in syntax.of_kind(NodeKind::SequenceExpr) {
            let parts: Vec<_> = syntax.children(sequence).into_iter().collect();
            for (position, &part) in parts.iter().enumerate() {
                if position == 0 || position + 1 >= parts.len() || syntax.kind(part) != NodeKind::BinaryOperatorExpr {
                    continue;
                }
                let operator = node_text(file, part);
                if !matches!(operator, "==" | "!=" | "<" | ">" | "<=" | ">=") {
                    continue;
                }
                let (left, right) = (nan_of(file, parts[position - 1]), nan_of(file, parts[position + 1]));
                let optional = matches!(operator, "==" | "!=");
                let other_root = match (&left, &right) {
                    (Nan::Typed(left), Nan::Typed(right)) if left != right => Some(*right),
                    _ => None,
                };
                let nan = match (left, right) {
                    (typed @ Nan::Typed(_), _) | (_, typed @ Nan::Typed(_)) => typed,
                    (Nan::Bare, Nan::Bare) => Nan::Bare,
                    (bare @ (Nan::Bare | Nan::BareSignaling), Nan::No) => {
                        let side = &parts[position + 1..];
                        let end = side.iter().position(|&part| comparison_boundary(file, part)).unwrap_or(side.len());
                        against(file, &bare, &side[..end], optional)
                    }
                    (Nan::No, bare @ (Nan::Bare | Nan::BareSignaling)) => {
                        let side = &parts[..position];
                        let start =
                            side.iter().rposition(|&part| comparison_boundary(file, part)).map_or(0, |at| at + 1);
                        against(file, &bare, &side[start..], optional)
                    }
                    _ => Nan::No,
                };
                if matches!(nan, Nan::No) || !file.types().standard_operator(operator) {
                    continue;
                }
                let (start, end) = node_range(file, part);
                let result = if operator == "!=" { "true" } else { "false" };
                report(
                    reporter,
                    &nan,
                    start,
                    end,
                    format!("`{operator}` with NaN is always {result}; test the value with `.isNaN` instead."),
                );
                if let Some(root) = other_root {
                    reporter.unless(Query::Global(root.to_string()));
                }
                reporter.unless(Query::Global(operator.to_string()));
            }
        }
        for pattern in syntax.of_kind(NodeKind::ExpressionPattern) {
            let Some([value]) = syntax.children(pattern).exact() else { continue };
            let (start, end) = node_range(file, value);
            let nan = match nan_of(file, value) {
                bare @ (Nan::Bare | Nan::BareSignaling) => match pattern_subject(file, pattern) {
                    Some(subject) => against(file, &bare, &[subject], true),
                    None if matches!(bare, Nan::Bare) => Nan::Bare,
                    None => Nan::No,
                },
                nan => nan,
            };
            report(
                reporter,
                &nan,
                start,
                end,
                "A `case` for NaN never matches; test the value with `.isNaN` instead.".to_string(),
            );
        }
        Query::batch_member_types(&mut reporter.findings[first_finding..]);
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "if value.isNaN { reset() }",
                "let ok = !ratio.isNaN && ratio > 0",
                "let fallback = Double.nan",
                "if mode == .nano { run() }",
                "switch state {\ncase .ready: run()\ndefault: break\n}",
                "switch value.floatingPointClass {\ncase .quietNaN, .signalingNaN: reset()\ndefault: break\n}",
                "enum Reading {\n  case nan, value(Int)\n}\nfunc f(r: Reading) -> Bool { r == .nan }",
                "func f(x: Double) -> Bool { x.floatingPointClass == .signalingNaN }",
                "func f(kind: FloatingPointClassification) -> Bool { kind != .signalingNaN }",
                "func f(x: Double) -> Bool { x * unknown() == .signalingNaN }",
                "struct Gauge {\n  static let nan = Gauge()\n}\nfunc f(g: Gauge) -> Bool { g == .nan }",
            ]),
            invalid: strings(&[
                "if value == .nan { reset() }",
                "enum Reading {\n  case nan\n}\nlet ratio: Double = 1\nlet broken = ratio == .nan",
                "let broken = ratio != Double.nan",
                "guard Float.nan < limit else { return }",
                "switch value {\ncase .nan: reset()\ndefault: use(value)\n}",
                "if x == CGFloat.signalingNaN { stop() }",
                "enum Reading {\n  case nan, value(Int)\n}\nfunc f(x: Double) -> Bool { x == Double.nan }",
                "let ratio: Double = 1\nlet broken = ratio == .signalingNaN",
                "let ratio: Double = 1\nswitch ratio {\ncase .signalingNaN: reset()\ndefault: break\n}",
                "enum Reading {\n  case nan\n}\nfunc f(x: Float) -> Bool { x == .nan }",
                "func f(x: CGFloat) -> Bool { x == .signalingNaN }",
                "func f(x: Swift.Float16) {\n  switch x {\n  case .signalingNaN: break\n  default: break\n  }\n}",
                "enum Reading {\n  case nan\n}\nfunc f(x: Double) -> Bool { x * 2 == .nan }",
                "func f(x: Float, y: Float) -> Bool { .signalingNaN != x - y }",
            ]),
            ..Examples::default()
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn nanComparison_WithNestedExpressions_UsesTheirFloatingPointTypes() {
        let declarations = r#"
enum Reading { case nan, signalingNaN }
let values: [[Double]] = [[1]]
let lookup: [String: [Float]] = ["x": [1]]
let byKey: [String: Double] = ["x": 1]
let optional: CGFloat? = 1
let unknown: Any = 1.0
let flag = true
let result: () -> Float = { 1 }
let closure = { (x: Double) -> Double in x }
let inferred = [[1, 2.5]]
"#;
        for comparison in [
            "{ () -> Double in 1 }() == .nan",
            "({ () -> CGFloat in 1 })() == .signalingNaN",
            "result() == .nan",
            "closure(1) != .signalingNaN",
            "values[0][0] == .signalingNaN",
            "lookup[\"x\"]![0] == .nan",
            "lookup[\"x\", default: [Float(1)]][0] == .signalingNaN",
            "inferred[0][0] == .nan",
            r#"byKey["x"] ?? 0 == .nan"#,
            r#".signalingNaN == byKey["x"]!"#,
            "((values[0][0])) == .nan",
            "(flag ? values[0][0] : Double(2)) == .nan",
            "(flag ? Float(1) : Float(2)) == .signalingNaN",
            "optional! == .nan",
            "optional ?? CGFloat(0) == .signalingNaN",
            ".nan != optional ?? 0",
            "(unknown as! Double) < .signalingNaN",
            "(unknown as? Float)! == .nan",
            "unknown as? Double == .signalingNaN",
            "((unknown as? Double) ?? 0) == .nan",
            "1 as Double == .nan",
            "Float(1) == .signalingNaN",
            "CGFloat(Float(1)) == .signalingNaN",
            "Swift.Double(1) == .signalingNaN",
            "1 == (Swift.Double.nan)",
            "values[0][0] == (.nan)",
            "Double(\"1\")! == .signalingNaN",
            "-values[0][0] != .nan",
            "+Float(1) == .signalingNaN",
            "(values[0][0] * 2 + 1) == .nan",
            "1.0 + 2 == .signalingNaN",
        ] {
            let source = format!("{declarations}\nlet comparison = {comparison}\n");
            assert_eq!(crate::module::settled(NanComparison, &[&source])[0].len(), 1, "{comparison}");
        }
    }

    #[test]
    fn nanComparison_WithUnresolvedOrNonFloatingExpressions_LeavesThemAlone() {
        let declarations = r#"
enum Reading { case nan, signalingNaN }
func makeReading() -> Reading { .nan }
func + (left: Reading, right: Reading) -> Reading { left }
let flags = true
let readings = [[makeReading()]]
let classifications: [String: FloatingPointClassification] = [:]
let mystery: Any = 1
let mixed: [Any] = [1, "x"]
let one = 1
let typed = { () -> Reading in .nan }
"#;
        for comparison in [
            "readings[0][0] == .nan",
            "classifications[\"x\"]! == .signalingNaN",
            "(flags ? makeReading() : makeReading()) == .nan",
            "(mystery as? Reading ?? makeReading()) == .nan",
            "(mystery as! Reading) == .nan",
            "typed() == .nan",
            "{ makeReading() }() == .nan",
            "{ () -> Int in 1 }() == .nan",
            "mixed[0] == .nan",
            "[1.0, \"x\"][0] == .signalingNaN",
            "(one + 2) == .signalingNaN",
            "makeReading() + makeReading() == .nan",
            "Float(1) * unknown() == .signalingNaN",
            "Double(1) <+> Double(2) == .signalingNaN",
            "Float(exactly: 1) as Any == .nan",
        ] {
            let source = format!("{declarations}\nlet comparison = {comparison}\n");
            assert!(crate::module::settled(NanComparison, &[&source])[0].is_empty(), "{comparison}");
        }
        let shadowed =
            "struct Double { static let signalingNaN = Double() }\nlet x = Double()\nlet y = x == .signalingNaN";
        assert!(crate::module::settled(NanComparison, &[shadowed])[0].is_empty());
        let shadowed = "enum Reading { case nan }\nfunc f(Double: Reading, other: Reading) -> Bool { Double == other && other == Double.nan }";
        assert!(crate::module::settled(NanComparison, &[shadowed])[0].is_empty());
        let shadowed = "struct Double { static let nan = Double() }\nlet x = Double()\nlet y = x == Double.nan";
        assert!(crate::module::settled(NanComparison, &[shadowed])[0].is_empty());
    }

    #[test]
    fn nanComparison_WithAnOverloadedComparison_LeavesTheOperandTypeUnresolved() {
        let declarations = "enum Reading { case signalingNaN }\nfunc == (lhs: Double, rhs: Reading) -> Bool { true }";
        let comparison = "let value = Double(1) == .signalingNaN";
        let same_file = format!("{declarations}\n{comparison}");
        assert!(crate::module::settled(NanComparison, &[&same_file])[0].is_empty());
        assert!(crate::module::settled(NanComparison, &[declarations, comparison])[1].is_empty());
    }

    #[test]
    fn nanComparison_WithACompoundSwitchSubject_UsesItsResultType() {
        let source = r#"
enum Reading { case nan }
let readings: [[Double]] = [[1]]
switch readings[0][0] {
case .nan: break
default: break
}
switch { () -> FloatingPointClassification in .signalingNaN }() {
case .signalingNaN: break
default: break
}
"#;
        assert_eq!(crate::module::settled(NanComparison, &[source])[0].len(), 1);
    }

    #[test]
    fn nanComparison_WithConditionalCasePatterns_UsesTheMatchedValue() {
        for condition in [
            "if case .signalingNaN = value {}",
            "guard case .signalingNaN = value else { return }",
            "while case .signalingNaN = value { break }",
            "switch flag { default: if case .signalingNaN = value {} }",
        ] {
            for (ty, expected) in [("Double", 1), ("FloatingPointClassification", 0)] {
                let source = format!("func check(value: {ty}, flag: Bool) {{ {condition} }}");
                let found = crate::module::settled(NanComparison, &[&source]);
                assert_eq!(found[0].len(), expected, "{source}");
            }
        }
    }

    #[test]
    fn nanComparison_WithExplicitFloatingPointNames_RespectsCrossFileShadowing() {
        for (ty, comparison) in [
            ("Double", "func check(x: Double) -> Bool { Double.nan == x }"),
            ("Float", "func check(x: Float) -> Bool { x == Float.nan }"),
            ("Double", "func check(x: Double) { switch x { case Double.nan: break; default: break } }"),
        ] {
            let shadow = format!("enum {ty}: Equatable {{ case nan }}");
            assert_eq!(crate::module::settled(NanComparison, &[comparison])[0].len(), 1, "{comparison}");
            assert!(crate::module::settled(NanComparison, &[comparison, &shadow])[0].is_empty(), "{comparison}");
        }
        let qualified = "func check(x: Swift.Double) -> Bool { Swift.Double.nan == x }";
        assert_eq!(crate::module::settled(NanComparison, &[qualified, "enum Double { case nan }"])[0].len(), 1);
        let both = "let comparison = Double.nan == Float64.nan";
        assert_eq!(crate::module::settled(NanComparison, &[both])[0].len(), 1);
        assert!(
            crate::module::settled(NanComparison, &[both, "struct Float64 { static let nan: Double = 1 }"])[0]
                .is_empty()
        );
    }

    #[test]
    fn nanComparison_WithAPropertyOfATypeInAnotherFile_ReadsTheStoredType() {
        let compare = |stored: &str, against: &str| {
            let owner = format!("struct Probe {{\n  var ratio: {stored}\n}}\n");
            let compared =
                format!("enum Reading {{\n  case nan\n}}\nfunc f(p: Probe) -> Bool {{ p.ratio == {against} }}\n");
            crate::module::settled(NanComparison, &[&owner, &compared])[1].len()
        };

        assert_eq!(compare("Double", ".nan"), 1);
        assert_eq!(compare("CGFloat", ".signalingNaN"), 1);
        assert_eq!(compare("Reading", ".nan"), 0);
        assert_eq!(compare("FloatingPointClassification", ".signalingNaN"), 0);
    }

    #[test]
    fn nanComparison_WithAClassMemberOrACallResult_ReadsTheWrittenType() {
        let compare = |declared: &str, compared: &str| {
            let source = format!("enum Reading {{\n  case nan\n}}\nfunc f(p: Probe) -> Bool {{ {compared} }}\n");
            crate::module::settled(NanComparison, &[declared, &source])[1].len()
        };
        let class = "final class Probe {\n  var ratio: Double = 0\n  var reading: Reading = .nan\n}\n";
        let functions = "final class Probe {}\nfunc ratio() -> CGFloat { 0 }\nfunc reading() -> Reading { .nan }\n";

        assert_eq!(compare(class, "p.ratio == .nan"), 1);
        assert_eq!(compare(class, "p.reading == .nan"), 0);
        assert_eq!(compare(functions, "ratio() == .signalingNaN"), 1);
        assert_eq!(compare(functions, "reading() == .nan"), 0);
        let methods = "final class Probe {\n  func ratio() -> Float { 0 }\n  func reading() -> Reading { .nan }\n}\n";
        assert_eq!(compare(methods, "p.ratio() == .nan"), 1);
        assert_eq!(compare(methods, "p.reading() == .nan"), 0);
    }

    #[test]
    fn nanComparison_WithSdkMembers_UsesTheirTypesBeforeTheBareNanHeuristic() {
        let (facts, directory) = crate::sdk::member_facts(&[
            ("Swift", "public struct Double {\n  public static var pi: Double { get }\n}\n"),
            (
                "Foundation",
                r#"public typealias TimeInterval = Swift.Double
public struct Date {
  public var timeIntervalSince1970: TimeInterval { get }
  public func seconds() -> TimeInterval
}
"#,
            ),
            ("CoreGraphics", "public struct CGPoint {\n  public var x: CGFloat { get }\n}\n"),
        ]);
        let sources = [
            "import Foundation\nenum Reading { case nan }\nfunc f(_ d: Date) -> Bool { d.timeIntervalSince1970 == .nan }",
            "func f() -> Bool { Double.pi == .nan }",
            "func f() -> Bool { Swift.Double.pi == .signalingNaN }",
            "import CoreGraphics\nfunc f(point: CGPoint) -> Bool { point.x == .signalingNaN }",
            "import Foundation\nfunc f(_ d: Date) -> Bool { d.seconds() == .signalingNaN }",
        ];
        let found = crate::module::settled_with_sdk(NanComparison, &sources, facts);
        std::fs::remove_dir_all(directory).unwrap();
        assert_eq!(found.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1, 1, 1, 1]);
    }

    #[test]
    fn nanComparison_WithANonFloatingSdkMember_LeavesBareNanAlone() {
        let (facts, directory) = crate::sdk::member_facts(&[(
            "Foundation",
            "public struct UUID {\n  public var uuidString: Swift.String { get }\n}\n",
        )]);
        let source = "import Foundation\nfunc f(_ u: UUID) -> Bool { u.uuidString == .nan }";
        let found = crate::module::settled_with_sdk(NanComparison, &[source], facts);
        std::fs::remove_dir_all(directory).unwrap();
        assert!(found[0].is_empty());
    }
}
