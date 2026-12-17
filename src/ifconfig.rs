use crate::syntax::{NodeKind, SourceFile};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClauseKind {
    If,
    ElseIf,
    Else,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Check {
    Os,
    Arch,
    TargetEnvironment,
    HasFeature,
    HasAttribute,
    Runtime,
    Endian,
    PointerBitWidth,
}

impl Check {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Os => "os",
            Self::Arch => "arch",
            Self::TargetEnvironment => "targetEnvironment",
            Self::HasFeature => "hasFeature",
            Self::HasAttribute => "hasAttribute",
            Self::Runtime => "_runtime",
            Self::Endian => "_endian",
            Self::PointerBitWidth => "_pointerBitWidth",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "os" => Self::Os,
            "arch" => Self::Arch,
            "targetEnvironment" => Self::TargetEnvironment,
            "hasFeature" => Self::HasFeature,
            "hasAttribute" => Self::HasAttribute,
            "_runtime" => Self::Runtime,
            "_endian" => Self::Endian,
            "_pointerBitWidth" => Self::PointerBitWidth,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VersionCheck {
    Swift,
    Compiler,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Comparison {
    AtLeast,
    Below,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImportVersion {
    Version,
    UnderlyingVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConditionId(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Condition {
    Check { check: Check, argument: usize },
    CanImport { module: usize, version: Option<(ImportVersion, usize)> },
    Version { check: VersionCheck, comparison: Comparison, version: usize },
    Flag(usize),
    Literal(bool),
    Not(ConditionId),
    And(ConditionId, ConditionId),
    Or(ConditionId, ConditionId),
    Paren(ConditionId),
    Missing,
    Invalid(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Clause {
    pub node: usize,
    pub kind: ClauseKind,
    pub condition: Option<ConditionId>,
}

#[derive(Debug, Default)]
pub(crate) struct IfConditions {
    clauses: Vec<Clause>,
    conditions: Vec<Condition>,
}

impl IfConditions {
    pub(crate) fn clauses(&self) -> &[Clause] {
        &self.clauses
    }

    #[cfg(test)]
    pub(crate) fn clause(&self, node: usize) -> Option<&Clause> {
        let index = self.clauses.binary_search_by_key(&node, |clause| clause.node).ok()?;
        self.clauses.get(index)
    }

    pub(crate) fn get(&self, id: ConditionId) -> Condition {
        self.conditions[id.0 as usize]
    }
}

impl SourceFile {
    pub(crate) fn if_conditions(&self) -> &IfConditions {
        self.syntax.if_conditions.get_or_init(|| Box::new(Reader { file: self, conditions: Vec::new() }.read()))
    }
}

struct Reader<'a> {
    file: &'a SourceFile,
    conditions: Vec<Condition>,
}

impl Reader<'_> {
    fn read(mut self) -> IfConditions {
        let syntax = &self.file.syntax;
        let nodes = syntax.of_kind(NodeKind::IfConfigClause);
        let mut clauses = Vec::with_capacity(nodes.size_hint().0);
        for node in nodes {
            let start = syntax.nodes[node].start as usize;
            let directive = &self.file.text[start..];
            let kind = if directive.starts_with("#elseif") {
                ClauseKind::ElseIf
            } else if directive.starts_with("#else") {
                ClauseKind::Else
            } else {
                ClauseKind::If
            };
            let condition = (kind != ClauseKind::Else).then(|| self.clause_condition(node, start));
            clauses.push(Clause { node, kind, condition });
        }
        IfConditions { clauses, conditions: self.conditions }
    }

    fn clause_condition(&mut self, clause: usize, start: usize) -> ConditionId {
        let syntax = &self.file.syntax;
        let first = syntax.children(clause).first().filter(|&child| {
            let child_start = syntax.nodes[child].start as usize;
            !self.file.text[start..child_start].contains('\n')
        });
        let Some(expr) = first else { return self.push(Condition::Missing) };
        if self.trails_on_line(expr) {
            return self.push(Condition::Invalid(expr));
        }
        self.expr(expr)
    }

    fn trails_on_line(&self, expr: usize) -> bool {
        let file = self.file;
        let end = file.syntax.nodes[expr].end as usize;
        let next = file.code.partition_point(|&token| file.code_token(token).start() < end);
        file.code.get(next).is_some_and(|&token| !file.text[end..file.code_token(token).start()].contains('\n'))
    }

    fn push(&mut self, condition: Condition) -> ConditionId {
        self.conditions.push(condition);
        ConditionId((self.conditions.len() - 1) as u32)
    }

    fn text(&self, node: usize) -> &str {
        let node = &self.file.syntax.nodes[node];
        &self.file.text[node.start as usize..node.end as usize]
    }

    fn only_child(&self, node: usize) -> Option<usize> {
        let [child] = self.file.syntax.children(node).exact()?;
        Some(child)
    }

    fn prefix(&self, node: usize, operand: usize) -> &str {
        let nodes = &self.file.syntax.nodes;
        self.file.text[nodes[node].start as usize..nodes[operand].start as usize].trim()
    }

    fn label(&self, argument: usize, value: usize) -> Option<&str> {
        let nodes = &self.file.syntax.nodes;
        if nodes[argument].start == nodes[value].start {
            return None;
        }
        let label = self.prefix(argument, value);
        Some(label.strip_suffix(':').map_or(label, str::trim_end))
    }

    fn expr(&mut self, node: usize) -> ConditionId {
        let condition = match self.file.syntax.kind(node) {
            NodeKind::BooleanLiteralExpr => Condition::Literal(self.text(node) == "true"),
            NodeKind::DeclReferenceExpr if is_identifier(self.text(node)) => Condition::Flag(node),
            NodeKind::PrefixOperatorExpr => match self.only_child(node) {
                Some(operand) if self.prefix(node, operand) == "!" => {
                    let operand = self.expr(operand);
                    Condition::Not(operand)
                }
                _ => Condition::Invalid(node),
            },
            NodeKind::TupleExpr => match self.only_child(node).and_then(|element| self.unlabeled(element)) {
                Some(inner) => {
                    let inner = self.expr(inner);
                    Condition::Paren(inner)
                }
                None => Condition::Invalid(node),
            },
            NodeKind::SequenceExpr => return self.sequence(node),
            NodeKind::FunctionCallExpr => self.call(node),
            _ => Condition::Invalid(node),
        };
        self.push(condition)
    }

    fn unlabeled(&self, argument: usize) -> Option<usize> {
        if self.file.syntax.kind(argument) != NodeKind::LabeledExpr {
            return None;
        }
        let value = self.only_child(argument)?;
        self.label(argument, value).is_none().then_some(value)
    }

    fn sequence(&mut self, node: usize) -> ConditionId {
        let children = self.file.syntax.children(node);
        let operators_valid = children.len() % 2 == 1
            && children.iter().skip(1).step_by(2).all(|operator| {
                self.file.syntax.kind(operator) == NodeKind::BinaryOperatorExpr
                    && matches!(self.text(operator), "&&" | "||")
            });
        if !operators_valid {
            return self.push(Condition::Invalid(node));
        }
        let mut any: Option<ConditionId> = None;
        let mut all = self.expr(children.at(0));
        for at in (1..children.len()).step_by(2) {
            let right = self.expr(children.at(at + 1));
            if self.text(children.at(at)) == "&&" {
                all = self.push(Condition::And(all, right));
            } else {
                any = Some(match any {
                    Some(left) => self.push(Condition::Or(left, all)),
                    None => all,
                });
                all = right;
            }
        }
        match any {
            Some(left) => self.push(Condition::Or(left, all)),
            None => all,
        }
    }

    fn call(&self, node: usize) -> Condition {
        let syntax = &self.file.syntax;
        let Some([callee, arguments]) = syntax.children(node).exact() else { return Condition::Invalid(node) };
        if syntax.kind(callee) != NodeKind::DeclReferenceExpr || syntax.kind(arguments) != NodeKind::ArgumentList {
            return Condition::Invalid(node);
        }
        let arguments = syntax.children(arguments);
        let first = arguments.first().and_then(|argument| self.unlabeled(argument));
        let name = self.text(callee);
        let condition = match (name, first, arguments.len()) {
            ("canImport", Some(module), 1 | 2) if self.is_module(module) => {
                let version = match arguments.get(1) {
                    None => Some(None),
                    Some(argument) => self.only_child(argument).and_then(|value| {
                        let label = match self.label(argument, value) {
                            Some("_version") => ImportVersion::Version,
                            Some("_underlyingVersion") => ImportVersion::UnderlyingVersion,
                            _ => return None,
                        };
                        (self.is_version(value) || syntax.kind(value) == NodeKind::StringLiteralExpr)
                            .then_some(Some((label, value)))
                    }),
                };
                version.map(|version| Condition::CanImport { module, version })
            }
            ("swift" | "compiler", Some(bound), 1) if syntax.kind(bound) == NodeKind::PrefixOperatorExpr => {
                let check = if name == "swift" { VersionCheck::Swift } else { VersionCheck::Compiler };
                self.only_child(bound).filter(|&version| self.is_version(version)).and_then(|version| {
                    let comparison = match self.prefix(bound, version) {
                        ">=" => Comparison::AtLeast,
                        "<" => Comparison::Below,
                        _ => return None,
                    };
                    Some(Condition::Version { check, comparison, version })
                })
            }
            (_, Some(argument), 1)
                if syntax.kind(argument) == NodeKind::DeclReferenceExpr && is_identifier(self.text(argument)) =>
            {
                Check::named(name).map(|check| Condition::Check { check, argument })
            }
            _ => None,
        };
        condition.unwrap_or(Condition::Invalid(node))
    }

    fn is_module(&self, node: usize) -> bool {
        matches!(self.file.syntax.kind(node), NodeKind::DeclReferenceExpr | NodeKind::MemberAccessExpr)
            && self.text(node).split('.').all(|part| is_identifier(part.trim()))
    }

    fn is_version(&self, node: usize) -> bool {
        matches!(
            self.file.syntax.kind(node),
            NodeKind::IntegerLiteralExpr | NodeKind::FloatLiteralExpr | NodeKind::MemberAccessExpr
        ) && self.text(node).bytes().all(|byte| byte.is_ascii_digit() || byte == b'.')
    }
}

fn is_identifier(text: &str) -> bool {
    let text = text.strip_prefix('`').and_then(|text| text.strip_suffix('`')).unwrap_or(text);
    let mut chars = text.chars();
    chars.next().is_some_and(|first| first == '_' || first.is_alphabetic())
        && chars.all(|next| next == '_' || next.is_alphanumeric())
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn text(file: &SourceFile, node: usize) -> &str {
        let node = &file.syntax.nodes[node];
        &file.text[node.start as usize..node.end as usize]
    }

    fn render(file: &SourceFile, id: ConditionId) -> String {
        let conditions = file.if_conditions();
        match conditions.get(id) {
            Condition::Check { check, argument } => format!("{check:?}({})", text(file, argument)),
            Condition::CanImport { module, version: None } => format!("CanImport({})", text(file, module)),
            Condition::CanImport { module, version: Some((label, version)) } => {
                format!("CanImport({}, {label:?} {})", text(file, module), text(file, version))
            }
            Condition::Version { check, comparison, version } => {
                format!("{check:?}({comparison:?} {})", text(file, version))
            }
            Condition::Flag(node) => format!("Flag({})", text(file, node)),
            Condition::Literal(value) => format!("Literal({value})"),
            Condition::Not(operand) => format!("Not({})", render(file, operand)),
            Condition::And(left, right) => format!("And({}, {})", render(file, left), render(file, right)),
            Condition::Or(left, right) => format!("Or({}, {})", render(file, left), render(file, right)),
            Condition::Paren(inner) => format!("Paren({})", render(file, inner)),
            Condition::Missing => "Missing".to_string(),
            Condition::Invalid(node) => format!("Invalid({})", text(file, node)),
        }
    }

    fn clauses(source: &str) -> Vec<String> {
        let file = SourceFile::parse("A.swift", source.to_string());
        file.if_conditions()
            .clauses()
            .iter()
            .map(|clause| match clause.condition {
                Some(condition) => format!("{:?} {}", clause.kind, render(&file, condition)),
                None => format!("{:?}", clause.kind),
            })
            .collect()
    }

    fn condition(source: &str) -> String {
        let found = clauses(&format!("#if {source}\nlet x = 1\n#endif\n"));
        assert_eq!(found.len(), 1, "{source:?} {found:?}");
        found[0].strip_prefix("If ").unwrap_or(&found[0]).to_string()
    }

    macro_rules! classified_conditions {
        ($($test:ident: $source:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let source = $source;

                    assert_eq!(condition(source), $expected, "{source:?}");
                }
            )*
        };
    }

    classified_conditions! {
        ifConditions_WithOsMacOS_ClassifiesIt: "os(macOS)" => "Os(macOS)",
        ifConditions_WithArchArm64_ClassifiesIt: "arch(arm64)" => "Arch(arm64)",
        ifConditions_WithTargetEnvironmentSimulator_ClassifiesIt: "targetEnvironment(simulator)" => "TargetEnvironment(simulator)",
        ifConditions_WithHasFeatureStrictConcurrency_ClassifiesIt: "hasFeature(StrictConcurrency)" => "HasFeature(StrictConcurrency)",
        ifConditions_WithHasAttributeRetroactive_ClassifiesIt: "hasAttribute(retroactive)" => "HasAttribute(retroactive)",
        ifConditions_WithRuntimeObjC_ClassifiesIt: "_runtime(_ObjC)" => "Runtime(_ObjC)",
        ifConditions_WithEndianLittle_ClassifiesIt: "_endian(little)" => "Endian(little)",
        ifConditions_WithPointerBitWidth64_ClassifiesIt: "_pointerBitWidth(_64)" => "PointerBitWidth(_64)",
        ifConditions_WithCanImportUIKit_ClassifiesIt: "canImport(UIKit)" => "CanImport(UIKit)",
        ifConditions_WithCanImportADotB_ClassifiesIt: "canImport(A.B)" => "CanImport(A.B)",
        ifConditions_WithCanImportUIKitVersion1Dot2Dot3_ClassifiesIt: "canImport(UIKit, _version: 1.2.3)" => "CanImport(UIKit, Version 1.2.3)",
        ifConditions_WithCanImportUIKitVersion14_ClassifiesIt: "canImport(UIKit, _version: 14)" => "CanImport(UIKit, Version 14)",
        ifConditions_WithCanImportUIKitUnderlyingVersion2Dot0_ClassifiesIt: "canImport(UIKit, _underlyingVersion: 2.0)" => "CanImport(UIKit, UnderlyingVersion 2.0)",
        ifConditions_WithCanImportUIKitVersionQuote1Dot2Quote_ClassifiesIt: "canImport(UIKit, _version: \"1.2\")" => "CanImport(UIKit, Version \"1.2\")",
        ifConditions_WithSwiftAtLeast5Dot9_ClassifiesIt: "swift(>=5.9)" => "Swift(AtLeast 5.9)",
        ifConditions_WithSwiftBelow6_ClassifiesIt: "swift(<6)" => "Swift(Below 6)",
        ifConditions_WithCompilerAtLeast6Dot0Dot1_ClassifiesIt: "compiler(>=6.0.1)" => "Compiler(AtLeast 6.0.1)",
        ifConditions_WithCompilerBelow5Dot10_ClassifiesIt: "compiler(<5.10)" => "Compiler(Below 5.10)",
        ifConditions_WithDEBUG_ClassifiesIt: "DEBUG" => "Flag(DEBUG)",
        ifConditions_WithCOLLECTIONSSINGLEMODULE_ClassifiesIt: "COLLECTIONS_SINGLE_MODULE" => "Flag(COLLECTIONS_SINGLE_MODULE)",
        ifConditions_WithTrue_ClassifiesIt: "true" => "Literal(true)",
        ifConditions_WithFalse_ClassifiesIt: "false" => "Literal(false)",
        ifConditions_WithNotDEBUG_ClassifiesIt: "!DEBUG" => "Not(Flag(DEBUG))",
        ifConditions_WithNotParenthesizedNotDEBUG_ClassifiesIt: "!(!DEBUG)" => "Not(Paren(Not(Flag(DEBUG))))",
        ifConditions_WithNotOsIOS_ClassifiesIt: "!os(iOS)" => "Not(Os(iOS))",
        ifConditions_WithParenthesizedDEBUG_ClassifiesIt: "(DEBUG)" => "Paren(Flag(DEBUG))",
        ifConditions_WithAAndB_ClassifiesIt: "A && B" => "And(Flag(A), Flag(B))",
        ifConditions_WithAOrB_ClassifiesIt: "A || B" => "Or(Flag(A), Flag(B))",
        ifConditions_WithAAndBAndC_ClassifiesIt: "A && B && C" => "And(And(Flag(A), Flag(B)), Flag(C))",
        ifConditions_WithAOrBOrC_ClassifiesIt: "A || B || C" => "Or(Or(Flag(A), Flag(B)), Flag(C))",
        ifConditions_WithAOrBAndC_ClassifiesIt: "A || B && C" => "Or(Flag(A), And(Flag(B), Flag(C)))",
        ifConditions_WithAAndBOrC_ClassifiesIt: "A && B || C" => "Or(And(Flag(A), Flag(B)), Flag(C))",
        ifConditions_WithAAndBOrCAndDOrE_ClassifiesIt: "A && B || C && D || E" => "Or(Or(And(Flag(A), Flag(B)), And(Flag(C), Flag(D))), Flag(E))",
        ifConditions_WithParenthesizedAOrBAndC_ClassifiesIt: "(A || B) && C" => "And(Paren(Or(Flag(A), Flag(B))), Flag(C))",
        ifConditions_WithNotParenthesizedAOrB_ClassifiesIt: "!(A || B)" => "Not(Paren(Or(Flag(A), Flag(B))))",
        ifConditions_WithOsMacOSAndNotDEBUGOrCanImportUIKit_ClassifiesIt: "os(macOS) && !DEBUG || canImport(UIKit)" => "Or(And(Os(macOS), Not(Flag(DEBUG))), CanImport(UIKit))",
        ifConditions_WithOsIOSLineCommentPhones_ClassifiesIt: "os(iOS) // phones" => "Os(iOS)",
        ifConditions_WithOsIOSBlockCommentPhones_ClassifiesIt: "os(iOS) /* phones */" => "Os(iOS)",
        ifConditions_WithCanImportSwiftUIAndNewlineCanImportUIKit_ClassifiesIt: "(canImport(SwiftUI) &&\n  canImport(UIKit))" => "Paren(And(CanImport(SwiftUI), CanImport(UIKit)))",
        ifConditions_WithAOrNewlineB_ClassifiesIt: "A ||\n  B" => "Or(Flag(A), Flag(B))",
    }

    macro_rules! broken_conditions {
        ($($test:ident: $source:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let source = $source;

                    assert_eq!(condition(source), $expected, "{source:?}");
                }
            )*
        };
    }

    broken_conditions! {
        ifConditions_WithBrokenFOOJunk_MarksTheBrokenPartInvalid: "FOO junk" => "Invalid(FOO)",
        ifConditions_WithBrokenUnclosedOs_MarksTheBrokenPartInvalid: "os(" => "Invalid(os)",
        ifConditions_WithBrokenAEqualsB_MarksTheBrokenPartInvalid: "A == B" => "Invalid(A == B)",
        ifConditions_WithBrokenAAmpersandB_MarksTheBrokenPartInvalid: "A & B" => "Invalid(A & B)",
        ifConditions_WithBrokenMinusA_MarksTheBrokenPartInvalid: "-A" => "Invalid(-A)",
        ifConditions_WithBrokenParenthesizedListOfAAndB_MarksTheBrokenPartInvalid: "(A, B)" => "Invalid((A, B))",
        ifConditions_WithBrokenParenthesizedLabelXA_MarksTheBrokenPartInvalid: "(x: A)" => "Invalid((x: A))",
        ifConditions_WithBrokenANumber_MarksTheBrokenPartInvalid: "1" => "Invalid(1)",
        ifConditions_WithBrokenADotB_MarksTheBrokenPartInvalid: "A.B" => "Invalid(A.B)",
        ifConditions_WithBrokenOsMacOSIOS_MarksTheBrokenPartInvalid: "os(macOS, iOS)" => "Invalid(os(macOS, iOS))",
        ifConditions_WithBrokenOsXMacOS_MarksTheBrokenPartInvalid: "os(x: macOS)" => "Invalid(os(x: macOS))",
        ifConditions_WithBrokenOsQuoteMacOSQuote_MarksTheBrokenPartInvalid: "os(\"macOS\")" => "Invalid(os(\"macOS\"))",
        ifConditions_WithBrokenOsWithNoArgument_MarksTheBrokenPartInvalid: "os()" => "Invalid(os())",
        ifConditions_WithBrokenUnknownCheckX_MarksTheBrokenPartInvalid: "unknownCheck(x)" => "Invalid(unknownCheck(x))",
        ifConditions_WithBrokenSwift5Dot9_MarksTheBrokenPartInvalid: "swift(5.9)" => "Invalid(swift(5.9))",
        ifConditions_WithBrokenSwiftAbove5Dot9_MarksTheBrokenPartInvalid: "swift(>5.9)" => "Invalid(swift(>5.9))",
        ifConditions_WithBrokenSwiftAtLeastFive_MarksTheBrokenPartInvalid: "swift(>=five)" => "Invalid(swift(>=five))",
        ifConditions_WithBrokenCompilerAtLeast61_MarksTheBrokenPartInvalid: "compiler(>=6, 1)" => "Invalid(compiler(>=6, 1))",
        ifConditions_WithBrokenCanImportUIKitVersion1_MarksTheBrokenPartInvalid: "canImport(UIKit, version: 1)" => "Invalid(canImport(UIKit, version: 1))",
        ifConditions_WithBrokenCanImportUIKitVersionX_MarksTheBrokenPartInvalid: "canImport(UIKit, _version: x)" => "Invalid(canImport(UIKit, _version: x))",
        ifConditions_WithBrokenCanImport1_MarksTheBrokenPartInvalid: "canImport(1)" => "Invalid(canImport(1))",
        ifConditions_WithBrokenCanImportAVersion12_MarksTheBrokenPartInvalid: "canImport(A, _version: 1, 2)" => "Invalid(canImport(A, _version: 1, 2))",
        ifConditions_WithBrokenAAndBEqualsC_MarksTheBrokenPartInvalid: "A && B == C" => "Invalid(A && B == C)",
        ifConditions_WithBrokenAAndUnknownCheckX_MarksTheBrokenPartInvalid: "A && unknownCheck(x)" => "And(Flag(A), Invalid(unknownCheck(x)))",
        ifConditions_WithBrokenNotNotDEBUG_MarksTheBrokenPartInvalid: "!!DEBUG" => "Invalid(!!DEBUG)",
        ifConditions_WithBrokenNotParenthesizedMinusA_MarksTheBrokenPartInvalid: "!(-A)" => "Not(Paren(Invalid(-A)))",
    }

    #[test]
    fn ifConditions_WithElseifElseAndNesting_ReadsEveryClauseInNodeOrder() {
        let source = "#if os(macOS)\nimport AppKit\n#if DEBUG\nlet a = 1\n#else\nlet a = 2\n#endif\n#elseif canImport(UIKit)\nimport UIKit\n#else\nimport Foundation\n#endif\n";

        let found = clauses(source);

        assert_eq!(found, vec!["If Flag(DEBUG)", "Else", "If Os(macOS)", "ElseIf CanImport(UIKit)", "Else"]);
    }

    #[test]
    fn ifConditions_WithoutACondition_ReadsMissing() {
        assert_eq!(clauses("#if\nlet x = 1\n#endif\n"), vec!["If Missing"]);
        assert_eq!(clauses("#if A\n#elseif\nlet x = 1\n#endif\n"), vec!["If Flag(A)", "ElseIf Missing"]);
    }

    #[test]
    fn ifConditions_WithoutEndif_StillReadsTheClauses() {
        assert_eq!(clauses("#if A\nlet x = 1\n#else\nlet y = 2\n"), vec!["If Flag(A)", "Else"]);
    }

    #[test]
    fn ifConditions_InPostfixAndSwitchPositions_ReadsTheirClauses() {
        let source = "let v = x\n#if os(iOS)\n  .a\n#else\n  .b\n#endif\nfunc f() {\n  switch v {\n#if DEBUG\n  case 1: break\n#endif\n  default: break\n  }\n}\n";

        assert_eq!(clauses(source), vec!["If Os(iOS)", "Else", "If Flag(DEBUG)"]);
    }

    #[test]
    fn ifConditions_WithoutAnyIf_IsEmpty() {
        assert!(clauses("let x = 1\n").is_empty());
        assert!(clauses("").is_empty());
    }

    #[test]
    fn ifConditions_CalledTwice_ReadsTheFileOnce() {
        let file = SourceFile::parse("A.swift", "#if A\n#endif\n".to_string());

        let first: *const IfConditions = file.if_conditions();
        let second: *const IfConditions = file.if_conditions();

        assert!(std::ptr::eq(first, second));
    }

    #[test]
    fn clause_OfAClauseNode_FindsItsCondition() {
        let file = SourceFile::parse("A.swift", "#if A\n#elseif B\n#endif\n".to_string());
        let nodes: Vec<usize> = file.syntax.of_kind(NodeKind::IfConfigClause).collect();

        let second = file.if_conditions().clause(nodes[1]).copied();

        assert_eq!(second.map(|clause| clause.kind), Some(ClauseKind::ElseIf));
        assert!(file.if_conditions().clause(0).is_none());
    }
}
