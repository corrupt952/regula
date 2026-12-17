// Node kind names follow swiftlang/swift-syntax's syntax nodes.

use crate::swiftparse::parser::DeclKind;

macro_rules! node_kinds {
    ($($name:ident),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum NodeKind { Decl(DeclKind), $($name),* }

        enum Plain { $($name,)* Count }

        impl NodeKind {
            pub const COUNT: usize = DeclKind::COUNT + Plain::Count as usize;

            pub fn name(self) -> &'static str {
                match self {
                    NodeKind::Decl(kind) => kind.keyword(),
                    $(NodeKind::$name => stringify!($name)),*
                }
            }

            pub fn ordinal(self) -> usize {
                match self {
                    NodeKind::Decl(kind) => kind as usize,
                    $(NodeKind::$name => DeclKind::COUNT + Plain::$name as usize),*
                }
            }
        }
    };
}

node_kinds! {
    SourceFile, Attribute, Modifier, MemberBlock, CodeBlock, InheritanceClause, InheritedType,
    GenericParameterClause, GenericParameter, GenericWhereClause, Requirement, GenericArgumentClause,
    ParameterClause, Parameter, FunctionSignature, EffectSpecifiers, ReturnClause, EnumCaseElement,
    PatternBinding, TypeAnnotation, InitializerClause, AccessorBlock, Accessor, IfConfigDecl,
    IfConfigClause, PoundDiagnostic, ImportPath,
    IdentifierPattern, TuplePattern, WildcardPattern, ValueBindingPattern, IsTypePattern, ExpressionPattern,
    LabeledStmt, ReturnStmt, ThrowStmt, DeferStmt, IfExpr, GuardStmt, WhileStmt, RepeatStmt, DoStmt,
    CatchClause, ForStmt, SwitchExpr, SwitchCase, SwitchCaseLabel, BreakStmt, ContinueStmt,
    FallthroughStmt, YieldStmt, DiscardStmt, ThenStmt, PoundAssertStmt, ConditionElement, ElseClause,
    SequenceExpr, BinaryOperatorExpr, AssignmentExpr, TernaryExpr, IsExpr, AsExpr, ArrowExpr,
    AwaitExpr, TryExpr, UnsafeExpr, ConsumeExpr, CopyExpr, EachExpr, PackExpansionExpr, InOutExpr,
    PrefixOperatorExpr, KeyPathExpr, IntegerLiteralExpr, FloatLiteralExpr, StringLiteralExpr,
    RegexLiteralExpr, NilLiteralExpr, BooleanLiteralExpr, MagicLiteralExpr, DeclReferenceExpr,
    DiscardAssignmentExpr, ClosureExpr, ClosureSignature, ClosureCaptureClause, ClosureParameterClause,
    MemberAccessExpr, SuperExpr, TupleExpr, CollectionExpr, MacroExpansionExpr, TypeExpr, LabeledExpr,
    ArgumentList, FunctionCallExpr, SubscriptCallExpr, OptionalChainingExpr, ForceUnwrapExpr,
    PostfixOperatorExpr, GenericSpecializationExpr, PostfixIfConfigExpr, TrailingClosure, ObjectLiteralExpr,
    SelectorExpr, StringInterpolation, DictionaryElement,
    IdentifierType, MemberType, MetatypeType, OptionalType, ImplicitlyUnwrappedOptionalType, TupleType,
    TupleTypeElement, ArrayType, DictionaryType, InlineArrayType, FunctionType, CompositionType,
    SomeOrAnyType, AttributedType, PackExpansionType, SuppressedType, ProtocolCompositionOldType,
    AvailabilityArgumentList, AvailabilityArgument, AvailabilityLabeledArgument, PlatformVersion, VersionTuple,
    AvailabilityCondition, ObjCSelectorPieceList, ObjCSelectorPiece, EffectsAttributeArgumentList,
    SpecializeAttributeArgumentList, SpecializedAttributeArgument, LabeledSpecializeArgument,
    SpecializeAvailabilityArgument, SpecializeTargetFunctionArgument, ImplementsAttributeArguments,
    DifferentiableAttributeArguments, DifferentiabilityWithRespectToArgument, DerivativeAttributeArguments,
    BackDeployedAttributeArguments, OriginallyDefinedInAttributeArguments, DynamicReplacementAttributeArguments,
    DocumentationAttributeArgumentList, DocumentationAttributeArgument, ABIAttributeArguments, BorrowExpr,
    DeclNameArguments, DeclNameArgument, ThrowsClause, PrecedenceGroupRelation, PrecedenceGroupAssignment,
    PrecedenceGroupAssociativity,
}

#[derive(Debug, Clone, Copy)]
pub struct Node {
    pub kind: NodeKind,
    pub start: u32,
    pub end: u32,
    pub first: u32,
    pub token_from: u32,
    pub token_to: u32,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Mark {
    pub node: u32,
    pub start: u32,
    pub token: u32,
}
