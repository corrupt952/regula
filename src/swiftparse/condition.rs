// Ported from swiftlang/swift lib/ASTGen/Sources/ASTGen/CompilerBuildConfiguration.swift (evaluatePoundIfCondition,
// shouldEvaluate == false) and swift-syntax Sources/SwiftIfConfig/IfConfigEvaluation.swift and
// Sources/SwiftOperators/OperatorTable+Folding.swift (swift-6.4.2-RELEASE) and translated to Rust.
// Copyright (c) 2014 - 2025 Apple Inc. and the Swift project authors.
// Licensed under Apache License v2.0 with Runtime Library Exception; see LICENSE-swift.txt.

use crate::swiftparse::tree::{Node, NodeKind};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Conjunction,
    Disjunction,
    Absent(u8),
}

#[derive(Clone, Copy)]
enum Kind {
    And,
    Or,
    Other,
}

#[derive(Clone, Copy)]
struct Operator {
    kind: Kind,
    group: Option<Group>,
    cast: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Relation {
    Higher,
    Lower,
    Unrelated,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Associativity {
    Left,
    Right,
    None,
}

#[derive(Clone, Copy)]
struct Bound {
    group: Option<Group>,
    strict: bool,
}

pub(crate) struct Condition {
    pub(crate) skips_clause: bool,
    pub(crate) has_error: bool,
}

pub(crate) fn evaluate(src: &[u8], nodes: &[Node], base: usize) -> Condition {
    let nodes = &nodes[base..];
    let first = |i: usize| (nodes[i].first as usize).saturating_sub(base);
    let mut values = vec![false; nodes.len()];
    let mut has_error = false;
    let mut children = Vec::new();
    let mut operators = Vec::new();
    let mut operands = Vec::new();
    for i in 0..nodes.len() {
        children.clear();
        let mut j = i;
        while j > first(i) {
            let child = j - 1;
            children.push(child);
            j = first(child);
        }
        children.reverse();
        let node = nodes[i];
        values[i] = match node.kind {
            NodeKind::SequenceExpr => {
                operators.clear();
                operands.clear();
                for &child in &children {
                    let operator = match nodes[child].kind {
                        NodeKind::BinaryOperatorExpr => {
                            match &src[nodes[child].start as usize..nodes[child].end as usize] {
                                b"&&" => Operator { kind: Kind::And, group: Some(Group::Conjunction), cast: false },
                                b"||" => Operator { kind: Kind::Or, group: Some(Group::Disjunction), cast: false },
                                _ => {
                                    has_error = true;
                                    Operator { kind: Kind::Other, group: None, cast: false }
                                }
                            }
                        }
                        NodeKind::TernaryExpr => {
                            Operator { kind: Kind::Other, group: Some(Group::Absent(0)), cast: false }
                        }
                        NodeKind::AssignmentExpr => {
                            Operator { kind: Kind::Other, group: Some(Group::Absent(1)), cast: false }
                        }
                        NodeKind::IsExpr | NodeKind::AsExpr => {
                            Operator { kind: Kind::Other, group: Some(Group::Absent(2)), cast: true }
                        }
                        NodeKind::ArrowExpr => {
                            Operator { kind: Kind::Other, group: Some(Group::Absent(3)), cast: false }
                        }
                        _ => {
                            operands.push(values[child]);
                            continue;
                        }
                    };
                    if operands.len() == operators.len() {
                        operands.push(false);
                    }
                    operators.push(operator);
                    if operator.cast {
                        operands.push(false);
                    }
                }
                while operands.len() <= operators.len() {
                    operands.push(false);
                }
                let mut fold = Fold { operators: &operators, values: &operands, has_error: false };
                let mut at = 0;
                let value = fold.fold(operands[0], &mut at, Bound { group: None, strict: false });
                has_error |= fold.has_error;
                value
            }
            NodeKind::PrefixOperatorExpr => match children.as_slice() {
                [operand] => {
                    src[node.start as usize..nodes[*operand].start as usize].trim_ascii() == b"!" && values[*operand]
                }
                _ => false,
            },
            NodeKind::LabeledExpr => match children.as_slice() {
                [expression] => nodes[*expression].start == node.start && values[*expression],
                _ => false,
            },
            NodeKind::TupleExpr => match children.as_slice() {
                [element] => nodes[*element].kind == NodeKind::LabeledExpr && values[*element],
                _ => false,
            },
            NodeKind::FunctionCallExpr => children.first().is_some_and(|&callee| {
                nodes[callee].kind == NodeKind::DeclReferenceExpr
                    && matches!(
                        &src[nodes[callee].start as usize..nodes[callee].end as usize],
                        b"swift" | b"compiler" | b"_compiler_version"
                    )
            }),
            _ => false,
        };
    }
    let allows = values.last().copied().unwrap_or(false);
    Condition { skips_clause: has_error || allows, has_error }
}

struct Fold<'a> {
    operators: &'a [Operator],
    values: &'a [bool],
    has_error: bool,
}

impl Fold<'_> {
    fn precedence(&mut self, start: Group, end: Group) -> Relation {
        if start == end {
            return Relation::Unrelated;
        }
        match (start, end) {
            (Group::Conjunction, Group::Disjunction) => Relation::Higher,
            (Group::Disjunction, Group::Conjunction) => Relation::Lower,
            _ => {
                self.has_error = true;
                Relation::Unrelated
            }
        }
    }

    fn should_consider(&mut self, group: Option<Group>, bound: Bound) -> bool {
        let Some(bound_group) = bound.group else { return true };
        let Some(group) = group else { return false };
        if group == bound_group {
            return !bound.strict;
        }
        self.precedence(group, bound_group) != Relation::Lower
    }

    fn associativity(&mut self, first: Option<Group>, second: Option<Group>) -> Associativity {
        let (Some(first), Some(second)) = (first, second) else { return Associativity::None };
        if first == second {
            if matches!(first, Group::Absent(_)) {
                self.has_error = true;
                return Associativity::None;
            }
            return Associativity::Left;
        }
        match self.precedence(first, second) {
            Relation::Higher => Associativity::Left,
            Relation::Lower => Associativity::Right,
            Relation::Unrelated => Associativity::None,
        }
    }

    fn make(&self, lhs: bool, operator: Operator, rhs: bool) -> bool {
        match operator.kind {
            Kind::And => lhs || rhs,
            Kind::Or => lhs && rhs,
            Kind::Other => false,
        }
    }

    fn fold(&mut self, lhs: bool, at: &mut usize, bound: Bound) -> bool {
        if *at >= self.operators.len() {
            return lhs;
        }
        let mut lhs = lhs;
        let mut op1 = self.operators[*at];
        if !self.should_consider(op1.group, bound) {
            return lhs;
        }
        let mut rhs = self.values[*at + 1];
        *at += 1;
        while *at < self.operators.len() {
            if op1.cast {
                lhs = self.make(lhs, op1, rhs);
                if *at >= self.operators.len() {
                    return lhs;
                }
                op1 = self.operators[*at];
                if !self.should_consider(op1.group, bound) {
                    return lhs;
                }
                rhs = self.values[*at + 1];
                *at += 1;
                continue;
            }
            let op2 = self.operators[*at];
            if !self.should_consider(op2.group, bound) {
                break;
            }
            match self.associativity(op1.group, op2.group) {
                Associativity::Left => {
                    lhs = self.make(lhs, op1, rhs);
                    op1 = op2;
                    rhs = self.values[*at + 1];
                    *at += 1;
                }
                Associativity::Right if op1.group != op2.group => {
                    rhs = self.fold(rhs, at, Bound { group: op1.group, strict: true });
                }
                Associativity::Right => {
                    rhs = self.fold(rhs, at, Bound { group: op1.group, strict: false });
                    lhs = self.make(lhs, op1, rhs);
                    if *at >= self.operators.len() {
                        return lhs;
                    }
                    return self.fold(lhs, at, bound);
                }
                Associativity::None => {
                    if op1.group.is_some() && op2.group.is_some() {
                        self.has_error = true;
                    }
                    lhs = self.make(lhs, op1, rhs);
                    return self.fold(lhs, at, bound);
                }
            }
        }
        self.make(lhs, op1, rhs)
    }
}
