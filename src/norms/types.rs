use super::nodes::{bare, closure_parameters, code_in, code_slice, node_text};
use crate::module::{FNV_OFFSET, fold};
use crate::syntax::{Bound, Decl, DeclKind, NodeKind, SourceFile, TokenKind, TypeFacts, TypeName};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ty {
    Bool,
    Int,
    Double,
    String,
}

impl Ty {
    pub(crate) fn literal_type_name(self) -> &'static str {
        LITERAL_TYPES[self as usize]
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Bool => "Bool",
            Self::Int => "Int",
            Self::Double => "Double",
            Self::String => "String",
        }
    }

    fn named(name: &str) -> Option<Self> {
        match name {
            "Bool" | "Swift.Bool" => Some(Self::Bool),
            "Int" | "Swift.Int" => Some(Self::Int),
            "Double" | "Swift.Double" => Some(Self::Double),
            "String" | "Swift.String" => Some(Self::String),
            _ => None,
        }
    }
}

pub(super) const FLOATING_TYPES: &[&str] = &["Double", "Float", "Float16", "Float32", "Float64", "Float80", "CGFloat"];
const INTEGER_TYPES: &[&str] =
    &["Int", "Int8", "Int16", "Int32", "Int64", "UInt", "UInt8", "UInt16", "UInt32", "UInt64"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ExpressionType<'a> {
    Named(&'a str),
    Literal(Ty),
    Applied(&'a str, Vec<Self>),
    Function(Vec<Self>, Box<Self>),
}

impl<'a> ExpressionType<'a> {
    fn name(&self) -> Option<&'a str> {
        match self {
            Self::Named(name) => Some(name),
            Self::Literal(ty) => Some(ty.name()),
            _ => None,
        }
    }

    pub(super) fn is_floating(&self) -> bool {
        self.name().is_some_and(|name| FLOATING_TYPES.contains(&name))
    }

    pub(super) fn unwrapped(&self) -> Option<&Self> {
        match self {
            Self::Applied("Optional", wrapped) => wrapped.first(),
            _ => None,
        }
    }

    fn optional(self) -> Self {
        Self::Applied("Optional", vec![self])
    }

    pub(super) fn resolved(self) -> Self {
        match self {
            Self::Literal(ty) => Self::Named(ty.name()),
            Self::Applied(name, arguments) => Self::Applied(name, arguments.into_iter().map(Self::resolved).collect()),
            Self::Function(parameters, result) => {
                Self::Function(parameters.into_iter().map(Self::resolved).collect(), Box::new(result.resolved()))
            }
            named => named,
        }
    }

    // Literals can take their type from a sibling expression. A value whose
    // type has already been established (such as a reference to an Int) cannot.
    fn join(self, other: Self) -> Option<Self> {
        match (self, other) {
            (left, right) if left == right => Some(left),
            (Self::Literal(literal), Self::Named(name)) | (Self::Named(name), Self::Literal(literal))
                if literal.name() == name
                    || literal == Ty::Int && (INTEGER_TYPES.contains(&name) || FLOATING_TYPES.contains(&name))
                    || literal == Ty::Double && FLOATING_TYPES.contains(&name) =>
            {
                Some(Self::Named(name))
            }
            (Self::Literal(Ty::Int), Self::Literal(Ty::Double))
            | (Self::Literal(Ty::Double), Self::Literal(Ty::Int)) => Some(Self::Literal(Ty::Double)),
            (Self::Applied(name, left), Self::Applied(other, right)) if name == other && left.len() == right.len() => {
                Some(Self::Applied(name, left.into_iter().zip(right).map(|(a, b)| a.join(b)).collect::<Option<_>>()?))
            }
            (left, right) => {
                let left = left.resolved();
                (left == right.resolved()).then_some(left)
            }
        }
    }
}

const DEPTH: usize = 16;

const SWIFT_MODULE: usize = 8;

const LITERAL_TYPES: &[&str] = &["BooleanLiteralType", "IntegerLiteralType", "FloatLiteralType", "StringLiteralType"];

pub(crate) struct Types<'a> {
    file: &'a SourceFile,
}

impl SourceFile {
    pub(crate) fn types(&self) -> Types<'_> {
        Types { file: self }
    }
}

impl TypeFacts {
    pub(crate) fn of(file: &SourceFile) -> Self {
        let mut shadowed = [false; 9];
        let mut names = Vec::with_capacity(file.decls.len() + file.bound.len());
        for (index, decl) in file.decls.iter().enumerate() {
            let Some(name) = decl.name.as_deref().map(bare) else { continue };
            names.push((fold(FNV_OFFSET, name), TypeName::Declaration(index as u32)));
            let type_like = decl.kind.is_type() || decl.kind == DeclKind::Typealias;
            if name == "Swift" && type_like {
                shadowed[SWIFT_MODULE] = true;
            } else if let Some(ty) = Ty::named(name)
                && type_like
            {
                shadowed[ty as usize] = true;
            } else if let Some(slot) = LITERAL_TYPES.iter().position(|literal| *literal == name)
                && decl.kind == DeclKind::Typealias
            {
                shadowed[4 + slot] = true;
            }
        }
        names.extend(file.bound.iter().map(|bound| {
            let name = bare(file.token_text(bound.token));
            (fold(FNV_OFFSET, name), TypeName::Binding(bound.token as u32))
        }));
        names.sort_unstable_by_key(|&(key, _)| key);

        // Nested signatures can occur in postorder. Index their starts here
        // and choose the first syntax node when a declaration covers several.
        let mut signatures: Vec<_> =
            file.syntax.of_kind(NodeKind::FunctionSignature).map(|index| index as u32).collect();
        signatures.sort_unstable_by_key(|&index| file.syntax.nodes[index as usize].start);
        Self { names, shadowed, signatures }
    }
}

impl<'a> Types<'a> {
    pub(crate) fn of(file: &'a SourceFile) -> Self {
        file.types()
    }

    fn facts(&self) -> &'a TypeFacts {
        self.file.syntax.type_facts.get_or_init(|| TypeFacts::of(self.file))
    }

    fn named(&self, name: &str) -> impl Iterator<Item = TypeName> {
        let names = &self.facts().names;
        let key = fold(FNV_OFFSET, name);
        let first = names.partition_point(|&(found, _)| found < key);
        names[first..].iter().take_while(move |&&(found, _)| found == key).filter_map(move |&(_, source)| {
            let text = match source {
                TypeName::Declaration(index) => self.file.decls[index as usize].name.as_deref()?,
                TypeName::Binding(token) => self.file.token_text(token as usize),
            };
            (bare(text) == name).then_some(source)
        })
    }

    fn declarations_named(&self, name: &str) -> impl Iterator<Item = (usize, &'a Decl)> {
        self.named(name).filter_map(|source| match source {
            TypeName::Declaration(index) => Some((index as usize, &self.file.decls[index as usize])),
            TypeName::Binding(_) => None,
        })
    }

    fn declares(&self, name: &str) -> bool {
        self.named(name).next().is_some()
    }

    pub(super) fn declares_type(&self, name: &str) -> bool {
        self.declarations_named(name).any(|(_, decl)| decl.kind.is_type() || decl.kind == DeclKind::Typealias)
    }

    pub(crate) fn bound_named(file: &'a SourceFile, index: usize, name: &str) -> Option<&'a Bound> {
        file.bound_of(&file.decls[index]).iter().find(|bound| bare(file.token_text(bound.token)) == name)
    }

    pub(crate) fn may_be_bool(file: &SourceFile, bound: &Bound) -> bool {
        match (annotation_of(file, bound), value_of(file, bound)) {
            (Some(annotation), _) => Ty::named(annotation) == Some(Ty::Bool),
            (None, Some((first, last))) => {
                if first == last {
                    return file.tokens[first].kind == TokenKind::Ident;
                }
                if whole_call(file, first, last) {
                    return true;
                }
                for token in first..=last {
                    match file.token_text(token) {
                        "true" | "false" | "!" | "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||" | "is" => {
                            return true;
                        }
                        "{" | "[" => return false,
                        "(" if token != first => return false,
                        _ => {}
                    }
                }
                false
            }
            (None, None) => false,
        }
    }

    pub(crate) fn unresolved_call(&self, bound: &Bound) -> Option<&'a str> {
        if bound.annotation.is_some() {
            return None;
        }
        let (first, last) = value_of(self.file, bound)?;
        whole_call(self.file, first, last).then_some(())?;
        let callee = bare(self.file.token_text(first));
        (!self.declares(callee)).then_some(callee)
    }

    pub(crate) fn is_bool(&self, bound: &Bound) -> bool {
        Self::may_be_bool(self.file, bound) && self.declaration(bound, DEPTH) == Some(Ty::Bool)
    }

    pub(crate) fn is_bool_candidate(&self, bound: &Bound) -> bool {
        self.declaration(bound, DEPTH) == Some(Ty::Bool)
    }

    fn declaration(&self, bound: &Bound, depth: usize) -> Option<Ty> {
        Ty::named(self.binding_type(bound, depth)?.name()?)
    }

    fn binding_type(&self, bound: &Bound, depth: usize) -> Option<ExpressionType<'a>> {
        match bound.annotation {
            Some(annotation) => self.written_type_at(annotation, depth),
            None => Some(self.expression(bound.value?, depth)?.resolved()),
        }
    }

    pub(crate) fn literal_token(&self, token: usize) -> Option<Ty> {
        match self.file.token_text(token) {
            "true" | "false" => self.literal(Ty::Bool),
            text => self.single_literal(self.file.tokens[token].kind, text),
        }
    }

    #[expect(clippy::disallowed_methods, reason = "`Swift.` qualifies a name with the standard library's module")]
    pub(crate) fn annotated(&self, annotation: &str) -> Option<Ty> {
        let ty = Ty::named(annotation)?;
        let slot = if annotation.starts_with("Swift.") { SWIFT_MODULE } else { ty as usize };
        (!self.facts().shadowed[slot]).then_some(ty)
    }

    pub(crate) fn node_type(&self, node: usize) -> Option<Ty> {
        Ty::named(self.expression_type(node)?.name()?)
    }

    pub(super) fn expression_type(&self, node: usize) -> Option<ExpressionType<'a>> {
        self.expression(node, DEPTH)
    }

    pub(super) fn sequence_type(&self, parts: &[usize]) -> Option<ExpressionType<'a>> {
        self.sequence(parts, DEPTH)
    }

    pub(crate) fn nominal(&self, node: usize) -> Option<&'a str> {
        let file = self.file;
        let syntax = &file.syntax;
        match syntax.kind(node) {
            NodeKind::CollectionExpr => Some(collection_name(file, node)),
            NodeKind::StringLiteralExpr => (self.literal(Ty::String) == Some(Ty::String)).then_some("String"),
            NodeKind::DeclReferenceExpr => {
                let name = bare(node_text(file, node).trim());
                let at = syntax.nodes[node].start as usize;
                if let Some(parameter) = file.bindings().parameter_of(name, at) {
                    return written_nominal(parameter_annotation(file, parameter)?);
                }
                let declared = file.bindings().declared_by(name, at)?;
                let bound = Self::bound_named(file, declared, name)?;
                if let Some(annotation) = annotation_of(file, bound) {
                    return written_nominal(annotation);
                }
                self.value_nominal(bound.value?)
            }
            _ => None,
        }
    }

    pub(super) fn declared_nominal(&self, declared: usize, name: &str) -> Option<&'a str> {
        let bound = Self::bound_named(self.file, declared, name)?;
        if let Some(annotation) = annotation_of(self.file, bound) {
            return written_nominal(annotation);
        }
        self.value_nominal(bound.value?)
    }

    fn value_nominal(&self, value: usize) -> Option<&'a str> {
        let file = self.file;
        let syntax = &file.syntax;
        match syntax.kind(value) {
            NodeKind::CollectionExpr => Some(collection_name(file, value)),
            NodeKind::StringLiteralExpr => (self.literal(Ty::String) == Some(Ty::String)).then_some("String"),
            NodeKind::FunctionCallExpr => {
                let mut callee = syntax.children(value).first()?;
                if syntax.kind(callee) == NodeKind::GenericSpecializationExpr {
                    callee = syntax.children(callee).first()?;
                }
                (syntax.kind(callee) == NodeKind::DeclReferenceExpr).then(|| bare(node_text(file, callee).trim()))
            }
            _ => None,
        }
    }

    fn child(&self, node: usize, kind: NodeKind) -> Option<usize> {
        let syntax = &self.file.syntax;
        syntax.children(node).into_iter().find(|&child| syntax.kind(child) == kind)
    }

    fn only_child(&self, node: usize) -> Option<usize> {
        let [child] = self.file.syntax.children(node).exact()?;
        Some(child)
    }

    fn between(&self, left: usize, right: usize) -> impl Iterator<Item = &'a str> {
        let syntax = &self.file.syntax;
        code_in(self.file, syntax.nodes[left].end as usize, syntax.nodes[right].start as usize)
            .into_iter()
            .map(|token| self.file.token_text(token))
    }

    fn unlabeled(&self, element: usize) -> Option<usize> {
        let inner = self.only_child(element)?;
        (self.file.syntax.nodes[element].start == self.file.syntax.nodes[inner].start).then_some(inner)
    }

    fn expression(&self, node: usize, depth: usize) -> Option<ExpressionType<'a>> {
        use ExpressionType::Literal;
        let depth = depth.checked_sub(1)?;
        let file = self.file;
        let syntax = &file.syntax;
        let node = ungroup(file, node);
        let literal = match syntax.kind(node) {
            NodeKind::BooleanLiteralExpr => Ty::Bool,
            NodeKind::IntegerLiteralExpr => Ty::Int,
            NodeKind::FloatLiteralExpr => Ty::Double,
            NodeKind::StringLiteralExpr => Ty::String,
            NodeKind::PrefixOperatorExpr => {
                let operand = self.only_child(node)?;
                let operator = code_texts_of(file, node).next()?;
                let ty = self.expression(operand, depth)?;
                match (operator, ty.name()?) {
                    ("!", "Bool") if self.standard_operator(operator) => return Some(ExpressionType::Named("Bool")),
                    ("+" | "-", name) if self.standard_operator(operator) && is_signed_number(name) => return Some(ty),
                    _ => return None,
                }
            }
            NodeKind::SequenceExpr => {
                return self.sequence(&syntax.children(node).into_iter().collect::<Vec<_>>(), depth);
            }
            NodeKind::DeclReferenceExpr => return self.reference(node, depth),
            NodeKind::FunctionCallExpr => return self.call(node, depth),
            NodeKind::ClosureExpr => return self.closure_type(node, depth),
            NodeKind::CollectionExpr => return self.collection(node, depth),
            NodeKind::SubscriptCallExpr => return self.subscript(node, depth),
            NodeKind::ForceUnwrapExpr => return self.expression(self.only_child(node)?, depth)?.unwrapped().cloned(),
            NodeKind::MemberAccessExpr => return self.floating_member(node).map(ExpressionType::Named),
            _ => return None,
        };
        self.literal(literal).map(Literal)
    }

    fn reference(&self, node: usize, depth: usize) -> Option<ExpressionType<'a>> {
        let file = self.file;
        let name = bare(node_text(file, node));
        let offset = file.syntax.nodes[node].start as usize;
        let bindings = file.bindings();
        if let Some(parameter) = bindings.parameter_of(name, offset) {
            let annotation =
                file.syntax.children(parameter).into_iter().find(|&part| {
                    !matches!(file.syntax.kind(part), NodeKind::Attribute | NodeKind::InitializerClause)
                })?;
            return self.written_type_at(annotation, depth);
        }
        let declared = bindings.declared_by(name, offset)?;
        self.binding_type(Self::bound_named(file, declared, name)?, depth)
    }

    pub(super) fn written_type(&self, node: usize) -> Option<ExpressionType<'a>> {
        self.written_type_at(node, DEPTH)
    }

    fn written_type_at(&self, node: usize, depth: usize) -> Option<ExpressionType<'a>> {
        use ExpressionType::{Applied, Function, Named};
        let depth = depth.checked_sub(1)?;
        let syntax = &self.file.syntax;
        match syntax.kind(node) {
            NodeKind::IdentifierType | NodeKind::MemberType => {
                let generic = self.child(node, NodeKind::GenericArgumentClause);
                let name = self.type_name(node, generic)?;
                let Some(arguments) = generic else { return Some(Named(name)) };
                let arguments = syntax.children(arguments);
                let arity = match name {
                    "Array" | "Optional" | "Range" | "ClosedRange" | "Set" => 1,
                    "Dictionary" => 2,
                    _ => return None,
                };
                (arguments.len() == arity).then_some(())?;
                Some(Applied(
                    name,
                    arguments.into_iter().map(|arg| self.written_type_at(arg, depth)).collect::<Option<_>>()?,
                ))
            }
            NodeKind::ArrayType => Some(Applied("Array", vec![self.written_type_at(self.only_child(node)?, depth)?])),
            NodeKind::DictionaryType => {
                let [key, value] = syntax.children(node).exact()?;
                Some(Applied(
                    "Dictionary",
                    vec![self.written_type_at(key, depth)?, self.written_type_at(value, depth)?],
                ))
            }
            NodeKind::OptionalType | NodeKind::ImplicitlyUnwrappedOptionalType => {
                Some(self.written_type_at(self.only_child(node)?, depth)?.optional())
            }
            NodeKind::TupleType => {
                let element = self.only_child(node)?;
                self.written_type_at(self.unlabeled(element)?, depth)
            }
            NodeKind::AttributedType => {
                let ty = syntax.children(node).last()?;
                let prefix = code_in(self.file, syntax.nodes[node].start as usize, syntax.nodes[ty].start as usize);
                (syntax.kind(ty) == NodeKind::FunctionType
                    && prefix.into_iter().map(|token| self.file.token_text(token)).eq(["@escaping"]))
                .then_some(())?;
                self.written_type_at(ty, depth)
            }
            NodeKind::FunctionType => {
                let [parameters, result] = syntax.children(node).exact()?;
                (syntax.kind(parameters) == NodeKind::TupleType && self.between(parameters, result).eq(["->"]))
                    .then_some(())?;
                let parameters = syntax
                    .children(parameters)
                    .into_iter()
                    .map(|element| self.written_type_at(self.unlabeled(element)?, depth))
                    .collect::<Option<_>>()?;
                Some(Function(parameters, Box::new(self.written_type_at(result, depth)?)))
            }
            _ => None,
        }
    }

    fn type_name(&self, node: usize, generic: Option<usize>) -> Option<&'a str> {
        let file = self.file;
        let tokens = code_slice(file, node);
        let len = generic.map_or(tokens.len(), |generic| {
            tokens.partition_point(|&token| file.code_token(token).start() < file.syntax.nodes[generic].start as usize)
        });
        match &tokens[..len] {
            [name] => self.unqualified_type(bare(file.code_text(*name))),
            [module, dot, name] if file.code_text(*dot) == "." => {
                let module = bare(file.code_text(*module));
                let name = bare(file.code_text(*name));
                match (module, name) {
                    ("Swift", name)
                        if standard_name(name) && name != "CGFloat" && !self.facts().shadowed[SWIFT_MODULE] =>
                    {
                        Some(name)
                    }
                    ("CoreFoundation" | "CoreGraphics" | "Foundation", "CGFloat") if !self.declares(module) => {
                        Some(name)
                    }
                    _ if generic.is_none() => Some(node_text(file, node)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn unqualified_type(&self, name: &'a str) -> Option<&'a str> {
        (!standard_name(name) || !self.declares(name)).then_some(name)
    }

    fn closure_signature(&self, node: usize) -> Option<(usize, usize)> {
        let syntax = &self.file.syntax;
        let signature = self.child(node, NodeKind::ClosureSignature)?;
        let parts = syntax.children(signature);
        let [parameters, result] = if let Some(parts) = parts.exact() {
            parts
        } else {
            let [capture, parameters, result] = parts.exact()?;
            (syntax.kind(capture) == NodeKind::ClosureCaptureClause).then_some([parameters, result])?
        };
        (syntax.kind(parameters) == NodeKind::ClosureParameterClause && self.between(parameters, result).eq(["->"]))
            .then_some((parameters, result))
    }

    fn closure_type(&self, node: usize, depth: usize) -> Option<ExpressionType<'a>> {
        let file = self.file;
        let (parameters, result) = self.closure_signature(node)?;
        let names = closure_parameters(file, parameters);
        let types = file.syntax.children(parameters);
        (names.len() == types.len()).then_some(())?;
        let parameters = names
            .into_iter()
            .zip(types)
            .map(|(name, ty)| {
                let annotation = code_slice(file, parameters)
                    .iter()
                    .copied()
                    .find(|&token| file.code_token(token).start() >= file.tokens[name].end())?;
                (file.code_text(annotation) == ":"
                    && file.code_token(annotation).end() <= file.syntax.nodes[ty].start as usize)
                    .then_some(())?;
                self.written_type_at(ty, depth)
            })
            .collect::<Option<_>>()?;
        Some(ExpressionType::Function(parameters, Box::new(self.written_type_at(result, depth)?)))
    }

    fn call(&self, node: usize, depth: usize) -> Option<ExpressionType<'a>> {
        let file = self.file;
        let syntax = &file.syntax;
        let [callee, arguments] = syntax.children(node).exact()?;
        (syntax.kind(arguments) == NodeKind::ArgumentList).then_some(())?;
        let callee = ungroup(file, callee);
        if syntax.kind(callee) == NodeKind::ClosureExpr {
            return self.written_type_at(self.closure_signature(callee)?.1, depth);
        }
        if let Some(ExpressionType::Function(_, result)) = self.expression(callee, depth) {
            return Some(*result);
        }
        if let Some(name) = self.standard_receiver(callee) {
            if self.extends_with(name, DeclKind::Init) {
                return None;
            }
            if name == "String" && syntax.children(arguments).is_empty() {
                return Some(ExpressionType::Named(name));
            }
            if INTEGER_TYPES.contains(&name) || FLOATING_TYPES.contains(&name) {
                return self.numeric_conversion(name, arguments, depth);
            }
            if name == "Set" {
                let [argument] = syntax.children(arguments).exact()?;
                let ExpressionType::Applied("Array" | "Set", elements) =
                    self.expression(self.unlabeled(argument)?, depth)?.resolved()
                else {
                    return None;
                };
                return Some(ExpressionType::Applied("Set", elements));
            }
        }
        (syntax.kind(callee) == NodeKind::DeclReferenceExpr).then_some(())?;
        let name = bare(node_text(file, callee));
        let index = file.bindings().declared_by(name, syntax.nodes[callee].start as usize)?;
        match file.decls[index].kind {
            DeclKind::Func => self.returned(name),
            DeclKind::Struct | DeclKind::Class | DeclKind::Enum | DeclKind::Actor if !standard_name(name) => {
                self.constructor(index).then_some(ExpressionType::Named(name))
            }
            _ => None,
        }
    }

    fn standard_receiver(&self, node: usize) -> Option<&'a str> {
        let file = self.file;
        let syntax = &file.syntax;
        let first = match syntax.kind(node) {
            NodeKind::DeclReferenceExpr => node,
            NodeKind::MemberAccessExpr => self.only_child(node)?,
            _ => return None,
        };
        (syntax.kind(first) == NodeKind::DeclReferenceExpr
            && !file.bindings().hides(bare(node_text(file, first)), syntax.nodes[first].start as usize))
        .then_some(())?;
        self.type_name(node, None).filter(|name| standard_name(name))
    }

    fn returned(&self, name: &str) -> Option<ExpressionType<'a>> {
        let file = self.file;
        let syntax = &file.syntax;
        let mut result = None;
        for (_, decl) in self.declarations_named(name) {
            (decl.kind == DeclKind::Func).then_some(())?;
            let start = file.tokens[decl.first].start();
            let end = decl.body.map_or(file.tokens[decl.last].end(), |(open, _)| file.tokens[open].start());
            let signatures = &self.facts().signatures;
            let at = |index: u32| syntax.nodes[index as usize].start as usize;
            let first = signatures.partition_point(|&index| at(index) < start);
            let signature = signatures[first..].iter().copied().take_while(|&index| at(index) < end).min()? as usize;
            let parent = syntax.parent(signature)?;
            if self.child(parent, NodeKind::GenericParameterClause).is_some() {
                return None;
            }
            let clause = self.child(signature, NodeKind::ReturnClause)?;
            let ty = self.written_type(self.only_child(clause)?)?;
            if result.as_ref().is_some_and(|other| *other != ty) {
                return None;
            }
            result = Some(ty);
        }
        result
    }

    fn constructor(&self, index: usize) -> bool {
        let file = self.file;
        let decl = &file.decls[index];
        let Some(name) = decl.name.as_deref() else { return false };
        // A generic constructor may infer arguments, and an inherited or
        // failable initializer may return an optional.
        (decl.kind != DeclKind::Class || decl.inherits.is_none())
            && decl.attributes.is_empty()
            && file.code_between(decl.keyword, decl.last).nth(2).is_none_or(|token| file.token_text(token) != "<")
            && self.declarations_named(bare(name)).filter(|(_, other)| other.name.as_deref() == Some(name)).all(
                |(at, other)| {
                    (at == index || other.kind == DeclKind::Extension)
                        && other.children.iter().all(|&child| {
                            let member = &file.decls[child];
                            member.kind != DeclKind::Init
                                || file
                                    .code_between(member.keyword, member.last)
                                    .nth(1)
                                    .is_none_or(|token| !matches!(file.token_text(token), "?" | "!"))
                        })
                },
            )
    }

    fn extends_with(&self, name: &str, kind: DeclKind) -> bool {
        self.file.decls.iter().any(|decl| {
            decl.kind == DeclKind::Extension
                && decl
                    .name
                    .as_deref()
                    .and_then(|owner| owner.rsplit('.').next())
                    .is_some_and(|owner| bare(owner) == name)
                && decl.children.iter().any(|&child| self.file.decls[child].kind == kind)
        })
    }

    fn numeric_conversion(&self, name: &'a str, arguments: usize, depth: usize) -> Option<ExpressionType<'a>> {
        let syntax = &self.file.syntax;
        let ty = ExpressionType::Named(name);
        let arguments = syntax.children(arguments);
        match arguments.exact() {
            None if arguments.is_empty() => Some(ty),
            Some([argument]) => {
                let value = self.only_child(argument)?;
                let input = self.expression(value, depth)?;
                let input = input.name()?;
                if self.unlabeled(argument).is_some() {
                    if INTEGER_TYPES.contains(&input) || FLOATING_TYPES.contains(&input) {
                        return Some(ty);
                    }
                    if input == "String" && name != "CGFloat" {
                        return Some(ty.optional());
                    }
                } else if code_texts_of(self.file, argument).take(2).eq(["exactly", ":"])
                    && (INTEGER_TYPES.contains(&input) || FLOATING_TYPES.contains(&input))
                {
                    return Some(ty.optional());
                }
                None
            }
            _ => None,
        }
    }

    fn floating_member(&self, node: usize) -> Option<&'a str> {
        let [base] = self.file.syntax.children(node).exact()?;
        let name = self.standard_receiver(base)?;
        (FLOATING_TYPES.contains(&name)
            && matches!(super::nodes::accessed_member(self.file, node)?, "nan" | "signalingNaN" | "infinity"))
        .then_some(name)
    }

    fn collection(&self, node: usize, depth: usize) -> Option<ExpressionType<'a>> {
        use ExpressionType::Applied;
        let syntax = &self.file.syntax;
        let children = syntax.children(node);
        let (first, rest) = children.split_first()?;
        if syntax.kind(first) == NodeKind::DictionaryElement {
            let pair = |element| {
                let [key, value] = syntax.children(element).exact()?;
                (syntax.kind(element) == NodeKind::DictionaryElement).then_some(())?;
                Some((self.expression(key, depth)?, self.expression(value, depth)?))
            };
            let (key, value) = rest.iter().try_fold(pair(first)?, |(key, value), node| {
                let (next_key, next_value) = pair(node)?;
                Some((key.join(next_key)?, value.join(next_value)?))
            })?;
            return Some(Applied("Dictionary", vec![key, value]));
        }
        let element =
            rest.iter().try_fold(self.expression(first, depth)?, |ty, node| ty.join(self.expression(node, depth)?))?;
        Some(Applied("Array", vec![element]))
    }

    fn subscript(&self, node: usize, depth: usize) -> Option<ExpressionType<'a>> {
        use ExpressionType::Applied;
        let syntax = &self.file.syntax;
        let [base, arguments] = syntax.children(node).exact()?;
        let base = self.expression(base, depth)?.resolved();
        let Applied(name, types) = base else { return None };
        (!self.extends_with(name, DeclKind::Subscript)).then_some(())?;
        let passed = syntax.children(arguments);
        let argument = self.expression(self.unlabeled(passed.first()?)?, depth)?;
        match (name, types.as_slice(), passed.len()) {
            ("Array", [element], 1) if argument.name() == Some("Int") => Some(element.clone()),
            ("Dictionary", [key, value], _) => {
                key.clone().join(argument)?;
                match passed.slice(1..).exact() {
                    None if passed.len() == 1 => Some(value.clone().optional()),
                    Some([default]) if code_texts_of(self.file, default).take(2).eq(["default", ":"]) => {
                        value.clone().join(self.expression(self.only_child(default)?, depth)?)?;
                        Some(value.clone())
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(super) fn standard_operator(&self, operator: &str) -> bool {
        !self
            .declarations_named(bare(operator))
            .any(|(_, decl)| decl.kind == DeclKind::Func && decl.name.as_deref() == Some(operator))
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "Swift's numeric literal grammar: `0x` opens a hexadecimal literal, which a `.` or `p` makes floating point, as a `.` or `e` makes a decimal one"
    )]
    fn single_literal(&self, kind: TokenKind, text: &str) -> Option<Ty> {
        match kind {
            TokenKind::String => self.literal(Ty::String),
            TokenKind::Number if text.starts_with("0x") => {
                self.literal(if text.contains(['.', 'p', 'P']) { Ty::Double } else { Ty::Int })
            }
            TokenKind::Number => self.literal(if text.contains(['.', 'e', 'E']) { Ty::Double } else { Ty::Int }),
            _ => None,
        }
    }

    fn literal(&self, ty: Ty) -> Option<Ty> {
        (!self.facts().shadowed[4 + ty as usize]).then_some(ty)
    }

    fn sequence(&self, parts: &[usize], depth: usize) -> Option<ExpressionType<'a>> {
        use ExpressionType::Named;
        if let [only] = parts {
            return self.expression(*only, depth);
        }
        let depth = depth.checked_sub(1)?;
        let syntax = &self.file.syntax;
        let mut split = None;
        for (at, &part) in parts.iter().enumerate() {
            let kind = syntax.kind(part);
            let operator = node_text(self.file, part).trim();
            let precedence = match kind {
                NodeKind::AssignmentExpr | NodeKind::ArrowExpr => return None,
                NodeKind::TernaryExpr => 2,
                NodeKind::IsExpr | NodeKind::AsExpr => 7,
                NodeKind::BinaryOperatorExpr => {
                    self.standard_operator(operator).then_some(())?;
                    binary_precedence(operator)?
                }
                _ => continue,
            };
            if split.is_none_or(|(_, previous)| {
                precedence < previous || precedence == previous && !matches!(precedence, 2 | 6)
            }) {
                split = Some((at, precedence));
            }
        }
        let (at, precedence) = split?;
        let left = parts.get(..at).filter(|left| !left.is_empty())?;
        let right = &parts[at + 1..];
        let operator = parts[at];
        match syntax.kind(operator) {
            NodeKind::AsExpr if right.is_empty() => {
                let target = self.written_type_at(self.only_child(operator)?, depth)?;
                let conditional = code_texts_of(self.file, operator).nth(1) == Some("?");
                Some(if conditional { target.optional() } else { target })
            }
            NodeKind::IsExpr if right.is_empty() => Some(Named("Bool")),
            NodeKind::TernaryExpr if self.sequence(left, depth)?.name() == Some("Bool") => {
                self.expression(self.only_child(operator)?, depth)?.join(self.sequence(right, depth)?)
            }
            NodeKind::BinaryOperatorExpr => {
                if matches!(precedence, 5 | 8)
                    && left.iter().any(|&part| {
                        syntax.kind(part) == NodeKind::BinaryOperatorExpr
                            && binary_precedence(node_text(self.file, part).trim()) == Some(precedence)
                    })
                {
                    return None;
                }
                Self::binary(
                    node_text(self.file, operator).trim(),
                    self.sequence(left, depth)?,
                    self.sequence(right, depth)?,
                )
            }
            _ => None,
        }
    }

    fn binary(operator: &str, left: ExpressionType<'a>, right: ExpressionType<'a>) -> Option<ExpressionType<'a>> {
        use ExpressionType::{Applied, Named};
        if operator == "??" {
            let wrapped = left.unwrapped()?.clone();
            if let Some(ty) = wrapped.clone().join(right.clone()) {
                return Some(ty.resolved());
            }
            return wrapped.join(right.unwrapped()?.clone()).map(|ty| ty.resolved().optional());
        }
        let common = left.join(right)?;
        let name = common.name()?;
        let integer = INTEGER_TYPES.contains(&name);
        let numeric = integer || FLOATING_TYPES.contains(&name);
        match operator {
            "+" if numeric || name == "String" => Some(common),
            "-" | "*" | "/" if numeric => Some(common),
            "%" if integer => Some(common),
            "==" | "!=" if numeric || matches!(name, "Bool" | "String") => Some(Named("Bool")),
            "<" | "<=" | ">" | ">=" if numeric || name == "String" => Some(Named("Bool")),
            "&&" | "||" if name == "Bool" => Some(Named("Bool")),
            "..<" if integer => Some(Applied("Range", vec![common])),
            "..." if integer => Some(Applied("ClosedRange", vec![common])),
            _ => None,
        }
    }
}

pub(super) fn ungroup(file: &SourceFile, mut node: usize) -> usize {
    let syntax = &file.syntax;
    while syntax.kind(node) == NodeKind::TupleExpr {
        let Some([element]) = syntax.children(node).exact() else { break };
        let Some([inner]) = syntax.children(element).exact() else { break };
        if syntax.nodes[element].start != syntax.nodes[inner].start {
            break;
        }
        node = inner;
    }
    node
}

pub(super) fn standard_name(name: &str) -> bool {
    matches!(name, "Bool" | "String" | "Array" | "Dictionary" | "Optional" | "Set" | "Range" | "ClosedRange")
        || INTEGER_TYPES.contains(&name)
        || FLOATING_TYPES.contains(&name)
}

fn is_signed_number(name: &str) -> bool {
    matches!(name, "Int" | "Int8" | "Int16" | "Int32" | "Int64") || FLOATING_TYPES.contains(&name)
}

pub(super) fn binary_precedence(operator: &str) -> Option<u8> {
    match operator {
        "||" => Some(3),
        "&&" => Some(4),
        "==" | "!=" | "<" | "<=" | ">" | ">=" => Some(5),
        "??" => Some(6),
        "..<" | "..." => Some(8),
        "+" | "-" => Some(9),
        "*" | "/" | "%" => Some(10),
        _ => None,
    }
}

fn collection_name(file: &SourceFile, node: usize) -> &'static str {
    let syntax = &file.syntax;
    let dictionary = syntax.children(node).iter().any(|child| syntax.kind(child) == NodeKind::DictionaryElement)
        || code_texts_of(file, node).eq(["[", ":", "]"]);
    if dictionary { "Dictionary" } else { "Array" }
}

fn code_texts_of(file: &SourceFile, node: usize) -> impl Iterator<Item = &str> {
    let (start, end) = (file.syntax.nodes[node].start as usize, file.syntax.nodes[node].end as usize);
    let first = file.code.partition_point(|&token| file.code_token(token).start() < start);
    file.code[first..]
        .iter()
        .take_while(move |&&token| file.code_token(token).end() <= end)
        .map(|&token| file.code_text(token))
}

fn parameter_annotation(file: &SourceFile, parameter: usize) -> Option<&str> {
    let (start, end) = (file.syntax.nodes[parameter].start as usize, file.syntax.nodes[parameter].end as usize);
    let first = file.code.partition_point(|&token| file.code_token(token).start() < start);
    let mut tokens = file.code[first..].iter().copied().take_while(|&token| file.code_token(token).end() <= end);
    tokens.by_ref().find(|&token| file.code_text(token) == ":")?;
    let mut depth = 0usize;
    let mut from = None;
    let mut to = None;
    for token in tokens {
        match file.code_text(token) {
            "(" | "[" | "<" => depth += 1,
            ")" | "]" | ">" => depth = depth.saturating_sub(1),
            "=" if depth == 0 => break,
            _ => {}
        }
        from.get_or_insert(file.code_token(token).start());
        to = Some(file.code_token(token).end());
    }
    Some(file.text[from?..to?].trim())
}

#[expect(
    clippy::disallowed_methods,
    reason = "`[T]` and `[K: V]` are Swift's type syntax for Array and Dictionary, `?` and `!` close an optional type, `<` opens generic arguments, and `Swift.` qualifies a name with the standard library's module"
)]
pub(crate) fn written_nominal(written: &str) -> Option<&str> {
    let written = written.trim();
    if written.ends_with('?') || written.ends_with('!') {
        return None;
    }
    if let Some(inner) = written.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        let mut depth = 0usize;
        let keyed = inner.chars().any(|c| {
            match c {
                '[' | '(' | '<' => depth += 1,
                ']' | ')' | '>' => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && c == ':'
        });
        return Some(if keyed { "Dictionary" } else { "Array" });
    }
    let base = written.split('<').next()?.trim();
    let base = base.strip_prefix("Swift.").unwrap_or(base);
    (!base.is_empty() && base.chars().all(|c| c.is_alphanumeric() || c == '_')).then_some(base)
}

#[expect(
    clippy::disallowed_methods,
    reason = "`[T]` and `Name<T>` are Swift's type syntax for the element of a standard-library collection, and `?` and `!` close an optional type"
)]
pub(crate) fn element_written(written: &str) -> Option<&str> {
    let written = written.trim();
    if written.ends_with(['?', '!']) {
        return None;
    }
    if let Some(inner) = written.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        return (written_nominal(written) == Some("Array")).then_some(inner.trim());
    }
    let (base, rest) = written.split_once('<')?;
    let base = base.trim();
    let base = base.strip_prefix("Swift.").unwrap_or(base);
    let inner = rest.strip_suffix('>')?;
    matches!(base, "Array" | "ContiguousArray" | "ArraySlice" | "Set").then_some(inner.trim())
}

pub(crate) fn element_nominal(written: &str) -> Option<&str> {
    element_written(written).and_then(written_nominal)
}

#[expect(
    clippy::disallowed_methods,
    reason = "`[K: V]` and `Dictionary<K, V>` are Swift's spellings of a dictionary type"
)]
pub(crate) fn written_value(dictionary: &str) -> Option<&str> {
    if let Some(inner) = dictionary.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        let mut depth = 0usize;
        let colon = inner.char_indices().find(|&(_, c)| {
            match c {
                '[' | '(' | '<' => depth += 1,
                ']' | ')' | '>' => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && c == ':'
        });
        colon.map(|(at, _)| inner[at + 1..].trim())
    } else if let Some(inner) = dictionary.strip_prefix("Dictionary<").and_then(|rest| rest.strip_suffix('>')) {
        let mut depth = 0usize;
        let comma = inner.char_indices().find(|&(_, c)| {
            match c {
                '[' | '(' | '<' => depth += 1,
                ']' | ')' | '>' => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && c == ','
        });
        comma.map(|(at, _)| inner[at + 1..].trim())
    } else {
        None
    }
}

pub(crate) const ELEMENT: &str = "[]";
pub(crate) const VALUE: &str = "[v]";

pub(crate) fn shapes(written: &str) -> impl Iterator<Item = (&'static str, &str)> {
    let element = element_written(written);
    [
        ("", written_nominal(written)),
        (ELEMENT, element.and_then(written_nominal)),
        (VALUE, written_value(written).and_then(written_nominal)),
        ("[][v]", element.and_then(written_value).and_then(written_nominal)),
    ]
    .into_iter()
    .filter_map(|(suffix, nominal)| nominal.map(|nominal| (suffix, nominal)))
}

fn annotation_of<'f>(file: &'f SourceFile, bound: &Bound) -> Option<&'f str> {
    bound.annotation.map(|node| node_text(file, node).trim())
}

fn value_of(file: &SourceFile, bound: &Bound) -> Option<(usize, usize)> {
    let node = &file.syntax.nodes[bound.value?];
    let at = |offset: usize| file.tokens.partition_point(|token| token.start() <= offset).saturating_sub(1);
    Some((at(node.start as usize), at((node.end as usize).max(node.start as usize + 1) - 1)))
}

fn whole_call(file: &SourceFile, first: usize, last: usize) -> bool {
    if last <= first + 1 || file.tokens[first].kind != TokenKind::Ident || file.token_text(first + 1) != "(" {
        return false;
    }
    let mut depth = 0usize;
    for token in first + 1..=last {
        match file.token_text(token) {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth == 0 {
                    return token == last;
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn types_of(source: &str) -> Vec<(String, Option<Ty>)> {
        let file = SourceFile::parse("A.swift", source.to_string());
        let types = file.types();
        file.bound
            .iter()
            .map(|bound| (file.token_text(bound.token).to_string(), types.declaration(bound, DEPTH)))
            .collect()
    }

    #[test]
    fn isBool_WithInitialValues_AnswersOnlyForTheBooleanOnes() {
        let file =
            SourceFile::parse("A.swift", "let a = f(x)\nlet b = x == y\nlet c = flag\nlet flag = true\n".to_string());
        let types = file.types();

        let answers: Vec<bool> = file.bound.iter().map(|bound| types.is_bool(bound)).collect();

        assert_eq!(answers, [false, false, true, true]);
    }

    #[test]
    fn unresolvedCall_WithANameAsTheLastTokenOfTheFile_IsNone() {
        for source in ["let a = load", "let (a, b) = pair", "let a = f()"] {
            let file = SourceFile::parse("A.swift", source.to_string());
            let types = file.types();

            assert_eq!(types.unresolved_call(&file.bound[0]), (source == "let a = f()").then_some("f"), "{source}");
        }
    }

    #[test]
    fn ofDeclaration_WithTuplePatterns_AnswersEachNameFromItsElement() {
        let source = "let (a, (b, c)) = (1, (true, \"x\"))\nlet (_, d): (Int, Bool) = pair()\nlet e = 1, f = true\nlet (g: h, i) = (g: 1.5, true)\nlet (j, k) = pair()\n";

        assert_eq!(type_of(source, "a"), Some(Ty::Int));
        assert_eq!(type_of(source, "b"), Some(Ty::Bool));
        assert_eq!(type_of(source, "c"), Some(Ty::String));
        assert_eq!(type_of(source, "d"), Some(Ty::Bool));
        assert_eq!(type_of(source, "e"), Some(Ty::Int));
        assert_eq!(type_of(source, "f"), Some(Ty::Bool));
        assert_eq!(type_of(source, "h"), Some(Ty::Double));
        assert_eq!(type_of(source, "i"), Some(Ty::Bool));
        assert_eq!(type_of(source, "j"), None);
        assert_eq!(type_of(source, "k"), None);
    }

    #[test]
    fn ofDeclaration_WithNamesSharingTheLastAnnotation_AnswersItForEach() {
        let source = "var a, b: Bool\nvar c = 1, d: String\nvar e, f = 1\n";

        assert_eq!(type_of(source, "a"), Some(Ty::Bool));
        assert_eq!(type_of(source, "b"), Some(Ty::Bool));
        assert_eq!(type_of(source, "c"), Some(Ty::Int));
        assert_eq!(type_of(source, "d"), Some(Ty::String));
        assert_eq!(type_of(source, "e"), None);
        assert_eq!(type_of(source, "f"), Some(Ty::Int));
    }

    fn type_of(source: &str, name: &str) -> Option<Ty> {
        types_of(source).into_iter().find(|(found, _)| found == name).and_then(|(_, ty)| ty)
    }

    #[test]
    fn ofDeclaration_WithLiteralsAndAnnotations_AnswersTheirTypes() {
        let source = "let a = true\nlet b = 1\nlet c = 1.5\nlet d = \"x\"\nlet e: Bool\nlet f: Swift.Int = g()\nlet h = g()\nlet i: [Bool] = []\n";

        assert_eq!(type_of(source, "a"), Some(Ty::Bool));
        assert_eq!(type_of(source, "b"), Some(Ty::Int));
        assert_eq!(type_of(source, "c"), Some(Ty::Double));
        assert_eq!(type_of(source, "d"), Some(Ty::String));
        assert_eq!(type_of(source, "e"), Some(Ty::Bool));
        assert_eq!(type_of(source, "f"), Some(Ty::Int));
        assert_eq!(type_of(source, "h"), None);
        assert_eq!(type_of(source, "i"), None);
    }

    #[test]
    fn ofDeclaration_WithOperators_AnswersBoolOnlyWhenTheOperandsAreKnown() {
        let source = "let n = 1\nlet m = 2\nlet flag = true\nlet same = n == m\nlet bigger = n + 1 > m * 2\nlet both = flag && !flag\nlet either = (n < m) || flag\nlet check = n is Int\nlet unknown = x == y\nlet mixed = n == \"1\"\nlet chained = flag ? n : m\nlet unsure = flag && x\n";

        assert_eq!(type_of(source, "same"), Some(Ty::Bool));
        assert_eq!(type_of(source, "bigger"), Some(Ty::Bool));
        assert_eq!(type_of(source, "both"), Some(Ty::Bool));
        assert_eq!(type_of(source, "either"), Some(Ty::Bool));
        assert_eq!(type_of(source, "check"), Some(Ty::Bool));
        assert_eq!(type_of(source, "unknown"), None);
        assert_eq!(type_of(source, "mixed"), None);
        assert_eq!(type_of(source, "chained"), Some(Ty::Int));
        assert_eq!(type_of(source, "unsure"), None);
    }

    #[test]
    fn ofDeclaration_WhenANameIsShadowedOrOverridden_AnswersNothing() {
        let shadowed = "struct Bool {}\nlet a: Bool\n";
        let literal = "typealias BooleanLiteralType = MyFlag\nlet a = true\n";
        let parameter = "let flag = true\nfunc f(flag: Thing) { let a = flag && flag }\n";

        assert_eq!(type_of(shadowed, "a"), None);
        assert_eq!(type_of(literal, "a"), None);
        assert_eq!(type_of(parameter, "a"), None);
    }

    #[test]
    fn returned_WithOverloadsAndNonFunctions_RequiresEveryDeclarationToAgree() {
        let file = SourceFile::parse(
            "A.swift",
            "func same() -> Bool { true }\n\
             func `same`(_ value: Int) -> Bool { true }\n\
             func mixed() -> Bool { true }\n\
             func mixed(_ value: Int) -> Int { value }\n\
             func shadowed() -> Bool { true }\n\
             struct S { let shadowed = 0 }\n"
                .to_string(),
        );
        let types = file.types();

        assert_eq!(types.returned("same"), Some(ExpressionType::Named("Bool")));
        assert_eq!(types.returned("mixed"), None);
        assert_eq!(types.returned("shadowed"), None);
    }
}
