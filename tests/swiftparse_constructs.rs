use regula::swiftparse::parser::{Options, parse_tree};
use regula::swiftparse::token::Tok;
use regula::swiftparse::tree::NodeKind;

fn errors(source: &str) -> u32 {
    parse_tree(source.as_bytes(), Options::default()).parsed.errors
}

fn kinds(source: &str) -> Vec<NodeKind> {
    parse_tree(source.as_bytes(), Options::default()).nodes.iter().map(|node| node.kind).collect()
}

macro_rules! enum_case_parameter_modes {
    ($($test:ident: $swift6:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let swift6 = $swift6;
                let source = "enum E {\n  case modify(@Sendable (_ a: Int, _ b: Int) -> Int?)\n}\n";

                let tree = parse_tree(source.as_bytes(), Options { swift6, ..Options::default() });

                assert_eq!(tree.parsed.errors, 0, "swift6: {swift6}");
                assert!(tree.nodes.iter().any(|node| node.kind == NodeKind::AttributedType), "swift6: {swift6}");
            }
        )*
    };
}

enum_case_parameter_modes! {
    an_enum_case_parameter_reads_a_leading_sendable_as_a_type_attribute_in_swift5_mode: false,
    an_enum_case_parameter_reads_a_leading_sendable_as_a_type_attribute_in_swift6_mode: true,
}

macro_rules! ownership_specifiers {
    ($($test:ident: $specifier:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let specifier = $specifier;
                let source =
                    format!("func f(_ x: {specifier} Foo) {{}}\nstruct S {{ init(_ r: {specifier} Request) {{}} }}\n");

                assert_eq!(errors(&source), 0, "{specifier}");
            }
        )*
    };
}

ownership_specifiers! {
    parameter_ownership_specifier_consuming_is_read_by_the_type_attribute_list: "consuming",
    parameter_ownership_specifier_borrowing_is_read_by_the_type_attribute_list: "borrowing",
    parameter_ownership_specifier_owned_is_read_by_the_type_attribute_list: "__owned",
    parameter_ownership_specifier_shared_is_read_by_the_type_attribute_list: "__shared",
}

#[test]
fn parameter_ownership_specifiers_are_read_by_the_type_attribute_list() {
    assert!(kinds("func f(_ x: consuming Foo) {}\n").contains(&NodeKind::AttributedType));
    assert_eq!(errors("let c: (consuming Foo) -> Void = { _ in }\n"), 0);
}

#[test]
fn a_specifier_is_a_type_name_unless_a_type_follows_it() {
    assert_eq!(errors("func f(_ x: consuming) {}\nlet a: [borrowing] = []\n"), 0);
    assert_eq!(errors("let t: (isolated, Int) = (a, 1)\n"), 0);
}

#[test]
fn isolated_parameter_types_are_read_by_the_type_attribute_list() {
    assert_eq!(errors("func f(a: isolated Foo) {}\n"), 0);
    assert_eq!(errors("func g(isolation: isolated (any Actor)? = #isolation) async {}\n"), 0);
}

#[test]
fn a_trailing_comma_ends_a_generic_parameter_list() {
    assert_eq!(errors("struct S<A, B,> {}\nfunc f<T,>(_ t: T) {}\n"), 0);
    assert_eq!(errors("let x = Array<Int,>()\n"), 0);
}

#[test]
fn a_trailing_comma_in_a_where_clause_is_an_error() {
    assert_ne!(errors("extension S where A: P, {}\n"), 0);
}

#[test]
fn attributes_before_a_closure_signature_leave_its_parameters_alone() {
    assert_eq!(errors("let c = { @Sendable (x: Int) -> Int in x }\n"), 0);
    assert_eq!(errors("let d = { @Sendable @MainActor (x: Int) in x }\n"), 0);
    assert!(kinds("let c = { @Sendable (x: Int) -> Int in x }\n").contains(&NodeKind::ClosureParameterClause));
}

#[test]
fn any_as_an_expression_is_the_any_type_alone() {
    assert_eq!(errors("let t = Any.self\nlet u = Any?.self\nlet v = f(as: Any.self)!\n"), 0);
}

#[test]
fn a_diagnostic_from_a_backtracked_lookahead_is_dropped() {
    assert_eq!(errors("func f() {\n  if a < b, b >= c { }\n}\n"), 0);
    assert!(errors("func f() {\n  a =b\n}\n") > 0, "outside a lookahead the diagnostic stays");
}

#[test]
fn a_tuple_type_takes_a_keyword_as_a_label() {
    assert_eq!(errors("var l: [(import: Int, b: Int)] = []\n"), 0);
    assert_eq!(errors("func f() -> (class: Int, struct: String) { (1, \"\") }\n"), 0);
    assert_eq!(errors("let t: (inout Int) -> Void = { _ in }\n"), 0);
}

#[test]
fn a_case_pattern_in_a_condition_takes_a_type_annotation() {
    assert_eq!(
        errors("func f() {\n  guard case let x: Int = y else { return }\n  if case let z: String = w {}\n}\n"),
        0
    );
}

#[test]
fn regex_literals_are_reported_to_the_caller() {
    let source = "let r = /^]: (\\d+)$/\nlet s = #/a`b/#\n";
    let tree = parse_tree(source.as_bytes(), Options { swift6: true, ..Options::default() });
    assert_eq!(tree.parsed.errors, 0);
    let texts: Vec<&str> = tree
        .tokens
        .iter()
        .filter(|token| token.kind == Tok::RegexLiteral)
        .map(|token| &source[token.start as usize..token.end as usize])
        .collect();
    assert_eq!(texts, ["/^]: (\\d+)$/", "#/a`b/#"]);
}

macro_rules! regex_literals_opening_like_another_literal {
    ($($test:ident: $source:expr, $regex:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let source = $source;

                let tree = parse_tree(source.as_bytes(), Options { swift6: true, ..Options::default() });

                assert_eq!(tree.parsed.errors, 0);
                let texts: Vec<&str> = tree
                    .tokens
                    .iter()
                    .filter(|token| token.kind == Tok::RegexLiteral)
                    .map(|token| &source[token.start as usize..token.end as usize])
                    .collect();
                assert_eq!(texts, [$regex]);
            }
        )*
    };
}

regex_literals_opening_like_another_literal! {
    a_regex_literal_holding_a_pound_reads_as_one_regex: "let r = /#/\n", "/#/",
    a_regex_literal_holding_a_quote_reads_as_one_regex: "let r = /\"/\n", "/\"/",
    a_regex_literal_holding_three_quotes_reads_as_one_regex: "let r = /\"\"\"/\n", "/\"\"\"/",
    a_regex_argument_holding_a_pound_reads_as_one_regex: "let r = f(/#/)\n", "/#/",
}

fn texts(source: &str, kind: NodeKind) -> Vec<String> {
    parse_tree(source.as_bytes(), Options::default())
        .nodes
        .iter()
        .filter(|node| node.kind == kind)
        .map(|node| source[node.start as usize..node.end as usize].to_string())
        .collect()
}

#[test]
fn an_extended_availability_attribute_reads_each_argument() {
    let source = "@available(*, unavailable, message: \"no\", renamed: \"g()\")\nfunc f() {}\n";
    assert_eq!(errors(source), 0);
    assert_eq!(
        texts(source, NodeKind::AvailabilityArgumentList),
        ["(*, unavailable, message: \"no\", renamed: \"g()\")"]
    );
    assert_eq!(
        texts(source, NodeKind::AvailabilityArgument),
        ["*", "unavailable", "message: \"no\"", "renamed: \"g()\""]
    );
    assert_eq!(texts(source, NodeKind::AvailabilityLabeledArgument), ["message: \"no\"", "renamed: \"g()\""]);
}

#[test]
fn a_short_availability_attribute_reads_platform_versions() {
    let source = "@available(iOS 13, macOS 10.15.1, *)\nfunc f() {}\n";
    assert_eq!(errors(source), 0);
    assert_eq!(texts(source, NodeKind::AvailabilityArgument), ["iOS 13", "macOS 10.15.1", "*"]);
    assert_eq!(texts(source, NodeKind::PlatformVersion), ["iOS 13", "macOS 10.15.1"]);
    assert_eq!(texts(source, NodeKind::VersionTuple), ["13", "10.15.1"]);
    assert_eq!(texts("@available(iOS, introduced: 13.0, deprecated)\nfunc f() {}\n", NodeKind::VersionTuple), ["13.0"]);
}

#[test]
fn availability_arguments_the_parser_rejects_are_errors() {
    assert!(errors("@available(iOS)\nfunc f() {}\n") > 0);
    assert!(errors("@available(*, sometimes)\nfunc f() {}\n") > 0);
    assert!(errors("@available\nfunc f() {}\n") > 0);
    assert!(errors("@available(iOS 13, introduced: 14)\nfunc f() {}\n") > 0);
    assert!(errors("if #available(iOS 13 && macOS 11) {}\n") > 0);
    assert!(errors("if #available(iOS 13,) {}\n") > 0);
    assert_eq!(errors("if #unavailable(iOS 13,) {}\n"), 0);
}

#[test]
fn an_availability_condition_is_a_node_with_its_arguments() {
    let source = "if #available(iOS 13, *) {}\nguard #unavailable(macOS 12) else { return }\n";
    assert_eq!(texts(source, NodeKind::AvailabilityCondition), ["#available(iOS 13, *)", "#unavailable(macOS 12)"]);
    assert_eq!(texts(source, NodeKind::AvailabilityArgument), ["iOS 13", "*", "macOS 12"]);
    assert_eq!(texts("if #_hasSymbol(foo(x:)) {}\n", NodeKind::DeclNameArguments), ["(x:)"]);
}

#[test]
fn an_objc_name_is_read_as_selector_pieces() {
    assert_eq!(texts("@objc(foo:bar:) func f(a: Int, b: Int) {}\n", NodeKind::ObjCSelectorPiece), ["foo:", "bar:"]);
    assert_eq!(texts("@objc(::) func f(_ a: Int, _ b: Int) {}\n", NodeKind::ObjCSelectorPiece), [":", ":"]);
    assert_eq!(texts("@objc(name) func f() {}\n", NodeKind::ObjCSelectorPieceList), ["(name)"]);
    assert!(errors("@objc() func f() {}\n") > 0);
}

#[test]
fn an_attribute_with_one_option_takes_only_the_options_it_knows() {
    assert_eq!(errors("@inline(never) func f() {}\n@inline(__always) func g() {}\n"), 0);
    assert_eq!(texts("@inline(never) func f() {}\n", NodeKind::LabeledExpr), ["never"]);
    assert!(errors("@inline(sometimes) func f() {}\n") > 0);
    assert!(errors("@inline func f() {}\n") > 0);
    assert_eq!(errors("@_nonSendable class C {}\n"), 0);
}

#[test]
fn a_simple_attribute_leaves_a_following_parenthesis_alone() {
    let source = "let c = { @Sendable (x: Int) -> Int in x }\n";
    assert_eq!(errors(source), 0);
    assert_eq!(texts(source, NodeKind::Attribute), ["@Sendable"]);
    assert_eq!(texts(source, NodeKind::ClosureParameterClause), ["(x: Int)"]);
}

#[test]
fn closure_attributes_are_attribute_nodes() {
    let source = "let c = { @MainActor [weak self] in self }\nlet d = { @Foo(1) in 2 }\n";
    assert_eq!(texts(source, NodeKind::Attribute), ["@MainActor", "@Foo(1)"]);
}

#[test]
fn lifetime_dependencies_are_read_as_their_expressions() {
    let source =
        "@_lifetime(borrow x, copy y)\nfunc f(x: Int, y: Int) -> Int { x }\n@_lifetime(&z)\nfunc g(z: inout Int) {}\n";
    assert_eq!(errors(source), 0);
    assert_eq!(texts(source, NodeKind::BorrowExpr), ["borrow x"]);
    assert_eq!(texts(source, NodeKind::CopyExpr), ["copy y"]);
    assert_eq!(texts(source, NodeKind::InOutExpr), ["&z"]);
    assert!(errors("@_lifetime(0: borrow x)\nfunc f(x: Int) -> Int { x }\n") > 0);
}

#[test]
fn a_macro_role_names_its_role_and_introduced_names() {
    let source = "@attached(extension, conformances: Equatable, names: named(x), arbitrary)\nmacro M() = #externalMacro(module: \"M\", type: \"T\")\n";
    assert_eq!(errors(source), 0);
    assert_eq!(texts(source, NodeKind::FunctionCallExpr)[0], "named(x)");
    assert!(errors("@attached(expression)\nmacro M() = #externalMacro(module: \"M\", type: \"T\")\n") > 0);
    assert!(errors("@freestanding(member)\nmacro M() = #externalMacro(module: \"M\", type: \"T\")\n") > 0);
}

#[test]
fn autodiff_and_specialization_attributes_have_their_own_argument_nodes() {
    let source = "@_specialize(exported: true, kind: full, where T == Int)\nfunc f<T>(_ t: T) {}\n";
    assert_eq!(errors(source), 0);
    assert_eq!(texts(source, NodeKind::LabeledSpecializeArgument), ["exported: true", "kind: full"]);
    assert_eq!(
        texts(
            "@_specialize(availability: macOS 10.15, *; where T == Int)\nfunc f<T>(_ t: T) {}\n",
            NodeKind::SpecializeAvailabilityArgument
        ),
        ["availability: macOS 10.15, *;"]
    );
    let derivative = "@derivative(of: Foo.bar.get, wrt: (x, y))\nfunc d() {}\n";
    assert_eq!(errors(derivative), 0);
    assert_eq!(texts(derivative, NodeKind::DifferentiabilityWithRespectToArgument), ["wrt: (x, y)"]);
    assert_eq!(
        texts("@_dynamicReplacement(for: original(x:))\nfunc r(x: Int) {}\n", NodeKind::DeclNameArguments),
        ["(x:)"]
    );
    assert!(errors("@differentiable(_forward)\nfunc f(x: Float) -> Float { x }\n") > 0);
}

#[test]
fn platform_lists_and_documentation_arguments_are_nodes() {
    let back = "@backDeployed(before: macOS 12, iOS 15.0)\npublic func f() {}\n";
    assert_eq!(texts(back, NodeKind::PlatformVersion), ["macOS 12", "iOS 15.0"]);
    let moved = "@_originallyDefinedIn(module: \"Old\", macOS 10.15)\npublic struct S {}\n";
    assert_eq!(texts(moved, NodeKind::PlatformVersion), ["macOS 10.15"]);
    let doc = "@_documentation(visibility: private, metadata: tag)\npublic func f() {}\n";
    assert_eq!(texts(doc, NodeKind::DocumentationAttributeArgument), ["visibility: private", "metadata: tag"]);
    assert!(errors("@_documentation(visibility: secret)\npublic func f() {}\n") > 0);
}

#[test]
fn selector_and_key_path_arguments_are_expressions() {
    let source = "_ = #selector(getter: Sel.name)\n_ = #keyPath(Sel.name.count)\n_ = #selector(Sel.foo(_:bar:))\n";
    assert_eq!(errors(source), 0);
    assert_eq!(texts(source, NodeKind::LabeledExpr), ["getter: Sel.name", "Sel.name.count", "Sel.foo(_:bar:)"]);
    assert_eq!(texts(source, NodeKind::DeclNameArguments), ["(_:bar:)"]);
}

#[test]
fn a_thrown_error_type_is_a_throws_clause() {
    let source = "func f() throws(E) {}\nlet g: () throws(E) -> Void = {}\nfunc h() { do throws(E) {} catch {} }\nlet c = { () throws(E) in }\n";
    assert_eq!(errors(source), 0);
    assert_eq!(texts(source, NodeKind::ThrowsClause), ["throws(E)", "throws(E)", "throws(E)", "throws(E)"]);
}

#[test]
fn argument_labels_of_a_name_are_decl_name_arguments() {
    let source = "_ = foo(x:y:)\n_ = Bar.init(coder:)\n";
    assert_eq!(texts(source, NodeKind::DeclNameArguments), ["(x:y:)", "(coder:)"]);
    assert_eq!(texts(source, NodeKind::DeclNameArgument), ["x:", "y:", "coder:"]);
}

#[test]
fn type_attribute_arguments_are_read_in_a_type() {
    let source =
        "typealias A = @convention(c, cType: \"void (*)(void)\") () -> Void\ntypealias B = @isolated(any) () -> Void\n";
    assert_eq!(errors(source), 0);
    assert_eq!(texts(source, NodeKind::LabeledExpr), ["c", "cType: \"void (*)(void)\"", "any"]);
    assert!(errors("typealias A = @isolated(some) () -> Void\n") > 0);
}
#[test]
fn a_precedence_group_body_is_read_as_its_attributes() {
    let source = "precedencegroup P {\n  higherThan: AdditionPrecedence\n  lowerThan: A, B\n  associativity: left\n  assignment: true\n}\n";
    assert_eq!(errors(source), 0);
    assert_eq!(texts(source, NodeKind::PrecedenceGroupRelation), ["higherThan: AdditionPrecedence", "lowerThan: A, B"]);
    assert_eq!(texts(source, NodeKind::PrecedenceGroupAssociativity), ["associativity: left"]);
    assert_eq!(texts(source, NodeKind::PrecedenceGroupAssignment), ["assignment: true"]);
    assert_eq!(errors("precedencegroup Q {}\n"), 0);
}

#[test]
fn a_precedence_group_attribute_the_parser_rejects_is_an_error() {
    assert!(errors("precedencegroup P { associativity: middle }\n") > 0);
    assert!(errors("precedencegroup P { assignment: yes }\n") > 0);
    assert!(errors("precedencegroup P { higherThan: A higherThan: B }\n") > 0);
    assert!(errors("precedencegroup P { strength: 3 }\n") > 0);
    assert!(errors("precedencegroup P { lowerThan: }\n") > 0);
    assert!(errors("precedencegroup P\n") > 0);
    assert!(errors("precedencegroup { }\n") > 0);
}

#[test]
fn an_operator_declared_with_a_body_is_an_error() {
    assert!(errors("infix operator +++ { associativity left }\n") > 0);
    assert!(errors("prefix operator --- {}\n") > 0);
    assert_eq!(errors("infix operator +++: AdditionPrecedence\nprefix operator ---\n"), 0);
}

#[test]
fn an_import_of_a_let_reads_its_path() {
    let source = "import let WinSDK.ERROR_BAD_ARGUMENTS\nimport func Darwin.exit\n";
    assert_eq!(errors(source), 0);
    assert_eq!(texts(source, NodeKind::ImportPath), ["WinSDK.ERROR_BAD_ARGUMENTS", "Darwin.exit"]);
}

#[test]
fn a_macro_declaration_needs_its_parameter_clause() {
    assert_eq!(errors("macro M() = #externalMacro(module: \"M\", type: \"T\")\n"), 0);
    assert_eq!(errors("macro M<T>(_ x: T) -> T = #externalMacro(module: \"M\", type: \"T\")\n"), 0);
    assert!(errors("macro M = #externalMacro(module: \"M\", type: \"T\")\n") > 0);
    assert!(errors("macro M: Int = #externalMacro(module: \"M\", type: \"T\")\n") > 0);
}

#[test]
fn declarations_on_one_line_need_a_semicolon_between_them() {
    assert!(errors("struct A { func f() {} func g() {} }\n") > 0);
    assert!(errors("struct A { let a = 1 var b = 2 }\n") > 0);
    assert!(errors("struct A { ; }\n") > 0);
    assert_eq!(errors("struct A { func f() {}; func g() {} }\nstruct B {\n  let a = 1\n  let b = 2\n}\n"), 0);
}

#[test]
fn statements_on_one_line_need_a_semicolon_between_them() {
    assert!(errors("func f() { let a = 1 let b = 2 }\n") > 0);
    assert!(errors("func f() { g() h() }\n") > 0);
    assert_eq!(errors("func f() { let a = 1; let b = 2 }\n"), 0);
}

#[test]
fn a_catch_clause_takes_a_where_guard_without_a_pattern() {
    let source = "func f() {\n  do { try g() } catch where error is E {\n  } catch {\n  }\n}\n";

    assert_eq!(errors(source), 0);
    assert_eq!(kinds(source).iter().filter(|&&kind| kind == NodeKind::CatchClause).count(), 2);
}

macro_rules! isolated_conformances {
    ($($test:ident: $source:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let source = $source;

                assert_eq!(errors(source), 0, "{source}");
            }
        )*
    };
}

isolated_conformances! {
    an_inherited_type_takes_nonisolated_in_a_class: "@MainActor\nfinal class Model: nonisolated P {}\n",
    an_inherited_type_takes_nonisolated_in_a_struct_list: "struct S: nonisolated P, Q {}\n",
    an_inherited_type_takes_nonisolated_after_another_entry: "struct S: Q, nonisolated P {}\n",
    an_inherited_type_takes_nonisolated_in_an_extension: "extension S: nonisolated P {}\n",
    an_inherited_type_takes_nonisolated_in_an_enum: "enum E: nonisolated P {}\n",
    an_inherited_type_takes_nonisolated_in_a_protocol: "protocol R: nonisolated P {}\n",
    an_inherited_type_takes_nonisolated_in_an_associated_type: "protocol R { associatedtype A: nonisolated P }\n",
    an_inherited_type_takes_a_global_actor: "@MainActor\nfinal class Model: @MainActor P {}\n",
    an_inherited_type_takes_nonisolated_after_its_attributes: "final class Model: @MainActor nonisolated P {}\n",
    an_inherited_type_takes_nonisolated_before_a_member_type: "struct S: nonisolated N.P {}\n",
    an_inherited_type_takes_nonisolated_before_a_composition: "struct S: nonisolated P & Q {}\n",
    an_inherited_type_takes_nonisolated_before_any: "struct S: nonisolated any P {}\n",
    an_inherited_type_takes_nonisolated_on_its_own_line: "struct S:\n  nonisolated\n  P {}\n",
    an_inherited_type_takes_nonisolated_after_a_specifier: "struct S: sending nonisolated P {}\n",
    an_inherited_type_takes_nonisolated_nonsending: "struct S: nonisolated(nonsending) P {}\n",
}

macro_rules! misplaced_nonisolated {
    ($($test:ident: $source:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let source = $source;

                assert!(errors(source) > 0, "{source}");
            }
        )*
    };
}

misplaced_nonisolated! {
    nonisolated_before_an_inherited_types_attribute_is_an_error: "final class Model: nonisolated @MainActor P {}\n",
    nonisolated_twice_in_an_inherited_type_is_an_error: "struct S: nonisolated nonisolated P {}\n",
    nonisolated_alone_in_an_inherited_type_is_an_error: "protocol nonisolated {}\nstruct S: nonisolated {}\n",
    nonisolated_with_a_spaced_parenthesis_in_an_inherited_type_is_an_error: "struct S: nonisolated (P) {}\n",
    nonisolated_inside_a_composition_in_an_inherited_type_is_an_error: "struct S: P & nonisolated Q {}\n",
    nonisolated_in_a_generic_argument_of_an_inherited_type_is_an_error: "struct S: G<nonisolated P> {}\n",
    nonisolated_in_a_generic_parameter_requirement_is_an_error: "struct S<T: nonisolated P> {}\n",
    nonisolated_in_a_where_clause_is_an_error: "extension S where T: nonisolated P {}\n",
    nonisolated_in_a_variable_type_is_an_error: "let x: nonisolated P\n",
}

#[test]
fn an_isolated_conformance_is_an_attributed_inherited_type() {
    let attributed = |source: &str| kinds(source).iter().filter(|&&kind| kind == NodeKind::AttributedType).count();

    assert_eq!(attributed("struct S: nonisolated P, Q {}\n"), 1);
    assert_eq!(attributed("final class Model: @MainActor nonisolated P {}\n"), 2);
    assert_eq!(attributed("struct S: P {}\n"), 0);
}

macro_rules! attribute_strings {
    ($($test:ident: $source:expr, $errors:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let source = $source;

                assert_eq!(errors(source) > 0, $errors, "{source}");
            }
        )*
    };
}

attribute_strings! {
    an_attribute_string_takes_an_escaped_backslash_before_a_parenthesis:
        "@available(*, deprecated, message: \"Use \\\\(name)\")\nfunc a() {}\n", false,
    an_attribute_string_takes_two_escaped_backslashes_before_a_parenthesis:
        "@available(*, deprecated, message: \"a \\\\\\\\(b)\")\nfunc a() {}\n", false,
    an_attribute_string_takes_an_escaped_quote_before_a_parenthesis:
        "@available(*, deprecated, message: \"a \\\"(b)\")\nfunc a() {}\n", false,
    an_attribute_string_takes_a_trailing_escaped_backslash:
        "@available(*, deprecated, renamed: \"b\", message: \"x \\\\\")\nfunc a() {}\n", false,
    an_attribute_string_with_escaped_quotes_takes_an_escaped_backslash:
        "@available(iOS, introduced: 13.0, deprecated: 26.0, message: \"Use `Text(\\\"Hello \\\\(name)\\\")`\")\nextension Text {\n  public func a() {}\n}\n", false,
    an_interpolated_attribute_string_is_an_error:
        "@available(*, deprecated, message: \"a \\(b)\")\nfunc a() {}\n", true,
    an_interpolation_after_an_escaped_backslash_in_an_attribute_string_is_an_error:
        "@available(*, deprecated, message: \"a \\\\\\(b)\")\nfunc a() {}\n", true,
}

macro_rules! generic_parameter_names {
    ($($test:ident: $source:expr, $errors:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let source = $source;

                assert_eq!(errors(source) > 0, $errors, "{source}");
            }
        )*
    };
}

generic_parameter_names! {
    a_generic_parameter_may_be_named_capital_self_in_a_protocol_extension:
        "protocol P {}\nextension P {\n  public func registerForTraitChanges<Self>(_ handler: Self) where Self: P {}\n}\n", false,
    a_generic_parameter_may_be_named_capital_self_in_a_struct: "struct S<Self> {}\n", false,
    a_generic_parameter_may_be_named_self: "func f<self>() {}\n", false,
    a_later_generic_parameter_may_be_named_capital_self: "func f<T, Self: P>(_ x: T) {}\n", false,
    a_generic_parameter_named_any_is_an_error: "func f<Any>() {}\n", true,
    a_generic_parameter_named_underscore_is_an_error: "func f<_>() {}\n", true,
}

macro_rules! attribute_string_kinds {
    ($($test:ident: $source:expr, $errors:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let source = $source;

                assert_eq!(errors(source) > 0, $errors, "{source}");
            }
        )*
    };
}

attribute_string_kinds! {
    an_availability_message_with_a_custom_delimiter_is_an_error: "@available(*, deprecated, message: #\"a\"#)\nfunc a() {}\n", true,
    an_availability_rename_with_a_custom_delimiter_is_an_error: "@available(*, deprecated, renamed: #\"b\"#)\nfunc a() {}\n", true,
    a_noasync_message_with_a_custom_delimiter_is_an_error: "@available(*, noasync, message: #\"x\"#)\nfunc a() {}\n", true,
    a_semantics_string_with_a_custom_delimiter_is_an_error: "@_semantics(#\"x\"#)\nfunc a() {}\n", true,
    a_silgen_name_with_a_custom_delimiter_is_an_error: "@_silgen_name(#\"x\"#)\nfunc a()\n", true,
    a_cdecl_name_with_a_custom_delimiter_is_an_error: "@_cdecl(#\"x\"#)\nfunc a() {}\n", true,
    a_private_import_file_with_a_custom_delimiter_is_an_error: "@_private(sourceFile: #\"A.swift\"#) import M\n", true,
    an_unavailable_from_async_message_with_a_custom_delimiter_is_an_error: "@_unavailableFromAsync(message: #\"x\"#)\nfunc a() {}\n", true,
    a_c_type_with_a_custom_delimiter_is_an_error: "let f: @convention(c, cType: #\"void (*)(void)\"#) () -> Void\n", true,
    a_section_name_is_a_string: "@section(\"a\") let a = 1\n", false,
    a_section_name_may_be_empty: "@section(\"\") let a = 1\n", false,
    a_section_name_may_be_a_multiline_string: "@section(\"\"\"\na\n\"\"\") let a = 1\n", false,
    a_section_name_follows_another_attribute: "@used @section(\"a\") let a = 1\n", false,
    a_section_name_with_a_custom_delimiter_is_an_error: "@section(#\"a\"#) let a = 1\n", true,
    a_section_name_of_a_function_with_a_custom_delimiter_is_an_error: "@section(#\"a\"#) func a() {}\n", true,
    an_underscored_section_name_with_a_custom_delimiter_is_an_error: "@_section(#\"a\"#) let a = 1\n", true,
    an_interpolated_section_name_is_an_error: "@section(\"a\\(1)\") let a = 1\n", true,
    a_section_name_that_is_default_is_an_error: "@section(default) let a = 1\n", true,
    a_section_name_that_is_an_identifier_is_an_error: "@section(foo) let a = 1\n", true,
    two_section_names_are_an_error: "@section(\"a\", \"b\") let a = 1\n", true,
    a_section_without_a_name_is_an_error: "@section let a = 1\n", true,
    an_opaque_return_type_mangling_may_be_interpolated: "var x: @_opaqueReturnTypeOf(\"$s1a\\(b)\", 0) __ = 1\n", false,
    an_opaque_return_type_mangling_may_have_a_custom_delimiter: "var x: @_opaqueReturnTypeOf(#\"$s1a\"#, 0) __ = 1\n", false,
}

macro_rules! type_attribute_positions {
    ($($test:ident: $source:expr, $errors:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let source = $source;

                assert_eq!(errors(source) > 0, $errors, "{source}");
            }
        )*
    };
}

type_attribute_positions! {
    unknown_on_a_function_is_an_error: "@unknown func f() {}\n", true,
    unknown_on_a_parameter_is_an_error: "func f(@unknown x: Int) {}\n", true,
    noescape_on_a_parameter_is_an_error: "func f(@noescape x: () -> ()) {}\n", true,
    escaping_on_a_function_is_an_error: "@escaping func f() {}\n", true,
    autoclosure_on_a_parameter_is_an_error: "func f(@autoclosure x: () -> ()) {}\n", true,
    convention_on_a_function_is_an_error: "@convention(c) func f() {}\n", true,
    retroactive_on_a_function_is_an_error: "@retroactive func f() {}\n", true,
    unchecked_on_a_function_is_an_error: "@unchecked func f() {}\n", true,
    an_opaque_return_type_on_a_function_is_an_error: "@_opaqueReturnTypeOf(\"a\", 0) func f() {}\n", true,
    a_module_qualified_noescape_is_a_custom_attribute: "@Foo.noescape func f() {}\n", false,
    a_type_attribute_after_an_ampersand_in_an_inheritance_clause_is_an_error: "struct S: P & @unchecked Q {}\n", true,
    a_type_attribute_after_an_ampersand_in_an_annotation_is_an_error: "let x: P & @Sendable Q\n", true,
    a_type_attribute_after_some_is_an_error: "func f() -> some @MainActor P { fatalError() }\n", true,
    a_type_attribute_after_any_is_an_error: "let x: any @MainActor P\n", true,
    a_type_attribute_after_each_is_an_error: "func f<each T>(_ x: repeat each @escaping T) {}\n", true,
    a_type_attribute_after_an_ampersand_of_an_existential_is_an_error: "let x: any P & @unchecked Q\n", true,
    a_type_attribute_starts_an_inherited_type: "struct S: @unchecked Sendable, P {}\n", false,
    type_attributes_start_a_function_type: "func f(_ c: @escaping @Sendable () -> Void) {}\n", false,
    a_type_attribute_starts_a_generic_argument: "let x: [any P & Q] = []\nlet y: Array<@Sendable () -> Void> = []\n", false,
    a_type_attribute_starts_a_tuple_element: "let x: (Int, @escaping () -> Void)? = nil\n", false,
    a_type_attribute_starts_a_parenthesized_type_after_any: "let x: any (@MainActor P)\n", false,
    a_type_attribute_follows_a_specifier: "func f(_ x: inout @Sendable () -> Void) {}\n", false,
    inout_after_a_type_attribute_is_an_error: "func f(_ x: @Sendable inout () -> Void) {}\n", true,
    sending_after_a_type_attribute_is_an_error: "func f(_ x: @escaping sending () -> Void) {}\n", true,
    owned_after_a_type_attribute_is_an_error: "func f(_ x: @Sendable __owned () -> Void) {}\n", true,
    borrowing_after_a_type_attribute_is_an_error: "func f(_ x: @Sendable borrowing () -> Void) {}\n", true,
    nonsending_after_a_type_attribute_is_an_error: "func f(_ x: @Sendable nonisolated(nonsending) () async -> Void) {}\n", true,
    inout_after_two_type_attributes_is_an_error: "func f(_ x: @escaping @Sendable inout () -> Void) {}\n", true,
    a_type_attribute_follows_sending: "func f(_ x: sending @escaping () -> Void) {}\n", false,
    a_type_attribute_follows_nonsending: "func f(_ x: nonisolated(nonsending) @Sendable () async -> Void) {}\n", false,
    a_type_attribute_precedes_a_type_named_like_a_specifier: "struct consuming {}\nfunc f(_ x: @MainActor consuming) {}\n", false,
}

macro_rules! parse_verdicts {
    ($($test:ident: $source:expr, $errors:expr,)*) => {
        $(
            #[test]
            fn $test() {
                let source = $source;

                assert_eq!(errors(source) > 0, $errors, "{source}");
            }
        )*
    };
}

parse_verdicts! {
    a_comparison_in_a_closure_argument_of_a_condition_is_an_error: "#if foo({ a == b })\n#endif\n", true,
    a_comparison_in_a_trailing_closure_of_a_condition_is_an_error: "#if foo { a == b }\n#endif\n", true,
    a_comparison_in_a_called_closure_of_a_condition_is_an_error: "#if { a == b }()\n#endif\n", true,
    an_addition_after_a_closure_parameter_in_a_condition_is_an_error: "#if foo({ x in x + 1 })\n#endif\n", true,
    a_comparison_in_a_closure_declaration_of_a_condition_is_an_error: "#if foo({ let y = a == b; return y })\n#endif\n", true,
    a_comparison_in_a_closure_statement_of_a_condition_is_an_error: "#if foo({ if a == b { } })\n#endif\n", true,
    a_cast_after_a_logical_operator_in_a_closure_of_a_condition_is_an_error: "#if foo({ true || a is B })\n#endif\n", true,
    a_closure_without_operators_in_a_condition_is_read: "#if foo({ true })\n#endif\n", false,
    a_comparison_in_a_macro_argument_of_a_condition_is_an_error: "#if #foo(a == b)\n#endif\n", true,
    a_comparison_in_a_closure_of_a_macro_argument_is_an_error: "#if #foo({ a == b })\n#endif\n", true,
    a_comparison_in_an_interpolation_of_a_condition_is_an_error: "#if \"\\(a == b)\"\n#endif\n", true,
    a_cast_in_an_interpolation_of_a_condition_is_read: "#if foo(\"\\(a is B)\")\n#endif\n", false,
    a_comparison_in_a_closure_after_a_member_of_a_condition_is_an_error: "#if a.map { $0 == 1 }\n#endif\n", true,
    a_multiline_string_line_less_indented_than_the_closing_delimiter_is_an_error: "let s = \"\"\"\nfoo\n  \"\"\"\n", true,
    a_multiline_string_indented_like_the_closing_delimiter_is_read: "let s = \"\"\"\n  foo\n  \"\"\"\n", false,
    a_multiline_string_with_a_line_deeper_than_the_indent_is_read: "let s = \"\"\"\n    foo\n  bar\n  \"\"\"\n", false,
    a_multiline_string_indented_with_a_tab_against_spaces_is_an_error: "let s = \"\"\"\n\tfoo\n  \"\"\"\n", true,
    a_multiline_string_indented_with_spaces_against_a_tab_is_an_error: "let s = \"\"\"\n  foo\n\t\"\"\"\n", true,
    an_empty_line_in_a_multiline_string_is_read: "let s = \"\"\"\n  foo\n\n  bar\n  \"\"\"\n", false,
    a_whitespace_line_as_long_as_the_indent_in_a_multiline_string_is_read: "let s = \"\"\"\n  foo\n  \n  bar\n  \"\"\"\n", false,
    a_whitespace_line_shorter_than_the_indent_in_a_multiline_string_is_an_error: "let s = \"\"\"\n  foo\n \n  bar\n  \"\"\"\n", true,
    a_multiline_string_closed_at_the_margin_is_read: "let s = \"\"\"\nfoo\n\"\"\"\n", false,
    a_multiline_string_closed_on_the_text_line_is_an_error: "let s = \"\"\"\n  foo\"\"\"\n", true,
    a_raw_multiline_string_less_indented_than_the_closing_delimiter_is_an_error: "let s = #\"\"\"\n  foo\n bar\n  \"\"\"#\n", true,
    a_multiline_string_indented_deeper_than_the_closing_delimiter_is_read: "let s = \"\"\"\n  a\n    b\n  \"\"\"\n", false,
    a_lone_is_in_a_condition_is_read: "#if a is B\n#endif\n", false,
    an_is_after_a_logical_operator_is_an_error: "#if true || a is B\n#endif\n", true,
    an_is_after_a_conjunction_is_an_error: "#if true && a is B\n#endif\n", true,
    an_is_before_a_logical_operator_is_read: "#if a is B || true\n#endif\n", false,
    a_lone_as_in_a_condition_is_read: "#if a as? B\n#endif\n", false,
    an_as_after_a_logical_operator_is_an_error: "#if true || a as? B\n#endif\n", true,
    a_comparison_in_a_condition_is_an_error: "#if a == b\n#endif\n", true,
    an_addition_in_a_condition_is_an_error: "#if a + b\n#endif\n", true,
    a_comparison_in_parentheses_is_an_error: "#if (a == b)\n#endif\n", true,
    a_comparison_in_call_arguments_is_an_error: "#if foo(a == b)\n#endif\n", true,
    an_is_in_call_arguments_is_read: "#if foo(a is B)\n#endif\n", false,
    a_comparison_in_an_array_is_an_error: "#if [a, b == c]\n#endif\n", true,
    a_negated_cast_is_read: "#if !(a is B)\n#endif\n", false,
    a_lone_ternary_in_a_condition_is_read: "#if a ? b : c\n#endif\n", false,
    a_ternary_before_a_logical_operator_is_an_error: "#if a ? b : c || d\n#endif\n", true,
    a_ternary_after_a_logical_operator_is_an_error: "#if d || a ? b : c\n#endif\n", true,
    a_comparison_in_a_ternary_is_an_error: "#if a ? b == c : d\n#endif\n", true,
    a_lone_assignment_in_a_condition_is_read: "#if a = b\n#endif\n", false,
    an_assignment_after_a_logical_operator_is_an_error: "#if a || b = c\n#endif\n", true,
    a_lone_arrow_in_a_condition_is_read: "#if a -> b\n#endif\n", false,
    an_arrow_after_a_logical_operator_is_an_error: "#if true || a -> b\n#endif\n", true,
    a_comparison_in_an_elseif_is_an_error: "#if false\n#elseif a == b\n#endif\n", true,
    a_cast_before_a_logical_operator_in_an_elseif_is_read: "#if a\n#elseif b is C || d\n#endif\n", false,
    a_comparison_in_a_nested_version_clause_is_not_read: "#if swift(>=99)\n#if a == b\n#endif\n#endif\n", false,
    a_comparison_in_a_nested_flag_clause_is_an_error: "#if true\n#if a == b\n#endif\n#endif\n", true,
    a_comparison_in_a_member_list_condition_is_an_error: "struct S {\n#if a == b\nvar x = 1\n#endif\n}\n", true,
    a_comparison_in_a_statement_condition_is_an_error: "func f() {\n#if a == b\nlet x = 1\n#endif\n}\n", true,
    a_comparison_in_an_attribute_condition_is_an_error: "@available(*, deprecated)\n#if a == b\nstruct S {}\n#endif\n", true,
    a_version_check_with_a_negated_platform_is_read: "#if swift(>=5.9) && !os(Linux)\n#endif\n", false,
    an_unclosed_brace_in_a_version_clause_ends_at_the_endif: "#if swift(>=99)\nfunc f() {\n#endif\nlet x = 1\n", false,
    a_stray_closing_brace_in_a_version_clause_is_skipped: "#if swift(>=99)\n}\n#endif\nlet x = 1\n", false,
    an_unclosed_paren_in_a_version_clause_ends_at_the_endif: "#if swift(>=99)\nlet a = (\n#endif\nlet x = 1\n", false,
    an_unclosed_bracket_in_a_version_clause_ends_at_the_else: "#if swift(>=99)\nlet a = [\n#else\nlet b = 1\n#endif\n", false,
    a_stray_brace_in_a_version_clause_does_not_hide_the_else: "#if swift(>=99)\n}\n#else\nlet b = 1\n#endif\nlet y = )\n", true,
    an_unclosed_brace_in_a_version_clause_of_a_member_list_is_skipped: "struct S {\n#if swift(>=99)\n  func f() {\n#endif\n}\n", false,
    a_stray_brace_in_a_nested_version_clause_is_skipped: "#if swift(>=99)\n#if os(macOS)\n}\n#endif\n#endif\nlet x = 1\n", false,
    unclosed_braces_in_a_version_clause_leave_the_outer_brace_unmatched: "#if swift(>=99)\n{{{\n#endif\n}\n", true,
    a_broken_attribute_in_a_version_clause_is_skipped: "#if swift(>=99)\n@foo(\n#endif\nstruct S {}\n", false,
    a_broken_attribute_in_a_flag_clause_is_an_error: "#if DEBUG\n@)))\n#endif\nstruct S {}\n", true,
    a_swift_version_clause_body_is_not_diagnosed: "#if swift(>=3.0)\nlet x = )\n#endif\nlet y = 1\n", false,
    a_future_swift_version_clause_body_is_not_diagnosed: "#if swift(>=99.0)\nblah blah\n#endif\n", false,
    a_compiler_version_clause_body_is_not_diagnosed: "#if compiler(>=6.0)\nlet x = )\n#endif\n", false,
    a_private_compiler_version_clause_body_is_not_diagnosed: "#if _compiler_version(\"5\")\nlet x = )\n#endif\n", false,
    an_else_after_a_version_clause_is_not_diagnosed: "#if swift(>=2.2)\nlet x: Int\n#else\nlet x: @#$()%&*)@#$(%&*\n#endif\n", false,
    a_version_condition_anded_with_a_flag_is_not_diagnosed: "#if swift(>=6.0) && FOO\nCreate the future!\n#endif\n", false,
    a_negated_version_condition_is_not_diagnosed: "#if !swift(>=6.0)\nlet x = )\n#endif\n", false,
    a_parenthesized_version_condition_is_not_diagnosed: "#if (swift(>=6.0))\nlet x = )\n#endif\n", false,
    a_version_clause_inside_an_if_config_is_not_diagnosed: "#if canImport(M)\nstruct Foo {}\n#if swift(>=5.99)\nextension Foo: @unknown {}\n#endif\n#endif\n", false,
    a_version_clause_of_a_member_block_is_not_diagnosed: "struct S {\n#if swift(>=5.99)\nlet x = )\n#endif\n}\n", false,
    a_version_clause_of_a_statement_list_is_not_diagnosed: "func f() {\n#if swift(>=5.99)\nlet x = )\n#endif\n}\n", false,
    a_version_clause_does_not_hide_the_text_after_it: "#if swift(>=5.99)\nlet x = )\n#endif\nlet y = )\n", true,
    a_clause_after_a_version_clause_with_another_condition_is_diagnosed: "#if swift(>=5.99)\n#elseif DEBUG\nlet x = )\n#endif\n", true,
    a_flag_clause_body_is_diagnosed: "#if DEBUG\nlet x = )\n#endif\n", true,
    a_true_clause_body_is_diagnosed: "#if true\nlet x = )\n#endif\n", true,
    a_platform_clause_body_is_diagnosed: "#if os(macOS)\nlet x = )\n#endif\n", true,
    a_disjunction_with_a_flag_is_diagnosed: "#if swift(>=5.99) || DEBUG\nlet x = )\n#endif\n", true,
    an_else_after_a_flag_clause_is_diagnosed: "#if DEBUG\n#else\nlet x = )\n#endif\n", true,
    an_else_after_a_clause_that_follows_a_version_clause_is_diagnosed: "#if swift(>=5.99)\n#elseif DEBUG\n#else\nlet x = )\n#endif\n", true,
    an_escaped_newline_on_the_last_line_of_a_multiline_string_is_an_error: "let s = \"\"\"\nfoo \\\n\"\"\"\n", true,
    an_escaped_newline_before_text_in_a_multiline_string_is_read: "let s = \"\"\"\nfoo \\\nbar\n\"\"\"\n", false,
    an_escaped_backslash_on_the_last_line_of_a_multiline_string_is_read: "let s = \"\"\"\nfoo \\\\\n\"\"\"\n", false,
    an_escaped_newline_on_the_last_line_of_a_raw_multiline_string_is_read: "let s = #\"\"\"\nfoo \\\n\"\"\"#\n", false,
    a_where_clause_inside_generic_parameters_is_an_error: "func f<T: P where T.A: Q>(_ x: T) {}\n", true,
    a_where_clause_after_generic_parameters_is_read: "func f<T: P>(_ x: T) where T.A: Q {}\n", false,
    an_enum_case_payload_on_the_next_line_is_an_error: "enum E {\n  case a\n    (Int)\n}\n", true,
    an_enum_case_payload_on_the_same_line_is_read: "enum E {\n  case a(Int)\n  case b\n}\n", false,
    a_space_after_the_pound_of_a_macro_is_an_error: "# myMacroName\n", true,
    a_space_after_the_pound_of_an_expression_macro_is_an_error: "let x = # foo\n", true,
    a_space_after_the_pound_of_a_member_macro_is_an_error: "struct S {\n  # foo\n}\n", true,
    a_macro_without_a_space_is_read: "#myMacroName\n", false,
    two_access_levels_on_a_declaration_are_an_error: "public open func f() {}\n", true,
    a_repeated_access_level_is_an_error: "public public func f() {}\n", true,
    a_setter_access_level_beside_an_access_level_is_read: "private(set) public var x = 1\n", false,
    a_repeated_final_is_an_error: "final final class A {}\n", true,
    a_repeated_static_is_an_error: "struct S { static static let a = 1 }\n", true,
    static_after_class_is_an_error: "class C { class static func f() {} }\n", true,
    a_repeated_lazy_is_an_error: "struct S { lazy lazy var b = 1 }\n", true,
    an_unsafe_nonisolated_static_is_read: "class E { nonisolated(unsafe) static var y = 1 }\n", false,
    two_setter_access_levels_are_an_error: "private(set) public(set) var x = 1\n", true,
    an_initializer_outside_a_type_is_an_error: "func f() { init() {} }\n", true,
    an_initializer_inside_a_type_is_read: "struct S { init(_ x: Int) {} }\n", false,
    an_unnamed_function_parameter_is_an_error: "func f(Int) {}\n", true,
    a_wildcard_function_parameter_is_read: "func f(_: Int) {}\n", false,
    an_unnamed_enum_case_parameter_is_read: "enum E { case a(Int), b(String, Int) }\n", false,
    an_unnamed_closure_parameter_is_read: "let g = { (Int, String) in }\n", false,
    an_unnamed_optional_closure_parameter_is_an_error: "let g = { (Bar?) in }\n", true,
    a_destructured_closure_parameter_is_an_error: "let g = { (x, (y, z)) -> Int in x + y + z }\n", true,
    an_unnamed_array_closure_parameter_is_read: "let g = { ([Bar]) in }\n", false,
    an_initializer_accessor_after_a_trailing_closure_is_an_error: "struct S {\n  var name: [String] = [\"Hello\"] {\n    get { _name }\n    @storageRestrictions(initializes: _name)\n    init(initialValue) { _name = initialValue }\n  }\n}\n", true,
    a_let_with_an_accessor_is_an_error: "struct S { let str: String { return \"foo\" } }\n", true,
    a_var_with_an_accessor_is_read: "struct S { var str: String { return \"foo\" } }\n", false,
    a_static_property_in_a_type_is_read: "struct S { static var x = 1 }\n", false,
    a_static_property_at_file_scope_is_an_error: "static var x = 1\n", true,
    a_static_property_in_a_function_is_an_error: "func f() { static var x = 1 }\n", true,
    a_class_property_at_file_scope_is_an_error: "class var x: Int { 1 }\n", true,
    a_subscript_without_a_body_in_a_protocol_is_an_error: "protocol P { subscript() -> Bool }\n", true,
    a_subscript_with_accessors_in_a_protocol_is_read: "protocol P { subscript() -> Bool { get set } }\n", false,
    a_subscript_without_a_body_in_a_struct_is_an_error: "struct S { subscript() -> Bool }\n", true,
    a_subscript_at_file_scope_is_an_error: "subscript() -> Bool { true }\n", true,
    a_getter_body_in_a_protocol_is_an_error: "protocol P { var x: Int { get { 0 } } }\n", true,
    a_getter_and_setter_in_a_protocol_are_read: "protocol P { var x: Int { get set } }\n", false,
    a_prefix_operator_with_a_colon_is_an_error: "prefix operator <<< :\nfunc foo() {}\n", true,
    a_prefix_operator_with_a_group_is_an_error: "prefix operator +++ : Foo\n", true,
    an_infix_operator_with_a_group_is_read: "infix operator ** : PowerPrecedence\n", false,
    a_postfix_operator_starting_with_a_question_mark_is_an_error: "postfix operator ?**\n", true,
    a_postfix_operator_is_read: "postfix operator **\n", false,
    a_sil_type_attribute_is_an_error: "func test(action: @noescape (Int) -> Bool) {}\n", true,
    an_escaping_type_attribute_is_read: "func f(a: @escaping (Int) -> Void) {}\n", false,
    a_function_type_parameter_without_parentheses_is_an_error: "let f: Float -> Int\n", true,
    a_function_type_in_a_where_clause_without_parentheses_is_an_error: "func f<C: Collection>(_ x: C) where C.Element == Int -> String {\n  \"\"\n}\n", true,
    a_void_function_type_without_parentheses_is_an_error: "let x: Void -> Int\n", true,
    an_optional_tuple_function_parameter_is_an_error: "let t: (Int)? -> Int\n", true,
    an_array_function_parameter_without_parentheses_is_an_error: "let y: [Int] -> Int\n", true,
    a_metatype_function_parameter_without_parentheses_is_an_error: "let i: Int.Type -> Int\n", true,
    a_parenthesized_function_parameter_is_read: "let f: (Int) -> Int\n", false,
    a_curried_function_type_is_read: "let g: () -> () -> Int\n", false,
    a_function_type_with_effects_is_read: "let g: (Int) async throws -> Int\n", false,
    a_parenthesized_function_type_metatype_is_read: "let m: (Int).Type = Int.self\n", false,
    a_dotted_type_cannot_end_in_any: "typealias T = Foo.Any\n", true,
    an_old_protocol_composition_is_an_error: "typealias C = protocol<P, Q>\n", true,
    a_repeated_parameter_specifier_is_an_error: "func bug(a: inout inout Int) {}\n", true,
    two_different_parameter_specifiers_are_an_error: "func f(a: __owned inout Int) {}\n", true,
    a_specifier_on_each_parameter_is_read: "func f(_ a: inout Int, _ b: borrowing Int) {}\n", false,
    sending_after_a_specifier_is_read: "func f(_ x: consuming sending Foo) {}\n", false,
    tokens_after_an_endif_are_an_error: "#if DEBUG\n#endif; var x = 1\n", true,
    tokens_after_a_condition_are_an_error: "#if DEBUG foo\n#endif\n", true,
    tokens_after_an_else_are_an_error: "#if DEBUG\n#else foo\n#endif\n", true,
    a_comment_after_an_endif_is_read: "#if DEBUG\n#endif // c\n", false,
    an_interpolated_source_location_file_is_an_error: "#sourceLocation(file: \"test\\(1).swift\", line: 1)\n", true,
    a_comment_after_a_source_location_is_an_error: "#sourceLocation(file: \"a\", line: 1)  // b\n", true,
    a_source_location_with_a_reset_is_read: "#sourceLocation(file: \"a\", line: 1)\nlet x = 1\n#sourceLocation()\n", false,
    a_source_location_reset_without_a_region_is_an_error: "#sourceLocation()\n", true,
    a_source_location_line_of_zero_is_an_error: "#sourceLocation(file: \"a\", line: 0)\n", true,
    a_source_location_at_the_end_of_the_file_is_an_error: "#sourceLocation(file: \"a\", line: 1)", true,
    a_source_location_with_the_labels_swapped_is_an_error: "#sourceLocation(line: 1, file: \"a\")\n", true,
    a_source_location_file_with_a_custom_delimiter_is_an_error: "#sourceLocation(file: #\"a\"#, line: 1)\n", true,
    a_source_location_line_may_be_hexadecimal: "#sourceLocation(file: \"a\", line: 0x10)\n", false,
    a_source_location_line_may_have_underscores: "#sourceLocation(file: \"a\", line: 1_0)\n", false,
    a_source_location_line_may_be_followed_by_spaces: "#sourceLocation(file: \"a\", line: 1) \nlet x = 1\n", false,
    a_source_location_line_that_overflows_is_an_error: "#sourceLocation(file: \"a\", line: 99999999999)\n", true,
    a_line_directive_is_an_error: "#line 10 \"a.swift\"\nlet x = 1\n", true,
    a_top_level_statement_cannot_begin_with_a_closure: "{ ()\nthrows -> Void in }\n", true,
    a_top_level_closure_after_a_declaration_is_an_error: "let x = 10\n{\n print(1)\n}\n", true,
    a_closure_statement_inside_a_function_is_read: "func f() {\n  { print(1) }()\n}\n", false,
    an_if_without_a_condition_is_an_error: "if {x}() {}\n", true,
    a_while_without_a_condition_is_an_error: "while {x}() {}\n", true,
    a_guard_without_a_condition_is_an_error: "guard {x} else {}\n", true,
    a_repeat_while_without_a_condition_is_an_error: "repeat {} while {x}()\n", true,
    a_for_pattern_with_a_postfix_is_an_error: "for var elem? in arr { }\n", true,
    a_for_pattern_with_a_member_access_is_an_error: "for a.b in arr {}\n", true,
    a_for_tuple_pattern_is_read: "for (i, (a, b)) in arr {}\n", false,
    a_for_wildcard_pattern_is_read: "for _ in 1...3 {}\n", false,
    a_for_var_pattern_is_read: "for var x in arr {}\n", false,
    a_for_typed_pattern_is_read: "for i: Int in arr {}\n", false,
    a_for_unsafe_specifier_is_read: "func f(_ s: [Int]) { for unsafe x in unsafe s {} }\n", false,
    a_for_unsafe_specifier_after_the_effects_is_read: "func f(_ s: [Int]) { for try await unsafe x in s {} }\n", false,
    a_for_case_pattern_is_read: "for case let x? in arr {}\n", false,
    a_case_guard_that_binds_no_variable_after_a_binding_pattern_is_an_error: "func foo(_ a: Int?, _ b: Int?) {\n switch (a, b) {\n case let (x?, y?) where x > 0, x == y: break\n default: break\n }\n}\n", true,
    case_patterns_binding_different_names_are_an_error: "func foo(_ a: Int?) {\n switch a {\n case .some(let x), .some(let y): break\n default: break\n }\n}\n", true,
    case_patterns_binding_the_same_name_are_read: "func foo(_ a: Int?) {\n switch a {\n case .some(let x), .some(let x): break\n default: break\n }\n}\n", false,
    case_patterns_without_bindings_are_read: "func foo(_ a: Int) {\n switch a {\n case 1, 2: break\n default: break\n }\n}\n", false,
}

#[test]
fn a_version_clause_keeps_its_declarations_in_the_tree() {
    let source = "#if swift(>=5.99)\nstruct S {}\n#endif\n";

    assert!(kinds(source).contains(&NodeKind::MemberBlock));
}

#[test]
fn a_key_path_splits_the_period_off_an_operator_or_a_subscript() {
    let source = "let a = f(\\.!, \\.self)\nlet b = \\.?.count\nlet c = \\.[0]\nlet d = \\A.[0]\nlet e = \\A.b!.c?.d\nlet g = \\A.?.b\n";

    let tree = parse_tree(source.as_bytes(), Options::default());

    assert_eq!(tree.parsed.errors, 0);
    let texts: Vec<&str> = tree.tokens.iter().map(|token| &source[token.start as usize..token.end as usize]).collect();
    assert_eq!(&texts[5..9], ["\\", ".", "!", ","]);
    assert_eq!(&texts[16..21], ["\\", ".", "?", ".", "count"]);
}

parse_verdicts! {
    a_repeated_isolated_specifier_is_an_error: "func f(_ x: isolated isolated A) {}\n", true,
    a_repeated_sending_specifier_is_an_error: "func f(_ x: sending sending A) {}\n", true,
    a_repeated_nonsending_specifier_is_an_error: "func f(_ x: nonisolated(nonsending) nonisolated(nonsending) () async -> Void) {}\n", true,
    sending_before_inout_is_an_error: "func f(_ x: sending inout A) {}\n", true,
    sending_before_borrowing_is_an_error: "func f(_ x: sending borrowing A) {}\n", true,
    sending_after_borrowing_is_an_error: "func f(_ x: borrowing sending A) {}\n", true,
    sending_after_inout_is_read: "func f(_ x: inout sending A) {}\n", false,
    sending_after_isolated_is_read: "func f(_ x: isolated sending A) {}\n", false,
}

parse_verdicts! {
    an_access_level_in_a_function_body_is_an_error: "func f() {\n  private let x = 1\n}\n", true,
    an_open_class_in_a_function_body_is_an_error: "func f() {\n  open class C {}\n}\n", true,
    a_package_variable_in_a_function_body_is_an_error: "func f() {\n  package var x = 1\n}\n", true,
    a_setter_access_level_in_a_function_body_is_an_error: "func f() {\n  private(set) var x = 1\n}\n", true,
    an_access_level_in_a_closure_is_an_error: "let c = {\n  private let y = 1\n}\n", true,
    an_access_level_in_an_accessor_is_an_error: "var v: Int {\n  private let x = 1\n  return x\n}\n", true,
    an_access_level_in_a_top_level_statement_is_an_error: "if true {\n  private let x = 1\n}\n", true,
    an_access_level_in_a_default_argument_closure_is_an_error: "func f(_ g: () -> Void = { private let y = 1 }) {}\n", true,
    an_access_level_in_a_custom_attribute_closure_is_an_error: "struct S {\n  @W({ private let x = 1 }()) var y = 1\n}\n", true,
    an_access_level_on_a_member_of_a_local_type_is_read: "func f() {\n  struct S {\n    private var x = 1\n  }\n}\n", false,
    an_access_level_at_the_top_level_is_read: "print(1)\nprivate func g() {}\n", false,
    a_silgen_name_in_a_function_body_is_an_error: "func f() {\n  @_silgen_name(\"x\") func g()\n}\n", true,
    a_cdecl_in_a_function_body_is_an_error: "func f() {\n  @_cdecl(\"x\") func g() {}\n}\n", true,
    an_expose_in_a_function_body_is_an_error: "func f() {\n  @_expose(Cxx) func g() {}\n}\n", true,
    a_section_in_a_function_body_is_an_error: "func f() {\n  @section(\"x\") let y = 1\n}\n", true,
    a_derivative_in_a_function_body_is_an_error: "func f() {\n  @derivative(of: g) func h() {}\n}\n", true,
    a_transpose_in_a_function_body_is_an_error: "func f() {\n  @transpose(of: g) func h() {}\n}\n", true,
    a_c_attribute_in_a_function_body_is_read: "func f() {\n  @c(x) func g() {}\n}\n", false,
    a_silgen_name_in_a_closure_signature_is_an_error: "let c = { @_silgen_name(\"x\") in }\n", true,
    a_silgen_name_on_a_parameter_is_read: "func f(@_silgen_name(\"x\") a: Int) {}\n", false,
    a_computed_let_with_storage_is_read: "struct S {\n  @_hasStorage let x: Int { 1 }\n}\n", false,
    an_observed_let_with_storage_is_read: "struct S {\n  @_hasStorage let x: Int = 1 { willSet {} }\n}\n", false,
    a_computed_let_is_an_error: "struct S {\n  let x: Int { 1 }\n}\n", true,
}

parse_verdicts! {
    a_let_for_pattern_is_an_error: "for let x in [1] {}\n", true,
    a_let_inside_a_for_tuple_pattern_is_an_error: "for (let a, b) in [(1, 2)] {}\n", true,
    a_var_inside_a_for_tuple_pattern_is_read: "for (var a, b) in [(1, 2)] {}\n", false,
    a_var_inside_a_var_for_pattern_is_an_error: "for var (a, var b) in [(1, 2)] {}\n", true,
    a_let_inside_a_case_let_pattern_is_an_error: "switch (1, 2) {\ncase let (a, let b): break\n}\n", true,
    a_var_inside_an_if_case_let_pattern_is_an_error: "if case let .some(var x) = Optional(1) {}\n", true,
    a_let_inside_an_optional_binding_is_an_error: "let o: Int?? = 1\nif let .some(let x) = o {}\n", true,
    a_var_inside_a_let_declaration_is_an_error: "let (a, var b) = (1, 2)\n", true,
    a_binding_in_a_closure_inside_a_case_pattern_is_read: "func f(_ o: Int) {\n  switch o {\n  case let x where { if case let y = x { return y > 0 }; return false }(): break\n  default: break\n  }\n}\n", false,
    a_for_variable_named_unsafe_is_read: "let s = [1]\nfor unsafe in s {}\n", false,
    a_for_variable_named_unsafe_after_the_specifier_is_read: "let s = [1]\nfor unsafe unsafe in s {}\n", false,
    a_for_variable_named_unsafe_after_await_is_read: "func f(_ s: [Int]) async { for await unsafe in s {} }\n", false,
    a_for_variable_named_await_in_parentheses_is_read: "let s = [1]\nfor (await) in s {}\n", false,
    a_for_tuple_variable_named_await_is_read: "let s = [(1, 2)]\nfor (await, b) in s {}\n", false,
    a_name_compared_in_a_case_pattern_is_bound: "func f(_ v: Int) {\n  switch v {\n  case let a < 1, let a: break\n  default: break\n  }\n}\n", false,
    a_name_compared_with_a_name_in_a_case_pattern_binds_both: "func f(_ v: Int, _ c: Int) {\n  switch v {\n  case let a < c, let a: break\n  default: break\n  }\n}\n", true,
    a_specialized_name_in_a_case_pattern_is_not_bound: "enum E<T> { case e(T) }\nfunc f(_ v: E<Int>) {\n  switch v {\n  case let E<Int>.e(y), let y: _ = y\n  }\n}\n", false,
}

parse_verdicts! {
    an_unclosed_generic_parameter_list_in_a_version_clause_is_skipped: "#if swift(>=99)\nstruct S<T: P\n#else\nstruct S<T> {}\n#endif\n", false,
    a_bad_generic_parameter_in_a_version_clause_is_skipped: "#if swift(>=99)\nstruct S<T: P, 1\n#else\nstruct S<T> {}\n#endif\n", false,
    an_unclosed_generic_parameter_list_in_a_flag_clause_is_an_error: "#if FOO\nstruct S<T: P\n#else\nstruct S<T> {}\n#endif\n", true,
    an_unclosed_brace_in_a_version_clause_leaves_the_close_unmatched: "#if swift(>=99)\nfunc f() {\n#else\nfunc f() {\n#endif\n}\n", true,
    a_version_clause_inside_a_version_clause_is_skipped: "#if swift(>=99)\n#if compiler(>=99)\nstruct S<T: P\n#endif\nstruct T<U: Q\n#else\nlet x = 1\n#endif\n", false,
}

parse_verdicts! {
    a_requirement_of_a_closure_function_in_a_condition_is_not_folded: "#if foo({ func g<T>() where T == Int {} })\n#endif\n", false,
    a_function_type_in_a_closure_of_a_condition_is_not_folded: "#if foo({ let f: (Int) -> Int = g })\n#endif\n", false,
    a_comparison_in_a_closure_default_argument_of_a_condition_is_an_error: "#if foo({ func g(x: Bool = a == b) {} })\n#endif\n", true,
    a_comparison_in_a_closure_label_loop_of_a_condition_is_an_error: "#if foo({ outer: while a == b {} })\n#endif\n", true,
    a_comparison_in_a_condition_of_attributes_is_an_error: "#if a == b\n@objc\n#endif\nfunc f() {}\n", true,
    a_version_attribute_condition_skips_its_clause: "#if swift(>=99)\n@foo(\n#endif\nfunc f() {}\n", false,
    tokens_after_an_attribute_condition_are_an_error: "#if DEBUG foo\n@objc\n#endif\nfunc f() {}\n", true,
}

parse_verdicts! {
    a_getter_without_a_body_outside_a_protocol_is_an_error: "struct S {\n  var x: Int { get }\n}\n", true,
    a_subscript_getter_without_a_body_is_an_error: "struct S {\n  subscript(i: Int) -> Int { get }\n}\n", true,
    a_silgen_named_getter_needs_no_body: "struct S {\n  var x: Int { @_silgen_name(\"g\") get }\n}\n", false,
    a_will_set_in_a_protocol_is_an_error: "protocol P {\n  var x: Int { willSet }\n}\n", true,
    a_read_coroutine_in_a_protocol_is_an_error: "protocol P {\n  var x: Int { _read }\n}\n", true,
    a_named_setter_in_a_protocol_is_an_error: "protocol P {\n  var x: Int { get set(v) }\n}\n", true,
    a_repeated_getter_is_an_error: "struct S {\n  var x: Int { get { 1 } get { 2 } }\n}\n", true,
    a_repeated_did_set_is_an_error: "struct S {\n  var x: Int = 1 { didSet {} didSet {} }\n}\n", true,
    an_effect_on_a_setter_is_an_error: "struct S {\n  var x: Int { get { 1 } set async { } }\n}\n", true,
    a_setter_with_an_effectful_getter_is_an_error: "struct S {\n  var x: Int { get async { 1 } set { } }\n}\n", true,
    a_setter_before_an_effectful_getter_is_an_error: "struct S {\n  var x: Int { set {} get async { 1 } }\n}\n", true,
    an_effectful_getter_is_read: "struct S {\n  var x: Int { get async throws { 1 } }\n}\n", false,
    a_borrow_accessor_outside_a_type_is_an_error: "var x: Int { borrow { 1 } }\n", true,
    a_borrow_accessor_in_an_actor_is_read: "actor A {\n  var x: Int { borrow { 1 } }\n}\n", false,
    a_yielding_borrow_accessor_is_an_error: "struct S {\n  var x: Int { yielding borrow { yield y } }\n  var y = 1\n}\n", true,
    a_read_accessor_is_not_an_accessor: "struct S {\n  var y = 1\n  var x: Int { get { 1 } read { yield y } }\n}\n", true,
    a_setter_without_a_getter_is_an_error: "struct S {\n  var x: Int { set {} }\n}\n", true,
    a_getter_and_a_read_coroutine_are_an_error: "struct S {\n  var y = 1\n  var x: Int { get { 1 } _read { yield y } }\n}\n", true,
    a_borrow_with_a_setter_is_an_error: "struct S {\n  var x: Int { borrow { 1 } set {} }\n}\n", true,
    a_borrow_with_a_mutate_is_read: "struct S {\n  var y = 1\n  var x: Int { borrow { y } mutate { y = 1 } }\n}\n", false,
    an_init_accessor_in_an_extension_is_an_error: "extension Int {\n  var x: Int { init {} get { 1 } }\n}\n", true,
    an_init_accessor_on_a_subscript_is_an_error: "struct S {\n  subscript(i: Int) -> Int { init {} get { 1 } }\n}\n", true,
    an_empty_protocol_subscript_is_an_error: "protocol P {\n  subscript(i: Int) -> Int {}\n}\n", true,
    observers_without_a_getter_are_read: "struct S {\n  var x: Int { didSet {} }\n}\n", false,
}

parse_verdicts! {
    an_integer_after_a_conformance_colon_is_an_error: "func f<T>() where T: 1 {}\n", true,
    an_integer_in_a_same_type_requirement_is_read: "func f<let N: Int>() where N == 1 {}\n", false,
    an_integer_on_the_left_of_a_same_type_requirement_is_read: "struct V<let N: Int> {}\nextension V where 2 == N {}\n", false,
    a_negative_integer_in_a_same_type_requirement_is_read: "struct V<let N: Int> {}\nextension V where N == -1 {}\n", false,
    a_negative_integer_generic_argument_is_read: "struct V<let N: Int> {}\nlet v: V<-1>\n", false,
    an_integer_generic_argument_is_read: "let a: InlineArray<3, Int> = [1, 2, 3]\n", false,
    an_inline_array_count_is_read: "let a: [3 of Int] = [1, 2, 3]\n", false,
    an_integer_as_a_type_is_an_error: "let t: 1\n", true,
    an_integer_in_a_tuple_type_is_an_error: "let t: (1, Int)\n", true,
    an_integer_as_a_result_type_is_an_error: "func f() -> 1 {}\n", true,
    an_optional_integer_generic_argument_is_an_error: "struct V<let N: Int> {}\nlet v: V<1?>\n", true,
    an_unclosed_custom_attribute_generic_list_is_an_error: "@foo<\nfunc f() {}\n", true,
    a_custom_attribute_missing_its_closing_angle_is_an_error: "@Foo<Int\nfunc f() {}\n", true,
    a_custom_attribute_with_an_integer_argument_is_read: "@Foo<3>\nfunc f() {}\n", false,
}

parse_verdicts! {
    an_import_in_a_function_is_an_error: "func f() { import Foo }\n", true,
    an_import_in_a_closure_is_an_error: "let c = { import Foo }\n", true,
    an_import_in_a_type_is_an_error: "struct S { import Foo }\n", true,
    an_import_in_a_top_level_statement_is_an_error: "if true { import Foo }\n", true,
    an_import_in_a_file_scope_condition_is_read: "#if FOO\nimport Foo\n#endif\n", false,
    an_extension_in_a_function_is_an_error: "func f() { extension A {} }\n", true,
    an_extension_in_an_extension_is_an_error: "extension A { extension B {} }\n", true,
    an_operator_in_a_function_is_an_error: "func f() { prefix operator +++ }\n", true,
    an_operator_in_a_type_is_an_error: "struct S { prefix operator +++ }\n", true,
    a_precedence_group_in_a_function_is_an_error: "func f() { precedencegroup P {} }\n", true,
    a_protocol_in_a_function_is_read: "func f() { protocol P {} }\n", false,
}

parse_verdicts! {
    a_discard_in_a_closure_is_read: "let c = { discard self }\n", false,
    a_discard_of_capital_self_is_read: "func f() { discard Self }\n", false,
    a_discard_before_a_line_break_is_a_name: "let c = { discard\nself }\n", false,
    a_discard_at_file_scope_is_read: "discard self\n", false,
}
