// Ported from swiftlang/swift include/swift/Parse/Token.h and include/swift/AST/TokenKinds.def (swift-6.4.2-RELEASE)
// and translated to Rust.
// Copyright (c) 2014 - 2025 Apple Inc. and the Swift project authors.
// Licensed under Apache License v2.0 with Runtime Library Exception; see LICENSE-swift.txt.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tok {
    Eof,
    Unknown,
    CodeComplete,
    Identifier,
    OperBinaryUnspaced,
    OperBinarySpaced,
    OperPostfix,
    OperPrefix,
    Dollarident,
    IntegerLiteral,
    FloatingLiteral,
    StringLiteral,
    RegexLiteral,
    Comment,
    ContextualKeyword,
    KwAssociatedtype,
    KwClass,
    KwDeinit,
    KwEnum,
    KwExtension,
    KwFunc,
    KwImport,
    KwInit,
    KwInout,
    KwLet,
    KwOperator,
    KwPrecedencegroup,
    KwProtocol,
    KwStruct,
    KwSubscript,
    KwTypealias,
    KwVar,
    KwFileprivate,
    KwInternal,
    KwPrivate,
    KwPublic,
    KwStatic,
    KwDefer,
    KwIf,
    KwGuard,
    KwDo,
    KwRepeat,
    KwElse,
    KwFor,
    KwIn,
    KwWhile,
    KwReturn,
    KwBreak,
    KwContinue,
    KwFallthrough,
    KwSwitch,
    KwCase,
    KwDefault,
    KwWhere,
    KwCatch,
    KwThrow,
    KwAs,
    KwAny,
    KwFalse,
    KwIs,
    KwNil,
    KwRethrows,
    KwSuper,
    KwSelf,
    KwCapitalSelf,
    KwTrue,
    KwTry,
    KwThrows,
    KwUnderscore,
    KwYield,
    KwDiscard,
    KwThen,
    Pound,
    PoundIf,
    PoundElse,
    PoundElseif,
    PoundEndif,
    PoundKeyPath,
    PoundLine,
    PoundSelector,
    PoundSourceLocation,
    PoundWarning,
    PoundError,
    PoundAvailable,
    PoundUnavailable,
    PoundHasSymbol,
    PoundAssert,
    PoundFile,
    PoundFileID,
    PoundFilePath,
    PoundFunction,
    PoundColumn,
    PoundDsohandle,
    PoundFileLiteral,
    PoundImageLiteral,
    PoundColorLiteral,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LSquare,
    RSquare,
    LAngle,
    RAngle,
    Period,
    PeriodPrefix,
    Comma,
    Ellipsis,
    Colon,
    ColonColon,
    Semi,
    Equal,
    AtSign,
    AmpPrefix,
    Arrow,
    Backtick,
    Backslash,
    ExclaimPostfix,
    QuestionPostfix,
    QuestionInfix,
}

impl Tok {
    pub fn is_keyword(self) -> bool {
        (self as u16) >= (Self::KwAssociatedtype as u16) && (self as u16) <= (Self::KwUnderscore as u16)
    }
}

pub(crate) fn keyword_kind(text: &[u8]) -> Tok {
    match text {
        b"associatedtype" => Tok::KwAssociatedtype,
        b"class" => Tok::KwClass,
        b"deinit" => Tok::KwDeinit,
        b"enum" => Tok::KwEnum,
        b"extension" => Tok::KwExtension,
        b"func" => Tok::KwFunc,
        b"import" => Tok::KwImport,
        b"init" => Tok::KwInit,
        b"inout" => Tok::KwInout,
        b"let" => Tok::KwLet,
        b"operator" => Tok::KwOperator,
        b"precedencegroup" => Tok::KwPrecedencegroup,
        b"protocol" => Tok::KwProtocol,
        b"struct" => Tok::KwStruct,
        b"subscript" => Tok::KwSubscript,
        b"typealias" => Tok::KwTypealias,
        b"var" => Tok::KwVar,
        b"fileprivate" => Tok::KwFileprivate,
        b"internal" => Tok::KwInternal,
        b"private" => Tok::KwPrivate,
        b"public" => Tok::KwPublic,
        b"static" => Tok::KwStatic,
        b"defer" => Tok::KwDefer,
        b"if" => Tok::KwIf,
        b"guard" => Tok::KwGuard,
        b"do" => Tok::KwDo,
        b"repeat" => Tok::KwRepeat,
        b"else" => Tok::KwElse,
        b"for" => Tok::KwFor,
        b"in" => Tok::KwIn,
        b"while" => Tok::KwWhile,
        b"return" => Tok::KwReturn,
        b"break" => Tok::KwBreak,
        b"continue" => Tok::KwContinue,
        b"fallthrough" => Tok::KwFallthrough,
        b"switch" => Tok::KwSwitch,
        b"case" => Tok::KwCase,
        b"default" => Tok::KwDefault,
        b"where" => Tok::KwWhere,
        b"catch" => Tok::KwCatch,
        b"throw" => Tok::KwThrow,
        b"as" => Tok::KwAs,
        b"Any" => Tok::KwAny,
        b"false" => Tok::KwFalse,
        b"is" => Tok::KwIs,
        b"nil" => Tok::KwNil,
        b"rethrows" => Tok::KwRethrows,
        b"super" => Tok::KwSuper,
        b"self" => Tok::KwSelf,
        b"Self" => Tok::KwCapitalSelf,
        b"true" => Tok::KwTrue,
        b"try" => Tok::KwTry,
        b"throws" => Tok::KwThrows,
        b"_" => Tok::KwUnderscore,
        _ => Tok::Identifier,
    }
}

pub(crate) fn pound_kind(text: &[u8]) -> Tok {
    match text {
        b"if" => Tok::PoundIf,
        b"else" => Tok::PoundElse,
        b"elseif" => Tok::PoundElseif,
        b"endif" => Tok::PoundEndif,
        b"keyPath" => Tok::PoundKeyPath,
        b"line" => Tok::PoundLine,
        b"selector" => Tok::PoundSelector,
        b"sourceLocation" => Tok::PoundSourceLocation,
        b"warning" => Tok::PoundWarning,
        b"error" => Tok::PoundError,
        b"available" => Tok::PoundAvailable,
        b"unavailable" => Tok::PoundUnavailable,
        b"_hasSymbol" => Tok::PoundHasSymbol,
        b"assert" => Tok::PoundAssert,
        b"file" => Tok::PoundFile,
        b"fileID" => Tok::PoundFileID,
        b"filePath" => Tok::PoundFilePath,
        b"function" => Tok::PoundFunction,
        b"column" => Tok::PoundColumn,
        b"dsohandle" => Tok::PoundDsohandle,
        b"fileLiteral" => Tok::PoundFileLiteral,
        b"imageLiteral" => Tok::PoundImageLiteral,
        b"colorLiteral" => Tok::PoundColorLiteral,
        _ => Tok::Pound,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: Tok,
    pub start: u32,
    pub end: u32,
    pub at_start_of_line: bool,
    pub escaped_identifier: bool,
    pub multiline_string: bool,
    pub custom_delimiter_len: u8,
    pub comment_start: u32,
}

impl Token {
    pub(crate) const NONE: Self = Self {
        kind: Tok::Eof,
        start: 0,
        end: 0,
        at_start_of_line: false,
        escaped_identifier: false,
        multiline_string: false,
        custom_delimiter_len: 0,
        comment_start: 0,
    };

    #[inline]
    pub(crate) fn is(&self, kind: Tok) -> bool {
        self.kind == kind
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        (self.end - self.start) as usize
    }

    #[inline]
    pub(crate) fn text<'a>(&self, src: &'a [u8]) -> &'a [u8] {
        &src[self.start as usize..self.end as usize]
    }

    pub(crate) fn is_binary_operator(&self) -> bool {
        matches!(self.kind, Tok::OperBinarySpaced | Tok::OperBinaryUnspaced)
    }

    pub(crate) fn is_binary_operator_like(&self) -> bool {
        self.is_binary_operator() || matches!(self.kind, Tok::Equal | Tok::Arrow | Tok::QuestionInfix)
    }

    pub(crate) fn is_postfix_operator_like(&self) -> bool {
        matches!(self.kind, Tok::OperPostfix | Tok::ExclaimPostfix | Tok::QuestionPostfix)
    }

    pub(crate) fn is_any_operator(&self) -> bool {
        self.is_binary_operator() || matches!(self.kind, Tok::OperPostfix | Tok::OperPrefix)
    }

    pub(crate) fn is_keyword(&self) -> bool {
        self.kind.is_keyword()
    }

    pub(crate) fn is_contextual_keyword(&self, src: &[u8], keyword: &str) -> bool {
        matches!(self.kind, Tok::Identifier | Tok::ContextualKeyword)
            && !self.escaped_identifier
            && self.text(src) == keyword.as_bytes()
    }

    pub(crate) fn is_contextual_punctuator(&self, src: &[u8], punctuator: &str) -> bool {
        self.is_any_operator() && self.text(src) == punctuator.as_bytes()
    }

    pub(crate) fn can_be_argument_label(&self) -> bool {
        if self.kind == Tok::Identifier || self.escaped_identifier || self.kind == Tok::KwUnderscore {
            return true;
        }
        if self.kind == Tok::KwInout {
            return false;
        }
        self.is_keyword()
    }

    pub(crate) fn is_identifier_or_underscore(&self) -> bool {
        matches!(self.kind, Tok::Identifier | Tok::KwUnderscore)
    }

    pub(crate) fn is_following_lparen(&self) -> bool {
        !self.at_start_of_line && self.kind == Tok::LParen
    }

    pub(crate) fn is_following_lsquare(&self) -> bool {
        !self.at_start_of_line && self.kind == Tok::LSquare
    }

    pub(crate) fn is_ellipsis(&self, src: &[u8]) -> bool {
        self.is_any_operator() && self.text(src) == b"..."
    }

    pub(crate) fn is_tilde(&self, src: &[u8]) -> bool {
        self.is_any_operator() && self.text(src) == b"~"
    }

    pub(crate) fn is_minus(&self, src: &[u8]) -> bool {
        self.is_any_operator() && self.text(src) == b"-"
    }

    pub(crate) fn is_editor_placeholder(&self, src: &[u8]) -> bool {
        self.kind == Tok::Identifier && self.text(src).starts_with(b"<#")
    }
}

pub fn is_contextual_decl_keyword_text(text: &[u8]) -> bool {
    matches!(
        text,
        b"final"
            | b"required"
            | b"optional"
            | b"lazy"
            | b"dynamic"
            | b"infix"
            | b"prefix"
            | b"postfix"
            | b"__consuming"
            | b"mutating"
            | b"nonmutating"
            | b"convenience"
            | b"override"
            | b"open"
            | b"weak"
            | b"unowned"
            | b"indirect"
            | b"isolated"
            | b"nonisolated"
            | b"distributed"
            | b"actor"
            | b"package"
            | b"consuming"
            | b"borrowing"
            | b"_const"
            | b"_local"
            | b"_compilerInitialized"
            | b"async"
            | b"macro"
            | b"using"
    )
}

pub fn is_contextual_modifier_text(text: &[u8]) -> bool {
    is_contextual_decl_keyword_text(text) && !matches!(text, b"macro" | b"using")
}

pub fn is_decl_attribute_name(text: &[u8]) -> bool {
    matches!(
        text,
        b"_silgen_name"
            | b"available"
            | b"final"
            | b"objc"
            | b"required"
            | b"optional"
            | b"dynamicCallable"
            | b"main"
            | b"_exported"
            | b"dynamicMemberLookup"
            | b"NSCopying"
            | b"IBAction"
            | b"IBDesignable"
            | b"IBInspectable"
            | b"IBOutlet"
            | b"NSManaged"
            | b"lazy"
            | b"LLDBDebuggerFunction"
            | b"UIApplicationMain"
            | b"unsafe_no_objc_tagged_pointer"
            | b"inline"
            | b"_semantics"
            | b"dynamic"
            | b"infix"
            | b"prefix"
            | b"postfix"
            | b"_transparent"
            | b"requires_stored_property_inits"
            | b"_neverEmitIntoClient"
            | b"nonobjc"
            | b"_fixed_layout"
            | b"inlinable"
            | b"_specialize"
            | b"objcMembers"
            | b"_compilerInitialized"
            | b"_lexicalLifetimes"
            | b"__consuming"
            | b"mutating"
            | b"nonmutating"
            | b"convenience"
            | b"override"
            | b"_hasStorage"
            | b"private"
            | b"fileprivate"
            | b"internal"
            | b"public"
            | b"package"
            | b"open"
            | b"__setter_access"
            | b"__raw_doc_comment"
            | b"weak"
            | b"unowned"
            | b"_effects"
            | b"__objc_bridged"
            | b"NSApplicationMain"
            | b"_objc_non_lazy_realization"
            | b"__synthesized_protocol"
            | b"testable"
            | b"_alignment"
            | b"rethrows"
            | b"_swift_native_objc_runtime_base"
            | b"indirect"
            | b"warn_unqualified_access"
            | b"_show_in_interface"
            | b"c"
            | b"_cdecl"
            | b"usableFromInline"
            | b"discardableResult"
            | b"GKInspectable"
            | b"_implements"
            | b"_objcRuntimeName"
            | b"_staticInitializeObjCMetadata"
            | b"_restatedObjCConformance"
            | b"implementation"
            | b"_objcImplementation"
            | b"_optimize"
            | b"_clangImporterSynthesizedType"
            | b"_weakLinked"
            | b"frozen"
            | b"_frozen"
            | b"_forbidSerializingReference"
            | b"_hasInitialValue"
            | b"_nonoverride"
            | b"_dynamicReplacement"
            | b"_borrowed"
            | b"_private"
            | b"_alwaysEmitIntoClient"
            | b"_implementationOnly"
            | b"_custom"
            | b"propertyWrapper"
            | b"_disfavoredOverload"
            | b"resultBuilder"
            | b"_projectedValueProperty"
            | b"_nonEphemeral"
            | b"differentiable"
            | b"_hasMissingDesignatedInitializers"
            | b"_inheritsConvenienceInitializers"
            | b"_typeEraser"
            | b"IBSegueAction"
            | b"_originallyDefinedIn"
            | b"derivative"
            | b"_spi"
            | b"transpose"
            | b"noDerivative"
            | b"export"
            | b"actor"
            | b"isolated"
            | b"globalActor"
            | b"_specializeExtension"
            | b"async"
            | b"Sendable"
            | b"_marker"
            | b"reasync"
            | b"_owned"
            | b"nonisolated"
            | b"_unsafeInheritExecutor"
            | b"_implicitSelfCapture"
            | b"_inheritActorContext"
            | b"_eagerMove"
            | b"distributed"
            | b"_noEagerMove"
            | b"_assemblyVision"
            | b"_nonSendable"
            | b"_noImplicitCopy"
            | b"_noLocks"
            | b"_noAllocation"
            | b"preconcurrency"
            | b"_const"
            | b"_unavailableFromAsync"
            | b"exclusivity"
            | b"backDeployed"
            | b"_backDeploy"
            | b"_local"
            | b"_moveOnly"
            | b"_alwaysEmitConformanceMetadata"
            | b"_expose"
            | b"_spiOnly"
            | b"_documentation"
            | b"_noMetadata"
            | b"consuming"
            | b"borrowing"
            | b"attached"
            | b"freestanding"
            | b"used"
            | b"section"
            | b"storageRestrictions"
            | b"_rawLayout"
            | b"_extern"
            | b"_nonescapable"
            | b"_unsafeNonescapableResult"
            | b"_staticExclusiveOnly"
            | b"extractConstantsFromMembers"
            | b"_noRuntime"
            | b"_noExistentials"
            | b"_noObjCBridging"
            | b"_noManualOwnership"
            | b"_allowFeatureSuppression"
            | b"_disallowFeatureSuppression"
            | b"_preInverseGenerics"
            | b"_preInverseGenericsExceptCopyable"
            | b"sensitive"
            | b"unsafe"
            | b"lifetime"
            | b"_lifetime"
            | b"_addressableSelf"
            | b"_addressableForDependencies"
            | b"safe"
            | b"abi"
            | b"reparentable"
            | b"const"
            | b"constInitialized"
            | b"nonexhaustive"
            | b"concurrent"
            | b"specialized"
            | b"_unsafeSelfDependentResult"
            | b"diagnose"
            | b"_spi_available"
    )
}

pub fn is_decl_attribute_rejected_by_parser(text: &[u8]) -> bool {
    matches!(
        text,
        b"__setter_access"
            | b"__raw_doc_comment"
            | b"__objc_bridged"
            | b"__synthesized_protocol"
            | b"_staticInitializeObjCMetadata"
            | b"_restatedObjCConformance"
            | b"_clangImporterSynthesizedType"
            | b"_forbidSerializingReference"
            | b"_custom"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeAttr {
    Simple,
    SilSimple,
    Convention,
    Differentiable,
    Lifetime,
    OpaqueReturnTypeOf,
    Isolated,
    Opened,
    PackElement,
}

pub fn type_attribute_kind(text: &[u8]) -> Option<TypeAttr> {
    Some(match text {
        b"autoclosure" | b"escaping" | b"noDerivative" | b"Sendable" | b"retroactive" | b"reparented"
        | b"unchecked" | b"preconcurrency" | b"unsafe" | b"_local" | b"_noMetadata" | b"nonisolated"
        | b"_addressable" | b"concurrent" => TypeAttr::Simple,
        b"async"
        | b"block_storage"
        | b"box"
        | b"dynamic_self"
        | b"error"
        | b"error_indirect"
        | b"error_unowned"
        | b"out"
        | b"direct"
        | b"in"
        | b"inout"
        | b"inout_aliasable"
        | b"in_guaranteed"
        | b"in_cxx"
        | b"in_constant"
        | b"noescape"
        | b"pack_owned"
        | b"pack_guaranteed"
        | b"pack_inout"
        | b"pack_out"
        | b"owned"
        | b"unowned_inner_pointer"
        | b"guaranteed"
        | b"guaranteed_address"
        | b"autoreleased"
        | b"callee_owned"
        | b"callee_guaranteed"
        | b"objc_metatype"
        | b"pseudogeneric"
        | b"unimplementable"
        | b"yields"
        | b"yield_once"
        | b"yield_once_2"
        | b"yield_many"
        | b"captures_generics"
        | b"moveOnly"
        | b"sil_isolated"
        | b"sil_sending"
        | b"sil_implicit_leading_param"
        | b"caller_isolated"
        | b"thin"
        | b"thick" => TypeAttr::SilSimple,
        b"convention" => TypeAttr::Convention,
        b"differentiable" => TypeAttr::Differentiable,
        b"_lifetime" => TypeAttr::Lifetime,
        b"_opaqueReturnTypeOf" => TypeAttr::OpaqueReturnTypeOf,
        b"isolated" => TypeAttr::Isolated,
        b"opened" => TypeAttr::Opened,
        b"pack_element" => TypeAttr::PackElement,
        _ => return None,
    })
}

pub(crate) fn is_renamed_decl_attribute_name(text: &[u8]) -> bool {
    matches!(
        text,
        b"availability"
            | b"inlineable"
            | b"_versioned"
            | b"_inlineable"
            | b"propertyDelegate"
            | b"_propertyWrapper"
            | b"_functionBuilder"
            | b"_section"
            | b"_used"
            | b"warn"
            | b"actorIndependent"
            | b"warn_unused_result"
            | b"_unsafeSendable"
            | b"_unsafeMainActor"
            | b"expression"
            | b"_unavailableInEmbedded"
    )
}
