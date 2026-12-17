use regula::swiftparse::parser::{Options, parse_tree};
use regula::swiftparse::token::{
    Tok, TypeAttr, is_contextual_decl_keyword_text, is_contextual_modifier_text, is_decl_attribute_name,
    is_decl_attribute_rejected_by_parser, type_attribute_kind,
};
use regula::swiftparse::tree::NodeKind;

fn tree(source: &str) -> (u32, Vec<NodeKind>, Vec<String>) {
    let src = source.as_bytes();
    let tree = parse_tree(src, Options::default());
    let modifiers = tree
        .parsed
        .modifiers
        .iter()
        .map(|span| String::from_utf8_lossy(&src[span.start as usize..span.end as usize]).to_string())
        .collect();
    (tree.parsed.errors, tree.nodes.iter().map(|node| node.kind).collect(), modifiers)
}

macro_rules! misc_kinds {
    ($($test:ident: $kind:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let kind = $kind;

                assert!(!kind.is_keyword(), "{kind:?}");
            }
        )*
    };
}

misc_kinds! {
    is_keyword_leaves_out_yield: Tok::KwYield,
    is_keyword_leaves_out_discard: Tok::KwDiscard,
    is_keyword_leaves_out_then: Tok::KwThen,
}

macro_rules! keyword_kinds {
    ($($test:ident: $kind:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let kind = $kind;

                assert!(kind.is_keyword(), "{kind:?}");
            }
        )*
    };
}

keyword_kinds! {
    is_keyword_keeps_associatedtype: Tok::KwAssociatedtype,
    is_keyword_keeps_inout: Tok::KwInout,
    is_keyword_keeps_throws: Tok::KwThrows,
    is_keyword_keeps_underscore: Tok::KwUnderscore,
}

macro_rules! non_contextual_texts {
    ($($test:ident: $text:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let text = $text;

                assert!(!is_contextual_modifier_text(text.as_bytes()), "{text}");
                assert!(!is_contextual_decl_keyword_text(text.as_bytes()), "{text}");
            }
        )*
    };
}

non_contextual_texts! {
    reasync_is_not_a_contextual_modifier_or_declaration_keyword: "reasync",
    setter_access_is_not_a_contextual_modifier_or_declaration_keyword: "__setter_access",
}

macro_rules! contextual_modifier_texts {
    ($($test:ident: $text:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let text = $text;

                assert!(is_contextual_modifier_text(text.as_bytes()), "{text}");
            }
        )*
    };
}

contextual_modifier_texts! {
    nonisolated_is_a_contextual_modifier: "nonisolated",
    package_is_a_contextual_modifier: "package",
    compiler_initialized_is_a_contextual_modifier: "_compilerInitialized",
    async_is_a_contextual_modifier: "async",
    borrowing_is_a_contextual_modifier: "borrowing",
}

#[test]
fn reasync_is_not_a_contextual_modifier() {
    let (errors, _, modifiers) = tree("struct S {\n  reasync func f() {}\n}\n");
    assert!(errors > 0);
    assert!(!modifiers.iter().any(|modifier| modifier == "reasync"), "{modifiers:?}");
}

macro_rules! unknown_type_attributes {
    ($($test:ident: $text:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let text = $text;

                assert_eq!(type_attribute_kind(text.as_bytes()), None, "{text}");
            }
        )*
    };
}

unknown_type_attributes! {
    lifetime_is_not_a_type_attribute: "lifetime",
    execution_is_not_a_type_attribute: "execution",
    available_is_not_a_type_attribute: "available",
    main_actor_is_not_a_type_attribute: "MainActor",
}

#[test]
fn type_attributes_are_read_by_their_type_attr_def_kind() {
    assert_eq!(type_attribute_kind(b"escaping"), Some(TypeAttr::Simple));
    assert_eq!(type_attribute_kind(b"_local"), Some(TypeAttr::Simple));
    assert_eq!(type_attribute_kind(b"convention"), Some(TypeAttr::Convention));
    assert_eq!(type_attribute_kind(b"inout"), Some(TypeAttr::SilSimple));
    assert_eq!(tree("let f: @_local (Int) -> Int = { $0 }\n").0, 0);
    assert_eq!(tree("let f: @wrapped Int = 1\n").0, 0);
    assert!(tree("func f(_ g: @available () -> Void) {}\n").0 > 0);
}

#[test]
fn declaration_attributes_are_builtin_by_decl_attr_def_not_by_case() {
    assert!(is_decl_attribute_name(b"IBAction"));
    assert!(is_decl_attribute_name(b"Sendable"));
    assert!(is_decl_attribute_name(b"_spi_available"));
    assert!(!is_decl_attribute_name(b"MainActor"));
    assert!(is_decl_attribute_rejected_by_parser(b"__setter_access"));
    assert!(!is_decl_attribute_rejected_by_parser(b"rethrows"));
    let (errors, kinds, _) = tree("struct S {\n  @wrapped(by: { 1 }) var x = 1\n}\n");
    assert_eq!(errors, 0);
    assert_eq!(kinds.iter().filter(|&&kind| kind == NodeKind::ClosureExpr).count(), 1);
    let (errors, kinds, _) = tree("@objc(load:) func load() {}\n@IBAction func tap() {}\n");
    assert_eq!(errors, 0);
    assert!(!kinds.contains(&NodeKind::IdentifierType), "{kinds:?}");
    assert!(!kinds.contains(&NodeKind::DeclReferenceExpr), "{kinds:?}");
    assert!(tree("@if func f() {}\n").0 > 0);
}

macro_rules! coroutine_accessors {
    ($($test:ident: $source:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let source = $source;

                let (errors, kinds, _) = tree(source);

                assert_eq!(errors, 0, "{source}");
                assert!(kinds.contains(&NodeKind::Accessor), "{source}");
            }
        )*
    };
}

coroutine_accessors! {
    underscored_read_is_an_accessor: "struct S {\n  var x: Int {\n    _read { yield 1 }\n  }\n}\n",
    nonmutating_underscored_modify_is_an_accessor: "struct S {\n  var storage = 0\n  var x: Int {\n    get { storage }\n    nonmutating _modify { yield &S.shared }\n  }\n  static var shared = 0\n}\n",
}

macro_rules! coroutine_spellings_without_the_feature {
    ($($test:ident: $source:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let source = $source;

                let (errors, _, _) = tree(source);

                assert!(errors > 0, "{source}");
            }
        )*
    };
}

coroutine_spellings_without_the_feature! {
    read_is_not_an_accessor_without_coroutine_accessors: "struct S {\n  var x: Int {\n    read { yield 1 }\n  }\n}\n",
    read_and_modify_are_not_accessors_without_coroutine_accessors: "struct S {\n  var storage = 0\n  var x: Int {\n    get { storage }\n    read { yield storage }\n    modify { yield &storage }\n  }\n}\n",
    nonmutating_modify_is_not_an_accessor_without_coroutine_accessors: "struct S {\n  var storage = 0\n  var x: Int {\n    get { storage }\n    nonmutating modify { yield &S.shared }\n  }\n  static var shared = 0\n}\n",
}

macro_rules! getter_expressions {
    ($($test:ident: $source:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let source = $source;

                let (errors, kinds, _) = tree(source);

                assert_eq!(errors, 0, "{source}");
                assert!(!kinds.contains(&NodeKind::Accessor), "{source}");
            }
        )*
    };
}

getter_expressions! {
    modify_followed_by_a_call_stays_a_getters_expression: "struct S {\n  func modify(_ v: Int) -> Int { v }\n  var x: Int { modify(1) }\n}\n",
    read_followed_by_a_call_stays_a_getters_expression: "struct S {\n  func read() -> Int { 1 }\n  var x: Int { read() }\n}\n",
    read_followed_by_nothing_stays_a_getters_expression: "struct S {\n  let read = 1\n  var x: Int { read }\n}\n",
}

#[test]
fn read_and_modify_followed_by_anything_but_a_brace_stay_a_getters_expression() {
    let source = "struct S {\n  func modify(_ v: Int) -> Int { v }\n  var y: Int { modify(1) }\n}\n";
    let src = source.as_bytes();
    let parsed = parse_tree(src, Options::default());
    assert_eq!(parsed.parsed.errors, 0);
    let text = |node: &regula::swiftparse::tree::Node| &source[node.start as usize..node.end as usize];
    let calls: Vec<&str> =
        parsed.nodes.iter().filter(|node| node.kind == NodeKind::FunctionCallExpr).map(text).collect();
    assert_eq!(calls, vec!["modify(1)"]);
    let blocks: Vec<&str> = parsed.nodes.iter().filter(|node| node.kind == NodeKind::AccessorBlock).map(text).collect();
    assert_eq!(blocks, vec!["{ modify(1) }"]);
    assert!(!parsed.nodes.iter().any(|node| node.kind == NodeKind::Accessor));
}

macro_rules! syntax_behind_experimental_features {
    ($($test:ident: $source:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let source = $source;

                assert_ne!(tree(source).0, 0, "{source}");
            }
        )*
    };
}

syntax_behind_experimental_features! {
    a_trailing_comma_in_an_inheritance_list_is_an_error: "protocol A {}\nprotocol B {}\nprotocol P: A, B, {}\n",
    a_trailing_comma_before_a_where_clause_is_an_error: "protocol P {}\nstruct S: P, where Self: P {}\n",
    a_trailing_comma_in_a_generic_where_clause_is_an_error: "protocol P {}\nfunc f<T>(_ t: T) where T: P, {}\n",
    a_trailing_comma_in_if_and_while_conditions_is_an_error: "func f(a: Bool, b: Bool) {\n  if a, b, {\n    print(1)\n  }\n  while a, {\n    break\n  }\n}\n",
    a_trailing_comma_in_a_guard_condition_is_an_error: "func f(a: Int?) {\n  guard let a, else { return }\n  print(a)\n}\n",
    a_trailing_comma_in_a_case_pattern_list_is_an_error: "func f(a: Int) {\n  switch a {\n  case 1, 2,:\n    break\n  default:\n    break\n  }\n}\n",
    a_do_expression_is_an_error: "func f() -> Int {\n  let x = do { try g() } catch { 0 }\n  return x\n}\n",
    a_then_statement_is_an_error: "func f(c: Bool) -> Int {\n  let y = if c {\n    print(1)\n    then 2\n  } else {\n    3\n  }\n  return y\n}\n",
}

#[test]
fn trailing_commas_in_parameter_argument_and_generic_parameter_lists_are_read() {
    for source in [
        "func f(a: Int, b: Int,) {}\n",
        "func f(a: Int, b: Int) {}\nlet x: () = f(a: 1, b: 2,)\n",
        "struct S<A, B,> {}\n",
    ] {
        assert_eq!(tree(source).0, 0, "{source}");
    }
}

#[test]
fn then_is_read_as_a_name() {
    let (errors, kinds, _) =
        tree("func f(then: Int) -> Int {\n  let a = then + 1\n  then.description\n  return then(a)\n}\n");
    assert_eq!(errors, 0);
    assert!(!kinds.contains(&NodeKind::ThenStmt));
}
