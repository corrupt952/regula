use super::control_flow::has_comment_between;
use super::nodes::{node_code, node_range, node_text};
use super::references::{
    Lookup, PlusOverloads, Resolved, declaration, declared_elsewhere, declared_elsewhere_any, plain_storage, resolve,
};
use super::strings;
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, Options, Reporter};
use crate::syntax::{NodeKind, SourceFile};

const CONCATENATED_TYPES: &[&str] = &["String", "Substring", "Array", "ArraySlice", "ContiguousArray", "Data"];

const LOCAL_TYPES: &[&str] = &["String", "Substring", "Data"];

pub(super) struct ConcatenationReassignment;

impl Norm for ConcatenationReassignment {
    norm_meta! {
        id: "concatenation-reassignment",
        group: Safety,
        description: "Append with `a += b` instead of `a = a + b` for a `String` or an array, which builds a second copy of `a` on every assignment",
        references: &["https://github.com/swiftlang/swift/blob/main/stdlib/public/core/RangeReplaceableCollection.swift"],
        autocorrect: Safe,
        scan_needs: crate::module::ScanNeeds::NOMINALS.with(crate::module::ScanNeeds::PLUS_OPERANDS),
    }
    fn pending(&self) -> bool {
        true
    }
    fn check(&self, file: &SourceFile, _options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let syntax = &file.syntax;
        let plus = PlusOverloads::of(file);
        for assignment in syntax.of_kind(NodeKind::AssignmentExpr) {
            let Some(sequence) =
                syntax.parent(assignment).filter(|&parent| syntax.kind(parent) == NodeKind::SequenceExpr)
            else {
                continue;
            };
            let elements = syntax.children(sequence);
            let Some([target, _, left, operator, right]) = elements.exact() else { continue };
            if node_text(file, operator).trim() != "+" {
                continue;
            }
            let (written, repeated) = (node_code(file, target), node_code(file, left));
            if written.len() != repeated.len()
                || !written.iter().zip(&repeated).all(|(&a, &b)| file.token_text(a) == file.token_text(b))
            {
                continue;
            }
            let (nominal, resolution) = match resolve(file, target, CONCATENATED_TYPES) {
                Some(Resolved::Here(nominal, declared_at))
                    if matches!(nominal, "String" | "Substring" | "Data") || declared_at == 0 =>
                {
                    (Some(nominal), None)
                }
                Some(Resolved::Elsewhere(declared_at, lookup)) => {
                    let wanted = if declared_at == 0 { CONCATENATED_TYPES } else { LOCAL_TYPES };
                    let accessed = match &lookup {
                        Lookup::Member(owner, steps) => Some(Query::AccessedMember(owner.clone(), steps.clone())),
                        Lookup::Call { .. } => None,
                    };
                    (None, Some((lookup.unless_other_than(wanted), wanted, accessed)))
                }
                _ => continue,
            };
            if plus.overloaded(nominal) || !appends_in_place(file, target) {
                continue;
            }
            let (start, target_end) = node_range(file, target);
            let (right_start, end) = node_range(file, right);
            let message = format!(
                "Append with `+=` instead of reassigning `{}`; `a = a + b` copies `a` before storing the result.",
                node_text(file, target).trim()
            );
            if has_comment_between(file, target_end, right_start) {
                reporter.report(start, end, message);
            } else {
                let fix = vec![Edit { start: target_end, end: right_start, text: " += ".to_string() }];
                reporter.report_with_fix(start, end, message, fix);
            }
            if let Some((unresolved, wanted, accessed)) = resolution {
                if let Some(accessed) = accessed {
                    reporter.unless(accessed);
                }
                reporter.unless(unresolved);
                reporter.unless(Query::Either(
                    Box::new(Query::PlusOverloaded(None)),
                    Box::new(declared_elsewhere_any(wanted)),
                ));
            } else if let Some(nominal) = nominal {
                reporter.unless(Query::Either(
                    Box::new(Query::PlusOverloaded(Some(nominal.to_string()))),
                    Box::new(declared_elsewhere(nominal)),
                ));
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "var s = \"\"\ns += \"x\"",
                "var s = \"\"\nlet t = \"x\"\ns = t + s",
                "var s = \"\"\ns = s + \"a\" + \"b\"",
                "func f(_ more: [Int]) {\n  var items: [Int] = []\n  items = items + more\n}",
                "func f(_ rows: inout [Int], _ more: [Int]) {\n  rows = rows + more\n}",
                "var n = 0\nn = n + 1",
                "var d: Double = 0\nd = d + 1.5",
                "var unknown = make()\nunknown = unknown + other",
                "var s = \"\"\nvar t = \"\"\ns = t + \"x\"",
                "var s = \"\"\nlet t = \"\"\nt = s + \"x\"",
                "struct Vec { var x = 0 }\nfunc + (a: Vec, b: Vec) -> Vec { a }\nvar v = Vec()\nv = v + v",
                "final class A {\n  var items: [Int] = []\n  func add(_ other: [Int]) {\n    self.items = other + self.items\n  }\n}",
                "final class A {\n  var items: [Int] = []\n  func add(_ other: [Int]) {\n    var items = 0\n    self.items += other\n    items = items + 1\n  }\n}",
                "final class A {\n  var count = 0\n  func add() {\n    self.count = self.count + 1\n  }\n}",
                "final class A {\n  var title: String?\n  func add() {\n    self.title = self.title + \"x\"\n  }\n}",
                "final class Log {\n  private var storage = \"\"\n  var text: String {\n    get { storage }\n    set { storage = newValue }\n  }\n  func add(_ line: String) {\n    text = text + line\n  }\n}",
                "final class Feed {\n  var items: [Int] = [] {\n    willSet { print(newValue.count) }\n  }\n  func add(_ more: [Int]) {\n    items = items + more\n  }\n}",
                "import SwiftUI\nstruct Editor: View {\n  @State private var text = \"\"\n  var body: some View {\n    Button(\"Add\") { text = text + \"x\" }\n  }\n}",
                "struct String {}\nvar s = String()\ns = s + s",
                "var s = \"abc\"\nlet note = \"s = s + x\"",
            ]),
            invalid: strings(&[
                "var s = \"\"\ns = s + \"x\"",
                "func f(_ x: String) {\n  var s: String = \"\"\n  s = s + x\n}",
                "var items: [Int] = []\nitems = items + [1]",
                "var items = [1, 2]\nitems = items + other",
                "final class A {\n  var items: [Int] = []\n  func add(_ other: [Int]) {\n    self.items = self.items + other\n  }\n}",
                "final class A {\n  var items: [Int] = []\n  func add(_ other: [Int]) {\n    items = items + other\n  }\n}",
                "func add(_ log: inout String, _ line: String) {\n  log = log + line\n}",
                "var data = Data()\ndata = data + chunk",
                "var path: Substring = \"\"\npath = path + tail",
                "func f(_ more: Data) {\n  var bytes = Data()\n  bytes = bytes + more\n}",
                "func f(_ bytes: inout Data, _ more: Data) {\n  bytes = bytes + more\n}",
            ]),
            fixed: vec![
                ("var s = \"\"\ns = s + \"x\"\n".to_string(), "var s = \"\"\ns += \"x\"\n".to_string()),
                (
                    "var items: [Int] = []\nitems = items + [1]\n".to_string(),
                    "var items: [Int] = []\nitems += [1]\n".to_string(),
                ),
                (
                    "final class A {\n  var log = \"\"\n  func add(_ line: String) {\n    self.log = self.log + line\n  }\n}\n"
                        .to_string(),
                    "final class A {\n  var log = \"\"\n  func add(_ line: String) {\n    self.log += line\n  }\n}\n"
                        .to_string(),
                ),
            ],
            ..Examples::default()
        }
    }
}

fn appends_in_place(file: &SourceFile, target: usize) -> bool {
    declaration(file, target).is_none_or(|declared| plain_storage(file, declared))
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn findings(source: &str) -> (usize, Vec<Edit>) {
        let found = crate::module::settled(ConcatenationReassignment, &[source]).remove(0);
        let edits = found.iter().flat_map(|finding| finding.fix.clone()).collect();
        (found.len(), edits)
    }

    #[test]
    fn concatenationReassignment_WithKnownCollectionTypes_Reports() {
        for source in [
            "var s = \"\"\ns = s + \"x\"",
            "var a: [Int] = []\na = a + [1]",
            "var a: Array<Int> = []\na = a + [1]",
            "var a: ContiguousArray<Int> = []\na = a + b",
            "func f(_ x: String) {\n  var s = String()\n  s = s + x\n}",
            "var a = [Int]()\na = a + [1]",
            "var a = [Int](repeating: 0, count: 3)\na = a + b",
        ] {
            assert_eq!(findings(source).0, 1, "{source}");
        }
    }

    #[test]
    fn concatenationReassignment_WithAPropertyThatCopiesOnAppend_ReportsNothing() {
        for source in [
            "final class Log {\n  private var storage = \"\"\n  var text: String {\n    get { storage }\n    set { storage = newValue }\n  }\n  func add(_ line: String) {\n    text = text + line\n  }\n}",
            "final class Feed {\n  var items: [Int] = [] {\n    willSet {\n      print(newValue.count)\n    }\n  }\n  func add(_ more: [Int]) {\n    items = items + more\n  }\n}",
            "final class Feed {\n  var items: [Int] = [] {\n    didSet {\n      print(oldValue.count)\n    }\n  }\n  func add(_ more: [Int]) {\n    self.items = self.items + more\n  }\n}",
            "import SwiftUI\nstruct Editor: View {\n  @State private var text = \"\"\n  var body: some View {\n    Button(\"Add\") {\n      text = text + \"x\"\n    }\n  }\n}",
            "final class Model: ObservableObject {\n  @Published var log = \"\"\n  func add(_ line: String) {\n    log = log + line\n  }\n}",
        ] {
            assert_eq!(findings(source).0, 0, "{source}");
        }
        for source in [
            "final class Feed {\n  var items: [Int] = [] {\n    didSet {\n      print(items.count)\n    }\n  }\n  func add(_ more: [Int]) {\n    items = items + more\n  }\n}",
            "final class Log {\n  @objc var text = \"\"\n  func add(_ line: String) {\n    text = text + line\n  }\n}",
            "final class Log {\n  var text = \"\"\n  func add(_ line: String) {\n    text = text + line\n  }\n}",
        ] {
            assert_eq!(findings(source).0, 1, "{source}");
        }
    }

    #[test]
    fn concatenationReassignment_WithAPropertyTheObjectiveCRuntimeProvides_ReportsNothing() {
        let managed = "import CoreData\nfinal class Note: NSManagedObject {\n  @NSManaged var body: String\n}\n";
        let dynamic = "import Foundation\nfinal class Note: NSObject {\n  @objc dynamic var body: String = \"\"\n}\n";
        let user = "extension Note {\n  func add(_ line: String) {\n    body = body + line\n  }\n}\n";
        for declaration in [managed, dynamic] {
            let together = format!("{declaration}{user}");

            assert_eq!(findings(&together).0, 0, "{declaration}");
            assert_eq!(
                crate::module::settled(ConcatenationReassignment, &[user, declaration])[0].len(),
                0,
                "{declaration}"
            );
        }
        let plain = "import Foundation\nfinal class Note: NSObject {\n  @objc var body: String = \"\"\n}\n";
        assert_eq!(crate::module::settled(ConcatenationReassignment, &[user, plain])[0].len(), 1);
    }

    #[test]
    fn concatenationReassignment_WithAPropertyDeclaredInAnotherFile_ReportsOnlyAPlainStoredOne() {
        let user = "extension Log {\n  func add(_ line: String) {\n    text = text + line\n  }\n}\n";
        for (declaration, expected) in [
            ("final class Log {\n  var text: String = \"\"\n}\n", 1),
            ("final class Log {\n  var text: String = \"\" {\n    didSet { print(text) }\n  }\n}\n", 1),
            (
                "final class Log {\n  private var storage = \"\"\n  var text: String {\n    get { storage }\n    set { storage = newValue }\n  }\n}\n",
                0,
            ),
            ("final class Log {\n  var text: String = \"\" {\n    willSet { print(newValue) }\n  }\n}\n", 0),
            ("final class Log {\n  var text: String = \"\" {\n    didSet { print(oldValue) }\n  }\n}\n", 0),
            ("import SwiftUI\nfinal class Log {\n  @State var text: String = \"\"\n}\n", 0),
            ("final class Log {\n  @Published var text: String = \"\"\n}\n", 0),
        ] {
            let found = crate::module::settled(ConcatenationReassignment, &[user, declaration]);

            assert_eq!(found[0].len(), expected, "{declaration}");
        }
        let inherited = "class Base {\n  var text: String { get { \"\" } set {} }\n}\n";
        let child = "final class Log: Base {\n  func add(_ line: String) {\n    text = text + line\n  }\n}\n";
        assert_eq!(crate::module::settled(ConcatenationReassignment, &[child, inherited])[0].len(), 0);
        let plain = "class Base {\n  var text: String = \"\"\n}\n";
        assert_eq!(crate::module::settled(ConcatenationReassignment, &[child, plain])[0].len(), 1);
    }

    #[test]
    fn concatenationReassignment_WithTheSamePropertyNameOnAnotherType_FollowsTheReceiversType() {
        let declarations = "final class Computed {\n  var text: String { get { \"\" } set {} }\n}\nfinal class Stored {\n  var text: String = \"\"\n}\n";
        let computed = "extension Computed {\n  func add(_ line: String) {\n    text = text + line\n  }\n}\n";
        let stored = "extension Stored {\n  func add(_ line: String) {\n    text = text + line\n  }\n}\n";
        let both = format!("{computed}{stored}");

        assert_eq!(crate::module::settled(ConcatenationReassignment, &[&both, declarations])[0].len(), 1);
        assert_eq!(crate::module::settled(ConcatenationReassignment, &[computed, declarations])[0].len(), 0);
        assert_eq!(crate::module::settled(ConcatenationReassignment, &[stored, declarations])[0].len(), 1);
    }

    #[test]
    fn concatenationReassignment_WithAGenericParameterNamedLikeTheType_ReportsNothing() {
        for source in [
            "func f<String: Joinable>(_ s: inout String, _ x: String) {\n  s = s + x\n}",
            "func f<Data: Joinable>(_ bytes: inout Data, _ more: Data) {\n  bytes = bytes + more\n}",
            "func f<Array: Joinable>(_ rows: inout Array, _ more: Array) {\n  var a: Array = rows\n  a = a + more\n}",
        ] {
            assert_eq!(findings(source).0, 0, "{source}");
        }
        assert_eq!(
            findings(
                "func g<String: Joinable>(_ x: String) {}\nfunc f(_ s: inout String, _ x: String) {\n  s = s + x\n}"
            )
            .0,
            1
        );
    }

    #[test]
    fn concatenationReassignment_WithALocalCollection_ReportsOnlyTheString() {
        assert_eq!(findings("func f(_ m: [Int]) {\n  var a: [Int] = []\n  a = a + m\n}").0, 0);
        assert_eq!(findings("func f(_ m: [Int]) {\n  var a = [Int]()\n  a = a + m\n}").0, 0);
        assert_eq!(findings("func f(_ m: String) {\n  var s = \"\"\n  s = s + m\n}").0, 1);
        assert_eq!(
            findings("final class A {\n  var a: [Int] = []\n  func f(_ m: [Int]) {\n    a = a + m\n  }\n}").0,
            1
        );
    }

    #[test]
    fn concatenationReassignment_WithAGenericInitializer_ReportsTheStoredCollection() {
        for source in [
            "var a = Array<Int>()\na = a + [1]",
            "var a = ContiguousArray<Int>()\na = a + b",
            "final class A {\n  var rows = Array<String>(repeating: \"\", count: 2)\n  func f(_ x: [String]) { rows = rows + x }\n}",
        ] {
            assert_eq!(findings(source).0, 1, "{source}");
        }
        for source in [
            "var a = Set<Int>()\na = a + b",
            "var a = Dictionary<String, Int>()\na = a + b",
            "func f(_ m: [Int]) {\n  var a = Array<Int>()\n  a = a + m\n}",
            "struct Array<T> {}\nvar a = Array<Int>()\na = a + b",
        ] {
            assert_eq!(findings(source).0, 0, "{source}");
        }
    }

    #[test]
    fn concatenationReassignment_WithALocalOrInoutData_Reports() {
        for source in [
            "func f(_ more: Data) {\n  var bytes = Data()\n  bytes = bytes + more\n}",
            "func f(_ more: Data) {\n  var bytes: Data = Data()\n  for _ in 0..<3 { bytes = bytes + more }\n}",
            "func f(_ bytes: inout Data, _ more: Data) {\n  bytes = bytes + more\n}",
        ] {
            assert_eq!(findings(source).0, 1, "{source}");
        }
        for source in [
            "func f(_ more: [Int]) {\n  var rows: [Int] = []\n  rows = rows + more\n}",
            "func f(_ rows: inout [Int], _ more: [Int]) {\n  rows = rows + more\n}",
            "func f(_ rows: inout ContiguousArray<Int>, _ more: [Int]) {\n  rows = rows + more\n}",
            "func f(_ more: ArraySlice<Int>) {\n  var rows: ArraySlice<Int> = []\n  rows = rows + more\n}",
        ] {
            assert_eq!(findings(source).0, 0, "{source}");
        }
    }

    #[test]
    fn concatenationReassignment_WithUnknownOrOtherTypes_ReportsNothing() {
        for source in [
            "var n = 0\nn = n + 1",
            "var d: Double = 0\nd = d + 1",
            "var u = make()\nu = u + x",
            "var s = \"\"\ns = x + s",
            "var s = \"\"\ns = s + a + b",
            "var s = \"\"\ns = s - x",
            "var s: String? = nil\ns = s + x",
            "var m: [String: Int] = [:]\nm = m + x",
            "var m = [String: Int]()\nm = m + x",
            "var a: [Int]? = [Int]()\na = a + x",
            "var s = \"\"\ns = (s + x)",
        ] {
            assert_eq!(findings(source).0, 0, "{source}");
        }
    }

    #[test]
    fn concatenationReassignment_WithShadowedName_UsesTheInnerType() {
        let source = "var s = \"\"\nfunc f() {\n  var s = 0\n  s = s + 1\n}";
        assert_eq!(findings(source).0, 0);
        let source = "var s = 0\nfunc f() {\n  var s = \"\"\n  s = s + \"x\"\n}";
        assert_eq!(findings(source).0, 1);
    }

    #[test]
    fn concatenationReassignment_WithSelfMember_ReportsOnlyTheMember() {
        let member =
            "final class A {\n  var log = \"\"\n  func f(_ other: Int) {\n    self.log = self.log + \"x\"\n  }\n}";
        assert_eq!(findings(member).0, 1);
        let local = "final class A {\n  var log = \"\"\n  func f() {\n    var log = 0\n    self.log = self.log + \"x\"\n    log = log + 1\n  }\n}";
        assert_eq!(findings(local).0, 1);
        let other = "final class A {\n  var log = \"\"\n  func f(_ b: A) {\n    b.log = b.log + \"x\"\n  }\n}";
        assert_eq!(findings(other).0, 1);
    }

    #[test]
    fn concatenationReassignment_WithCustomPlusOrType_ReportsNothing() {
        assert_eq!(findings("func + (a: String, b: Int) -> String { a }\nvar s = \"\"\ns = s + 1").0, 0);
        assert_eq!(findings("struct Array {}\nvar a: Array = Array()\na = a + a").0, 0);
    }

    #[test]
    fn concatenationReassignment_WithNestedClosure_ReportsInsideIt() {
        let source = "var s = \"\"\nlet f = { (x: String) in\n  s = s + x\n}\nitems.forEach { s = s + $0 }";
        assert_eq!(findings(source).0, 2);
    }

    #[test]
    fn concatenationReassignment_WithConditionalCompilationAndText_ReportsOnlyCode() {
        let source = "var s = \"\"\n#if DEBUG\ns = s + \"x\"\n#endif\nlet t = \"s = s + x\"\n// s = s + x\n";
        assert_eq!(findings(source).0, 1);
    }

    #[test]
    fn concatenationReassignment_WithPlainShape_FixesToCompoundAssignment() {
        let source = "var s = \"\"\ns   =   s + \"x\" // tail\n";
        let (count, edits) = findings(source);
        assert_eq!(count, 1);
        assert_eq!(
            crate::engine::apply(source, &edits.iter().collect::<Vec<_>>()),
            "var s = \"\"\ns += \"x\" // tail\n"
        );
    }

    fn reports(source: &str) -> Vec<(String, String)> {
        crate::module::settled(ConcatenationReassignment, &[source])
            .remove(0)
            .iter()
            .map(|finding| (source[finding.start..finding.end].to_string(), finding.message.clone()))
            .collect()
    }

    fn fixed(source: &str) -> String {
        let (_, edits) = findings(source);
        crate::engine::apply(source, &edits.iter().collect::<Vec<_>>())
    }

    #[test]
    fn concatenationReassignment_WithEachForm_ReportsTheStatementWithExactMessage() {
        let source = "final class Log {\n  var text = \"\"\n  var rows: [Int] = []\n  func add(_ line: String, _ more: [Int]) {\n    text = text + line\n    self.rows = self.rows + more\n  }\n}\nvar total = \"\"\nfunc g() {\n  var local: String = \"\"\n  total = total + local\n  local = local + \"x\"\n}\n";
        let found = reports(source);
        assert_eq!(
            found,
            vec![
                (
                    "text = text + line".to_string(),
                    "Append with `+=` instead of reassigning `text`; `a = a + b` copies `a` before storing the result."
                        .to_string()
                ),
                (
                    "self.rows = self.rows + more".to_string(),
                    "Append with `+=` instead of reassigning `self.rows`; `a = a + b` copies `a` before storing the result."
                        .to_string()
                ),
                (
                    "total = total + local".to_string(),
                    "Append with `+=` instead of reassigning `total`; `a = a + b` copies `a` before storing the result."
                        .to_string()
                ),
                (
                    "local = local + \"x\"".to_string(),
                    "Append with `+=` instead of reassigning `local`; `a = a + b` copies `a` before storing the result."
                        .to_string()
                ),
            ]
        );
    }

    #[test]
    fn concatenationReassignment_WithAPropertyHiddenByALocalOfTheSameName_ReportsTheSelfWrite() {
        let source = "final class A {\n  var log = \"\"\n  func f() {\n    var log = 0\n    self.log = self.log + \"x\"\n  }\n}\n";
        let file = SourceFile::parse("A.swift", source.to_string());
        let mut reporter = Reporter::new(ConcatenationReassignment.id(), crate::norm::Severity::Warning);

        ConcatenationReassignment.check(&file, &Options::default(), &mut reporter).unwrap();

        assert_eq!(reporter.findings.len(), 1);
        assert_eq!(&source[reporter.findings[0].start..reporter.findings[0].end], "self.log = self.log + \"x\"");
    }

    #[test]
    fn concatenationReassignment_WithAPropertyOfAnotherTypeHiddenByALocal_ReportsNothing() {
        let source = "final class A {\n  var log = 0\n}\nfinal class B {\n  var log = \"\"\n}\nextension A {\n  func f() {\n    var log = \"\"\n    self.log = self.log + \"x\"\n  }\n}\n";
        assert_eq!(findings(source).0, 0);
    }

    #[test]
    fn concatenationReassignment_WithEveryDeclarationKind_ReportsStoredPropertiesAndLocalStrings() {
        for source in [
            "struct S {\n  var text = \"\"\n  mutating func f(_ x: String) { text = text + x }\n}",
            "actor A {\n  var text = \"\"\n  func f(_ x: String) { text = text + x }\n}",
            "enum E {\n  static var text = \"\"\n  static func f(_ x: String) { text = text + x }\n}",
            "final class A {\n  private(set) var text = \"\"\n  func f(_ x: String) { text = text + x }\n}",
            "final class A {\n  var text = \"\" {\n    didSet { use(text) }\n  }\n  func f(_ x: String) { text = text + x }\n}",
            "final class A {\n  var chunks = [Int]()\n  func f(_ x: [Int]) { chunks = chunks + x }\n}",
            "final class A {\n  var chunks: Array<Int> = []\n  func f(_ x: [Int]) { chunks = chunks + x }\n}",
            "final class A {\n  var chunks: ArraySlice<Int> = []\n  func f(_ x: ArraySlice<Int>) { chunks = chunks + x }\n}",
            "final class A {\n  var payload = Data()\n  func f(_ x: Data) { payload = payload + x }\n}",
            "struct S {\n  var text = \"\"\n}\nextension S {\n  mutating func f(_ x: String) { text = text + x }\n}",
            "final class A {\n  var text = \"\"\n  func f(_ xs: [String]) {\n    xs.forEach { text = text + $0 }\n  }\n}",
            "final class A {\n  var text = \"\"\n  func f(_ x: String) {\n    Task { @MainActor in\n      self.text = self.text + x\n    }\n  }\n}",
            "func f(_ x: String, _ log: inout String) {\n  log = log + x\n}",
            "func f(_ x: String) {\n  var text = String()\n  for _ in 0..<3 { text = text + x }\n}",
            "func f(_ x: String) {\n  var text = String(repeating: \"a\", count: 3)\n  text = text + x\n}",
            "func f(_ x: String) {\n  var text = \"a\\(x)\"\n  text = text + \"\\(x)\"\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  text = text + (x.isEmpty ? \"a\" : \"b\")\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  text = text + x.uppercased()\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  text =\n    text\n    + x\n}",
        ] {
            assert_eq!(findings(source).0, 1, "{source}");
        }
    }

    #[test]
    fn concatenationReassignment_WithLookAlikes_ReportsNothing() {
        for source in [
            "struct A { var text = \"\" }\nstruct B {\n  var text = Text()\n  mutating func f(_ x: Text) { text = text + x }\n}",
            "struct A { var rows: [Int] = [] }\nstruct B {\n  var rows = Matrix()\n  mutating func f(_ x: Matrix) { rows = rows + x }\n}",
            "final class A {\n  var text = \"\"\n  var next: A?\n  func f(_ x: String) { self.next?.text = self.next?.text + x }\n}",
            "final class A {\n  var text = \"\"\n  func f(_ x: String) { self.text = text + x }\n}",
            "final class A {\n  var text = \"\"\n  func f(_ x: String) { text = self.text + x }\n}",
            "final class A {\n  var text: String? = nil\n  func f(_ x: String) { text = text + x }\n}",
            "final class A {\n  var text: String!\n  func f(_ x: String) { text = text + x }\n}",
            "final class A {\n  var rows: [Int]? = nil\n  func f(_ x: [Int]) { rows = rows + x }\n}",
            "final class A {\n  var rows: Set<Int> = []\n  func f(_ x: Set<Int>) { rows = rows + x }\n}",
            "final class A {\n  var rows: [String: Int] = [:]\n  func f(_ x: [String: Int]) { rows = rows + x }\n}",
            "final class A {\n  var text = \"\"\n  func f(_ text: Int) { var text = text; text = text + 1 }\n}",
            "final class A {\n  var text = \"\"\n  func f() { let text = 3; var t = text; t = t + 1 }\n}",
            "func f(_ x: Int?) {\n  var text = \"\"\n  if var text = x { text = text + 1 }\n}",
            "func f(_ x: Int?) {\n  var text = \"\"\n  guard var text = x else { return }\n  text = text + 1\n}",
            "func f(_ x: Int?) {\n  var text = \"\"\n  switch x { case .some(var text): text = text + 1 default: break }\n}",
            "func f() {\n  var text = \"\"\n  let g = { (text: Int) -> Int in\n    var text = text\n    text = text + 1\n    return text\n  }\n}",
            "func f(_ xs: [Int]) {\n  var text = \"\"\n  for text in xs {\n    var t = text\n    t = t + 1\n  }\n}",
            "func f(_ x: Int) {\n  var text = \"\"\n  func inner() {\n    var text = 0\n    text = text + x\n  }\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  text = text + x + x\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  text = x + text\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  text = (text + x)\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  text = text + x ?? \"\"\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  text += x\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  text = text &+ x\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  text = text.appending(x)\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  text == text + x\n}",
            "func f(_ xs: [String]) {\n  var text = \"\"\n  text[0] = text[0] + \"x\"\n}",
            "func f(_ xs: inout [String]) {\n  xs[0] = xs[0] + \"x\"\n}",
            "func f(_ xs: inout [Int], _ ys: [Int]) {\n  xs = xs + ys\n}",
            "func f() {\n  var count = 0\n  count = count + 1\n  var ratio = 0.5\n  ratio = ratio + 0.25\n}",
            "func f() {\n  var parts = [String]()\n  parts = parts + [\"a\"]\n}",
            "func f(_ a: [Int], _ b: [Int]) {\n  var all = a\n  all = all + b\n}",
            "func f(_ x: String) {\n  var text = make()\n  text = text + x\n}",
            "func f(_ x: String) {\n  var text = other.text\n  text = text + x\n}",
            "func f(_ x: String) {\n  let text = \"a\"\n  let note = \"text = text + x\"\n  // text = text + x\n  /* text = text + x */\n  use(note, text)\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  let note = \"\"\"\n  text = text + x\n  \"\"\"\n  use(note)\n}",
            "func f(_ x: String) {\n  var text = \"\"\n  text = \"\\(text + x)\"\n}",
        ] {
            assert_eq!(findings(source).0, 0, "{source}");
        }
    }

    #[test]
    fn concatenationReassignment_WithSwiftConstructs_ReportsOnlyTheMatchingStatement() {
        let conditional = "var text = \"\"\nfunc f(_ x: String) {\n#if os(macOS)\n  text = text + x\n#else\n  text = text + x\n#endif\n}\n";
        assert_eq!(findings(conditional).0, 2);
        let nested = "var text = \"\"\nfunc f(_ x: String) {\n  func inner() {\n    text = text + x\n  }\n  let closure = { text = text + x }\n  defer { text = text + x }\n}\n";
        assert_eq!(findings(nested).0, 3);
        let builder = "final class A {\n  var text = \"\"\n  @ViewBuilder var body: some View {\n    Button(\"a\") { text = text + \"x\" }\n  }\n}\n";
        assert_eq!(findings(builder).0, 1);
        let test_case = "import XCTest\nfinal class T: XCTestCase {\n  var text = \"\"\n  func testA() {\n    text = text + \"x\"\n    XCTAssertEqual(text, \"x\")\n  }\n}\n";
        assert_eq!(findings(test_case).0, 1);
        let generic = "struct Box<T> {\n  var text = \"\"\n  var items: [T] = []\n  mutating func f(_ x: String, _ y: [T]) {\n    text = text + x\n    items = items + y\n  }\n}\n";
        assert_eq!(findings(generic).0, 2);
        let tuple =
            "func f(_ x: String) {\n  var (text, other) = (\"\", \"\")\n  text = text + x\n  other = other + x\n}\n";
        assert_eq!(findings(tuple).0, 2);
        let generic_property =
            "struct Box<T> {\n  var items: T\n  mutating func f(_ y: T) {\n    items = items + y\n  }\n}\n";
        assert_eq!(findings(generic_property).0, 0);
    }

    #[test]
    fn concatenationReassignment_WithUserDefinedTypesOfTheSameName_ReportsNothing() {
        for source in [
            "struct Data { var bytes = 0 }\nvar payload = Data()\nfunc f(_ x: Data) { payload = payload + x }",
            "struct Substring {}\nvar text: Substring = Substring()\nfunc f(_ x: Substring) { text = text + x }",
            "class Array {}\nfinal class A {\n  var rows: Array = Array()\n  func f(_ x: Array) { rows = rows + x }\n}",
            "typealias String = Int\nvar text: String = 0\nfunc f(_ x: String) { text = text + x }",
            "enum Wrapper {\n  struct String {}\n}\nvar text = \"\"\nfunc f(_ x: Int) { text = text + \"x\" }",
            "extension String {\n  static func + (lhs: String, rhs: Int) -> String { lhs }\n}\nvar text = \"\"\nfunc f() { text = text + 1 }",
        ] {
            assert_eq!(findings(source).0, 0, "{source}");
        }
    }

    #[test]
    fn concatenationReassignment_WithAPlusOverloadForTheReceiverType_ReportsNothing() {
        for operator in [
            "func + (lhs: String, rhs: Int) -> String { lhs }",
            "func + (lhs: Swift.String, rhs: Int) -> String { lhs }",
            "func + (lhs: String?, rhs: Int) -> String { \"\" }",
            "func += (lhs: inout String, rhs: Int) {}",
            "extension String {\n  static func + (lhs: Self, rhs: Int) -> Self { lhs }\n}",
            "extension String {\n  static func += (lhs: inout String, rhs: Int) {}\n}",
            "func + <T: RangeReplaceableCollection>(lhs: T, rhs: Int) -> T { lhs }",
            "func + (lhs: some StringProtocol, rhs: Int) -> String { \"\" }",
            "func + (lhs: any StringProtocol, rhs: Int) -> String { \"\" }",
            "extension RangeReplaceableCollection {\n  static func + (lhs: Self, rhs: Int) -> Self { lhs }\n}",
            "protocol Joined {}\nextension Joined {\n  static func + (lhs: Self, rhs: Int) -> Self { lhs }\n}",
        ] {
            let source = format!("{operator}\nvar text = \"\"\nfunc f(_ x: String) {{ text = text + x }}\n");

            assert_eq!(findings(&source).0, 0, "{operator}");
        }
        for operator in [
            "func + (lhs: [Int], rhs: Int) -> [Int] { lhs }",
            "func + (lhs: Array<Int>, rhs: Int) -> [Int] { lhs }",
            "extension Array {\n  static func + (lhs: Self, rhs: Element) -> Self { lhs }\n}",
        ] {
            let source = format!("{operator}\nvar rows: [Int] = []\nfunc f(_ x: [Int]) {{ rows = rows + x }}\n");

            assert_eq!(findings(&source).0, 0, "{operator}");
        }
    }

    #[test]
    fn concatenationReassignment_WithAPlusOverloadForAnotherType_StillReports() {
        for operator in [
            "struct Path {\n  static func + (a: Path, b: Path) -> Path { a }\n}",
            "struct Vec {}\nfunc + (a: Vec, b: Vec) -> Vec { a }",
            "func + (lhs: [Int], rhs: Int) -> [Int] { lhs }",
            "func + (lhs: Int, rhs: String) -> String { rhs }",
            "func + (lhs: CGPoint, rhs: CGPoint) -> CGPoint { lhs }",
            "extension Array {\n  static func + (lhs: Self, rhs: Element) -> Self { lhs }\n}",
            "extension Data {\n  static func += (lhs: inout Data, rhs: Int) {}\n}",
            "func - (lhs: String, rhs: Int) -> String { lhs }",
        ] {
            let source = format!("{operator}\nvar text = \"\"\nfunc f(_ x: String) {{ text = text + x }}\n");

            assert_eq!(findings(&source).0, 1, "{operator}");
        }
    }

    #[test]
    fn concatenationReassignment_WithAPlusOverloadInAnotherFile_FollowsItsOperandType() {
        let caller = "var text = \"\"\nfunc f(_ x: String) {\n  text = text + x\n}\n";
        for (other, expected) in [
            ("func + (lhs: String, rhs: Int) -> String { lhs }\n", 0),
            ("extension String {\n  static func + (lhs: Self, rhs: Int) -> Self { lhs }\n}\n", 0),
            ("func += (lhs: inout String, rhs: Int) {}\n", 0),
            ("func + <T>(lhs: T, rhs: Int) -> T { lhs }\n", 0),
            ("protocol Joined {}\nextension Joined {\n  static func + (lhs: Self, rhs: Int) -> Self { lhs }\n}\n", 0),
            ("struct Path {\n  static func + (a: Path, b: Path) -> Path { a }\n}\n", 1),
            ("func + (lhs: CGPoint, rhs: CGPoint) -> CGPoint { lhs }\n", 1),
            ("extension Array {\n  static func + (lhs: Self, rhs: Element) -> Self { lhs }\n}\n", 1),
        ] {
            let found = crate::module::settled(ConcatenationReassignment, &[caller, other]);

            assert_eq!(found[0].len(), expected, "{other}");
        }
    }

    #[test]
    fn concatenationReassignment_WithAPropertyDeclaredInAnotherFile_Reports() {
        let declaration = "final class Log {\n  var text = \"\"\n  var rows: [Int] = []\n  var count: Int = 0\n}\n";
        let extension = "extension Log {\n  func add(_ x: String) {\n    text = text + x\n    self.rows = self.rows + [1]\n    count = count + 1\n  }\n}\n";

        let found = crate::module::settled(ConcatenationReassignment, &[declaration, extension]);

        assert_eq!(found[1].len(), 2);
    }

    #[test]
    fn concatenationReassignment_WithACallResultDeclaredInAnotherFile_Reports() {
        let declaration = "func make() -> String { \"\" }\nfunc number() -> Int { 0 }\n";
        let caller = "func f() {\n  var s = make()\n  s = s + \"x\"\n  var n = number()\n  n = n + 1\n}\n";

        let found = crate::module::settled(ConcatenationReassignment, &[declaration, caller]);

        assert_eq!(found[1].len(), 1);
    }

    #[test]
    fn concatenationReassignment_WithAChainOfPropertiesAcrossFiles_Reports() {
        let inner = "final class Buffer {\n  var text: String = \"\"\n  var size: Int = 0\n}\n";
        let outer = "final class Owner {\n  var buffer: Buffer = Buffer()\n  func add(_ x: String) {\n    self.buffer.text = self.buffer.text + x\n    self.buffer.size = self.buffer.size + 1\n  }\n}\n";

        let found = crate::module::settled(ConcatenationReassignment, &[inner, outer]);

        assert_eq!(found[1].len(), 1);
    }

    #[test]
    fn concatenationReassignment_WithAClosureParameter_ReportsTheStringAccumulator() {
        let caller = "func f(_ items: [String]) {\n  _ = items.reduce(into: \"\") { result, item in\n    result = result + item\n  }\n  _ = items.reduce(into: 0) { total, item in\n    total = total + 1\n  }\n}\n";

        let found = crate::module::settled(ConcatenationReassignment, &[caller]);

        assert_eq!(found[0].len(), 1);
    }

    #[test]
    fn concatenationReassignment_WithAnInheritedMemberDeclaredInAnotherFile_ReportsTheStoredOnes() {
        let base = "class Base {\n  var text = \"\"\n}\nprotocol Tagged {}\nextension Tagged {\n  var tag: String { get { \"\" } set {} }\n}\nfinal class Other {}\n";
        let users = "final class Child: Base {\n  func add(_ x: String) {\n    text = text + x\n    self.text = self.text + x\n  }\n}\nstruct Item: Tagged {\n  mutating func add(_ x: String) {\n    tag = tag + x\n  }\n}\nextension Other {\n  func add(_ x: String) {\n    text = text + x\n  }\n}\n";

        let found = crate::module::settled(ConcatenationReassignment, &[base, users]);

        assert_eq!(found[1].len(), 2);
    }

    #[test]
    fn concatenationReassignment_WithShorthandClosureParameters_FollowsTheSeed() {
        let source = "func f(_ items: [String]) {\n  _ = items.reduce(into: \"\") { $0 = $0 + $1 }\n  _ = items.reduce(into: 0) { $0 = $0 + 1 }\n  _ = items.reduce(into: [Int]()) { $0 = $0 + [1] }\n}\n";

        let found = crate::module::settled(ConcatenationReassignment, &[source]);

        assert_eq!(found[0].len(), 1);
    }

    #[test]
    fn concatenationReassignment_WithFixes_RewritesOnlyTheOperator() {
        for (source, expected) in [
            ("var s = \"\"\ns = s + \"x\"\n", "var s = \"\"\ns += \"x\"\n"),
            ("var s = \"\"\ns=s+\"x\"\n", "var s = \"\"\ns += \"x\"\n"),
            ("var s = \"\"\ns   =   s   +   \"x\"\n", "var s = \"\"\ns += \"x\"\n"),
            ("var s = \"\"\ns =\n  s +\n  \"x\"\n", "var s = \"\"\ns += \"x\"\n"),
            ("var s = \"\"\ns = s + \"x\" // keep\n", "var s = \"\"\ns += \"x\" // keep\n"),
            ("var s = \"\"\n// before\ns = s + \"x\"\n", "var s = \"\"\n// before\ns += \"x\"\n"),
            ("var s = \"\"\ns = s + f(\n  \"x\",\n  \"y\"\n)\n", "var s = \"\"\ns += f(\n  \"x\",\n  \"y\"\n)\n"),
            ("var s = \"\"\nlet r = { s = s + \"x\" }\n", "var s = \"\"\nlet r = { s += \"x\" }\n"),
            (
                "final class A {\n  var s = \"\"\n  func f() {\n    self.s = self.s + \"x\"\n  }\n}\n",
                "final class A {\n  var s = \"\"\n  func f() {\n    self.s += \"x\"\n  }\n}\n",
            ),
            ("var s = \"\"\ns = s + \"a\\(s)\"\n", "var s = \"\"\ns += \"a\\(s)\"\n"),
            ("var s = \"\"\ns = s + (c ? \"a\" : \"b\")\n", "var s = \"\"\ns += (c ? \"a\" : \"b\")\n"),
            ("var a = [1]\na = a + [2]\n", "var a = [1]\na += [2]\n"),
        ] {
            assert_eq!(fixed(source), expected, "{source}");
            assert_eq!(fixed(expected), expected, "idempotent {expected}");
            assert_eq!(findings(expected).0, 0, "{expected}");
        }
    }

    #[test]
    fn concatenationReassignment_WithAnyCommentInsideTheStatement_KeepsTheCommentAndDropsTheFix() {
        for source in [
            "var s = \"\"\ns = /* a */ s + \"x\"\n",
            "var s = \"\"\ns /* a */ = s + \"x\"\n",
            "var s = \"\"\ns = s /* a */ + \"x\"\n",
            "var s = \"\"\ns = s + /* a */ \"x\"\n",
            "var s = \"\"\ns = s // a\n  + \"x\"\n",
            "var s = \"\"\ns = // a\n  s + \"x\"\n",
        ] {
            let (count, edits) = findings(source);
            assert_eq!(count, 1, "{source}");
            assert!(edits.is_empty(), "{source}");
        }
    }

    #[test]
    fn concatenationReassignment_WithFixedOutput_ComparesEqualToTheWrittenForm() {
        let source = "var s = \"\"\nvar a = [Int]()\ns = s + \"x\"\na = a + [1]\n";
        let (count, edits) = findings(source);
        assert_eq!(count, 2);
        assert_eq!(edits.len(), 2);
        assert_eq!(
            crate::engine::apply(source, &edits.iter().collect::<Vec<_>>()),
            "var s = \"\"\nvar a = [Int]()\ns += \"x\"\na += [1]\n"
        );
    }

    #[test]
    fn concatenationReassignment_WithCommentInsideStatement_ReportsWithoutFix() {
        let source = "var s = \"\"\ns = /* why */ s + x\n";
        let (count, edits) = findings(source);
        assert_eq!(count, 1);
        assert!(edits.is_empty());
    }

    #[test]
    fn concatenationReassignment_WithNamedDidSetParameter_ReportsNothing() {
        for source in [
            "final class Feed {\n  var items: [Int] = [] {\n    didSet(prev) {\n      print(prev.count)\n    }\n  }\n  func add(_ more: [Int]) {\n    items = items + more\n  }\n}",
            "final class Feed {\n  var items: [Int] = [] {\n    didSet(prev) {\n      print(\"changed\")\n    }\n  }\n  func add(_ more: [Int]) {\n    items = items + more\n  }\n}",
            "final class Feed {\n  var items: [Int] = [] {\n    didSet(oldValue) {\n      print(\"changed\")\n    }\n  }\n  func add(_ more: [Int]) {\n    items = items + more\n  }\n}",
            "final class Feed {\n  var items: [Int] = [] {\n    willSet(next) {\n      print(\"will\")\n    }\n  }\n  func add(_ more: [Int]) {\n    items = items + more\n  }\n}",
        ] {
            assert_eq!(findings(source).0, 0, "{source}");
        }

        let user = "extension Feed {\n  func add(_ more: [Int]) {\n    items = items + more\n  }\n}\n";
        for declaration in [
            "final class Feed {\n  var items: [Int] = [] {\n    didSet(prev) { print(prev.count) }\n  }\n}\n",
            "final class Feed {\n  var items: [Int] = [] {\n    didSet(prev) { print(\"changed\") }\n  }\n}\n",
        ] {
            let found = crate::module::settled(ConcatenationReassignment, &[user, declaration]);
            assert_eq!(found[0].len(), 0, "{declaration}");
        }

        for source in [
            "final class Feed {\n  static let oldValue = 1\n  var items: [Int] = [] {\n    didSet { print(Self.oldValue) }\n  }\n  func add(_ more: [Int]) {\n    items = items + more\n  }\n}",
            "let oldValue = \"\"\nfinal class Feed {\n  var text: String = oldValue {\n    didSet { print(text) }\n  }\n  func add(_ line: String) {\n    text = text + line\n  }\n}",
        ] {
            assert_eq!(findings(source).0, 1, "{source}");
        }
    }

    #[test]
    fn concatenationReassignment_WithManyDeclsAndAssignments_StaysFast() {
        use std::fmt::Write;
        let mut source = String::new();
        for i in 0..800 {
            let _ = writeln!(source, "struct S{i} {{ var x = {i} }}");
        }
        source.push_str("func f(_ x: String) {\n  var s = \"\"\n");
        for _ in 0..800 {
            source.push_str("  s = s + x\n");
        }
        source.push_str("}\n");
        let started = std::time::Instant::now();
        assert_eq!(findings(&source).0, 800);
        assert!(started.elapsed() < std::time::Duration::from_secs(3), "took {:?}", started.elapsed());
    }
}
