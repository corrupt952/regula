use super::strings;
use crate::module::Query;
use crate::norm::{Edit, Examples, Norm, OptionSpec, Options, Reporter, StyleExamples, style_examples};
use crate::syntax::TokenKind;
use crate::syntax::{Decl, DeclKind, SourceFile};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Arc, RwLock};

pub(super) const ORDER: &[(&str, &str)] = &[
    ("cases", "Cases"),
    ("typeAliases", "Type aliases"),
    ("nestedTypes", "Nested types"),
    ("staticProperties", "Static properties"),
    ("properties", "Properties"),
    ("initialization", "Initialization"),
    ("body", "Body"),
    ("subviews", "Subviews"),
    ("tests", "Tests"),
    ("publicMethods", "Public methods"),
    ("privateMethods", "Private methods"),
];

const VISIBILITY: &[(&str, &str)] = &[
    ("beforeMarks", "Cases"),
    ("instanceLifecycle", "Lifecycle"),
    ("open", "Open"),
    ("public", "Public"),
    ("package", "Package"),
    ("internal", "Internal"),
    ("fileprivate", "Fileprivate"),
    ("private", "Private"),
];

const KINDS: &[(&str, &str, &str, &str)] = &[
    ("case", "case", "cases", "Cases"),
    ("type_alias", "type alias", "type aliases", "Type aliases"),
    ("associated_type", "associated type", "associated types", "Associated types"),
    ("subtype", "nested type", "nested types", "Nested types"),
    ("type_property", "type property", "type properties", "Type properties"),
    ("instance_property", "property", "properties", "Properties"),
    ("ib_inspectable", "`@IBInspectable` property", "`@IBInspectable` properties", "IBInspectables"),
    ("ib_outlet", "`@IBOutlet`", "`@IBOutlet`s", "IBOutlets"),
    ("initializer", "initializer", "initializers", "Initialization"),
    ("type_method", "type method", "type methods", "Type methods"),
    ("view_life_cycle_method", "view lifecycle method", "view lifecycle methods", "View lifecycle"),
    ("ib_action", "`@IBAction`", "`@IBAction`s", "IBActions"),
    ("ib_segue_action", "`@IBSegueAction`", "`@IBSegueAction`s", "IBSegueActions"),
    ("other_method", "method", "methods", "Methods"),
    ("subscript", "subscript", "subscripts", "Subscripts"),
    ("deinitializer", "deinitializer", "deinitializers", "Deinitialization"),
];

const KIND_ORDER: &[&str] = &[
    "case",
    "type_alias,associated_type",
    "subtype",
    "type_property",
    "instance_property",
    "ib_inspectable",
    "ib_outlet",
    "initializer",
    "type_method",
    "view_life_cycle_method",
    "ib_action,ib_segue_action",
    "other_method",
    "subscript",
    "deinitializer",
];

const VIEW_LIFE_CYCLE_METHODS: &[&str] = &[
    "loadView",
    "loadViewIfNeeded",
    "viewIsAppearing",
    "viewDidLoad",
    "viewWillAppear",
    "viewWillLayoutSubviews",
    "viewDidLayoutSubviews",
    "viewDidAppear",
    "viewWillDisappear",
    "viewDidDisappear",
    "willMove",
];

fn kind_of(decl: &Decl) -> Option<&'static str> {
    let name = match decl.kind {
        DeclKind::Case => "case",
        DeclKind::Typealias => "type_alias",
        DeclKind::AssociatedType => "associated_type",
        DeclKind::Class | DeclKind::Struct | DeclKind::Enum | DeclKind::Actor | DeclKind::Protocol => "subtype",
        DeclKind::Var | DeclKind::Let if decl.is_static() => "type_property",
        DeclKind::Var | DeclKind::Let if decl.has_attribute("@IBOutlet") => "ib_outlet",
        DeclKind::Var | DeclKind::Let if decl.has_attribute("@IBInspectable") => "ib_inspectable",
        DeclKind::Var | DeclKind::Let => "instance_property",
        DeclKind::Func if decl.is_static() => "type_method",
        DeclKind::Func if decl.name.as_deref().is_some_and(|name| VIEW_LIFE_CYCLE_METHODS.contains(&name)) => {
            "view_life_cycle_method"
        }
        DeclKind::Func if decl.has_attribute("@IBAction") => "ib_action",
        DeclKind::Func if decl.has_attribute("@IBSegueAction") => "ib_segue_action",
        DeclKind::Func => "other_method",
        DeclKind::Init => "initializer",
        DeclKind::Deinit => "deinitializer",
        DeclKind::Subscript => "subscript",
        DeclKind::Import | DeclKind::Extension | DeclKind::Macro => return None,
    };
    Some(name)
}

fn kind_names(name: &str) -> (&'static str, &'static str, &'static str) {
    KINDS
        .iter()
        .find(|(known, ..)| *known == name)
        .map_or(("member", "members", "Members"), |(_, one, many, mark)| (*one, *many, *mark))
}

struct Plan {
    layout: Layout,
    types: Vec<String>,
}

enum Layout {
    Kinds { groups: Vec<Vec<String>>, sections: Vec<&'static str> },
    Sections { by_visibility: bool, order: Vec<String>, sections: Vec<&'static str> },
}

type CachedPlan = (BTreeMap<String, toml::Value>, Arc<Plan>);

static PLAN: RwLock<Option<CachedPlan>> = RwLock::new(None);

const STYLES: &[&str] = &["kinds", "sections", "visibility"];
const KIND_TYPES: &[&str] = &["class", "struct", "enum", "actor", "extension", "protocol"];

fn plan(options: &Options) -> Result<Arc<Plan>, String> {
    #[cfg(test)]
    let cacheable = options.read.is_none();
    #[cfg(not(test))]
    let cacheable = true;
    if cacheable
        && let Ok(cached) = PLAN.read()
        && let Some((values, plan)) = cached.as_ref()
        && *values == options.values
    {
        return Ok(Arc::clone(plan));
    }
    let plan = Arc::new(read_plan(options)?);
    if cacheable && let Ok(mut cached) = PLAN.write() {
        *cached = Some((options.values.clone(), Arc::clone(&plan)));
    }
    Ok(plan)
}

fn read_plan(options: &Options) -> Result<Plan, String> {
    let owned = |names: Vec<&str>| names.into_iter().map(str::to_string).collect::<Vec<String>>();
    let style = options.style("enforced_style", "supported_styles", STYLES);
    if style == "kinds" {
        let order = options.strings("order", KIND_ORDER);
        let groups: Vec<Vec<String>> = order
            .iter()
            .map(|group| group.split(',').map(str::trim).filter(|name| !name.is_empty()).map(str::to_string).collect())
            .collect();
        for name in groups.iter().flatten() {
            if !KINDS.iter().any(|(known, ..)| known == name) {
                return Err(format!("member-order: unknown type content {name:?}"));
            }
        }
        let sections = groups.iter().map(|group| group.first().map_or("Members", |name| kind_names(name).2)).collect();
        let types = options.strings("types", KIND_TYPES);
        return Ok(Plan { layout: Layout::Kinds { groups, sections }, types: owned(types) });
    }
    let by_visibility = style == "visibility";
    let order = options.strings("order", &ORDER.iter().map(|(name, _)| *name).collect::<Vec<_>>());
    for name in &order {
        if !ORDER.iter().any(|(known, _)| known == name) {
            return Err(format!("member-order: unknown category {name:?}"));
        }
    }
    let sections = if by_visibility {
        VISIBILITY.iter().flat_map(|(_, label)| order.iter().map(move |_| *label)).collect()
    } else {
        order.iter().map(|name| label_of(name)).collect()
    };
    let types = options.strings("types", &["class", "struct", "enum", "actor"]);
    Ok(Plan { layout: Layout::Sections { by_visibility, order: owned(order), sections }, types: owned(types) })
}

fn check_kinds(
    file: &SourceFile,
    types: &[String],
    groups: &[Vec<String>],
    sections: &[&str],
    reporter: &mut Reporter,
) {
    for decl in &file.decls {
        if !(decl.kind.is_type() || decl.kind == DeclKind::Extension)
            || !types.iter().any(|kind| kind == decl.kind.keyword())
        {
            continue;
        }
        let Some(body) = decl.body else { continue };
        let mut members = Vec::new();
        for &child in &decl.children {
            let member = &file.decls[child];
            let Some(content) = kind_of(member) else { continue };
            let Some(rank) = groups.iter().position(|group| group.iter().any(|name| name == content)) else {
                continue;
            };
            members.push((member, content, rank));
        }
        let mut last: Option<usize> = None;
        let mut misplaced = Vec::new();
        for (rank, group) in groups.iter().enumerate() {
            let mut pending = Vec::new();
            let start = last.map_or(0, |index| index + 1);
            for (index, &(_, _, member_rank)) in members.iter().enumerate().skip(start) {
                if member_rank == rank {
                    last = Some(index);
                } else {
                    pending.push(index);
                }
            }
            if let Some(last) = last {
                misplaced
                    .extend(pending.into_iter().filter(|&index| index < last).map(|index| (index, group[0].as_str())));
            }
        }
        misplaced.sort_unstable();
        let mut fix = if file.has_errors() || misplaced.is_empty() || members.len() != decl.children.len() {
            Vec::new()
        } else {
            let ranks: Vec<usize> = members.iter().map(|&(_, _, rank)| rank).collect();
            rewrite(file, decl, body, sections, &ranks).unwrap_or_default()
        };
        for (index, expected) in misplaced {
            let (member, content, _) = members[index];
            let keyword = &file.tokens[member.keyword];
            let label = member.name.clone().unwrap_or_else(|| member.kind.keyword().to_string());
            let message = format!("Move `{label}` ({}) below the {}.", kind_names(content).0, kind_names(expected).1);
            reporter.report_with_fix(keyword.start(), keyword.end(), message, std::mem::take(&mut fix));
        }
    }
}

fn visibility(decl: &Decl) -> usize {
    let name = match decl.kind {
        DeclKind::Case => "beforeMarks",
        DeclKind::Init | DeclKind::Deinit => "instanceLifecycle",
        _ => ["open", "public", "package", "fileprivate", "private"]
            .into_iter()
            .find(|access| decl.modifiers.iter().any(|modifier| modifier == access))
            .unwrap_or("internal"),
    };
    VISIBILITY.iter().position(|(known, _)| *known == name).unwrap_or_default()
}

pub(super) struct MemberOrder;

impl Norm for MemberOrder {
    norm_meta! {
        id: "member-order",
        group: Style,
        on_by_default: false,
        description: "Order a type's members by kind (case, type alias, subtype, type property, instance property, IBInspectable, IBOutlet, initializer, type method, view lifecycle method, IBAction, other method, subscript, deinitializer); `enforced_style = \"sections\"` orders by named sections instead (cases, type aliases, nested types, static properties, properties, initialization, body, subviews, tests, public methods, private methods), and `\"visibility\"` by access level first (cases, lifecycle, open, public, package, internal, fileprivate, private) and by those sections within each (options: enforced_style, order, types)",
        autocorrect: Unsafe,
        options: &[
            OptionSpec::style("enforced_style", "supported_styles", STYLES),
            OptionSpec::strings("order", KIND_ORDER),
            OptionSpec::strings("types", KIND_TYPES),
        ],
    }
    fn validate_options(&self, options: &Options) -> Result<(), String> {
        read_plan(options).map(|_| ())
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let plan = plan(options)?;
        let types = &plan.types;
        let (by_visibility, order, sections) = match &plan.layout {
            Layout::Kinds { groups, sections } => {
                check_kinds(file, types, groups, sections, reporter);
                return Ok(());
            }
            Layout::Sections { by_visibility, order, sections } => (*by_visibility, order, sections),
        };
        for (owner, decl) in file.decls.iter().enumerate() {
            if !decl.kind.is_type() || !types.iter().any(|kind| kind == decl.kind.keyword()) {
                continue;
            }
            let Some(body) = decl.body else { continue };
            let differs = |flip_view: bool| {
                decl.children.iter().any(|&child| {
                    let member = &file.decls[child];
                    [true, false].iter().any(|&other| {
                        if flip_view {
                            category(member, true, other) != category(member, false, other)
                        } else {
                            category(member, other, true) != category(member, other, false)
                        }
                    })
                })
            };
            let (reads_view, reads_builder) = (differs(true), differs(false));
            for (view, builder) in [(true, true), (true, false), (false, true), (false, false)] {
                if (view && !reads_view) || (builder && !reads_builder) {
                    continue;
                }
                let mut ranks = Vec::new();
                let mut placeable = true;
                for &child in &decl.children {
                    let member = &file.decls[child];
                    match category(member, view, builder).and_then(|name| order.iter().position(|known| known == name))
                    {
                        Some(rank) if by_visibility => ranks.push(visibility(member) * order.len() + rank),
                        Some(rank) => ranks.push(rank),
                        None => placeable = false,
                    }
                }
                if !placeable {
                    continue;
                }
                let mut highest = 0;
                let mut misplaced = None;
                for (position, &rank) in ranks.iter().enumerate() {
                    if rank < highest {
                        misplaced = Some(position);
                        break;
                    }
                    highest = rank;
                }
                let Some(position) = misplaced else { continue };
                let member = &file.decls[decl.children[position]];
                let keyword = &file.tokens[member.keyword];
                let label = member.name.clone().unwrap_or_else(|| member.kind.keyword().to_string());
                let (moved, above) = (ranks[position], highest);
                let message = if by_visibility && moved / order.len() != above / order.len() {
                    format!(
                        "Move `{label}` ({}) above the {} section.",
                        VISIBILITY[moved / order.len()].1.to_lowercase(),
                        VISIBILITY[above / order.len()].1.to_lowercase()
                    )
                } else {
                    format!(
                        "Move `{label}` ({}) above the {} section.",
                        label_of(&order[moved % order.len()]).to_lowercase(),
                        label_of(&order[above % order.len()]).to_lowercase()
                    )
                };
                let fix = if file.has_errors() {
                    Vec::new()
                } else {
                    rewrite(file, decl, body, sections, &ranks).unwrap_or_default()
                };
                reporter.report_with_fix(keyword.start(), keyword.end(), message, fix);
                if reads_view {
                    let owner_name = super::qualified_name(file, owner);
                    let conforms = BODY_PROTOCOLS
                        .iter()
                        .map(|protocol| Query::Conforms(owner_name.clone(), (*protocol).to_string()))
                        .reduce(|first, second| Query::Either(Box::new(first), Box::new(second)))
                        .expect("BODY_PROTOCOLS is non-empty");
                    reporter.unless(if view { Query::Not(Box::new(conforms)) } else { conforms });
                }
                if reads_builder {
                    let declared = Query::DeclaresType("ViewBuilder".to_string());
                    reporter.unless(if builder { declared } else { Query::Not(Box::new(declared)) });
                }
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: strings(&[
                "struct S {\n  static let shared = S()\n  let a: Int\n  init(a: Int) { self.a = a }\n  func run() {}\n  private func helper() {}\n}",
                "enum E {\n  case a\n  case b\n  var label: String { \"\" }\n}",
            ]),
            invalid: strings(&[
                "struct S {\n  func run() {}\n  static func make() -> S { S() }\n}",
                "struct S {\n  func run() {}\n  let a = 1\n}",
                "class S {\n  deinit {}\n  subscript(i: Int) -> Int { i }\n}",
            ]),
            fixed: vec![
                (
                    "struct S {\n  func run() {}\n  let a: Int\n  static let shared = S(a: 1)\n  let b: Int\n}\n"
                        .to_string(),
                    "struct S {\n  static let shared = S(a: 1)\n\n  let a: Int\n\n  let b: Int\n\n  func run() {}\n}\n"
                        .to_string(),
                ),
                (
                    concat!(
                        "struct Token: Codable {\n",
                        "\n",
                        "  // MARK: - Properties\n",
                        "\n",
                        "  let value: String\n",
                        "\n",
                        "  // MARK: - Initialization\n",
                        "\n",
                        "  init(value: String) { self.value = value }\n",
                        "\n",
                        "  // MARK: - CodingKeys\n",
                        "\n",
                        "  enum CodingKeys: String, CodingKey {\n",
                        "    case value = \"v\"\n",
                        "  }\n",
                        "}\n"
                    )
                    .to_string(),
                    concat!(
                        "struct Token: Codable {\n",
                        "\n",
                        "  // MARK: - CodingKeys\n",
                        "\n",
                        "  enum CodingKeys: String, CodingKey {\n",
                        "    case value = \"v\"\n",
                        "  }\n",
                        "\n",
                        "  // MARK: - Properties\n",
                        "\n",
                        "  let value: String\n",
                        "\n",
                        "  // MARK: - Initialization\n",
                        "\n",
                        "  init(value: String) { self.value = value }\n",
                        "}\n"
                    )
                    .to_string(),
                ),
            ],
            path: None,
        }
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        vec![
            style_examples(
                "enforced_style",
                "sections",
                strings(&[
                    "struct S {\n  static let shared = S()\n  let a: Int\n  init(a: Int) { self.a = a }\n  func run() {}\n  private func helper() {}\n}",
                    "struct T {\n  let a = 1\n  @Test\n  func run() {}\n  private func helper() {}\n}",
                ]),
                strings(&[
                    "struct S {\n  private func helper() {}\n  func run() {}\n}",
                    "struct S {\n  func run() {}\n  static func make() -> S { S() }\n  let a = 1\n}",
                ]),
            ),
            style_examples(
                "enforced_style",
                "visibility",
                strings(&[
                    "struct S {\n  init() {}\n  let a = 1\n  func run() {}\n  private let b = 2\n  private func helper() {}\n}",
                    "enum E {\n  case a\n  init() { self = .a }\n  public var label: String { \"\" }\n}",
                ]),
                strings(&[
                    "struct S {\n  private let b = 2\n  let a = 1\n}",
                    "struct S {\n  func run() {}\n  init() {}\n}",
                ]),
            ),
        ]
    }
}

const BODY_PROTOCOLS: &[&str] = &["View", "App", "Scene", "Commands", "Widget", "WidgetBundle"];

fn label_of(name: &str) -> &'static str {
    ORDER.iter().find(|(known, _)| *known == name).map_or("other", |(_, label)| label)
}

fn category(decl: &Decl, view: bool, builder: bool) -> Option<&'static str> {
    let name = match decl.kind {
        DeclKind::Case => "cases",
        DeclKind::Class | DeclKind::Struct | DeclKind::Enum | DeclKind::Actor | DeclKind::Protocol => "nestedTypes",
        DeclKind::Typealias | DeclKind::AssociatedType => "typeAliases",
        DeclKind::Var | DeclKind::Let => {
            if decl.is_static() {
                "staticProperties"
            } else if view && decl.computed && decl.name.as_deref() == Some("body") {
                "body"
            } else if decl.computed
                && ((builder && decl.has_attribute("@ViewBuilder"))
                    || (view
                        && decl.type_annotation.as_deref().is_some_and(|t| {
                            let mut words = t.split_whitespace();
                            words.next() == Some("some")
                                && matches!(words.next(), Some("View" | "SwiftUI.View"))
                                && words.next().is_none()
                        })))
            {
                "subviews"
            } else {
                "properties"
            }
        }
        DeclKind::Init | DeclKind::Deinit => "initialization",
        DeclKind::Func => {
            if builder && decl.has_attribute("@ViewBuilder") {
                "subviews"
            } else if decl.has_attribute("@Test") {
                "tests"
            } else if decl.is_private() {
                "privateMethods"
            } else {
                "publicMethods"
            }
        }
        DeclKind::Subscript => {
            if decl.is_private() {
                "privateMethods"
            } else {
                "publicMethods"
            }
        }
        DeclKind::Import | DeclKind::Extension | DeclKind::Macro => return None,
    };
    Some(name)
}

struct Unit {
    start: usize,
    end: usize,
    rank: usize,
    follows_previous: bool,
    has_own_mark: bool,
}

fn rewrite(
    file: &SourceFile,
    decl: &Decl,
    (open, close): (usize, usize),
    section_names: &[&str],
    ranks: &[usize],
) -> Option<Vec<Edit>> {
    let text = &file.text;
    let members: Vec<&Decl> = decl.children.iter().map(|&child| &file.decls[child]).collect();
    let ordered = members.windows(2).all(|pair| pair[0].first <= pair[0].last && pair[0].last < pair[1].first);
    let mut cursor = 0;
    let mut member_at = |index: usize| -> (bool, Option<usize>) {
        if !ordered {
            let inside = members.iter().any(|member| index >= member.first && index <= member.last);
            return (inside, members.iter().position(|member| member.first == index));
        }
        while cursor < members.len() && members[cursor].last < index {
            cursor += 1;
        }
        let inside = cursor < members.len() && members[cursor].first <= index;
        (inside, (inside && members[cursor].first == index).then_some(cursor))
    };
    let open_line_end = file.line_end(file.tokens[open].end());
    let close_line_start = file.line_start(file.tokens[close].start());
    if !text[close_line_start..file.tokens[close].start()].trim().is_empty() {
        return None;
    }
    let mut had_marks = false;
    let mut pending_comment: Option<usize> = None;
    let mut leading: Vec<Option<usize>> = vec![None; members.len()];
    for (index, token) in file.tokens.iter().enumerate().take(close).skip(open + 1) {
        let (inside, starting) = member_at(index);
        if inside {
            if let Some(position) = starting {
                leading[position] = pending_comment.take();
            }
            continue;
        }
        if token.start() < open_line_end {
            return None;
        }
        if token.kind == TokenKind::Pound {
            return None;
        }
        if !token.is_comment() {
            return None;
        }
        let comment = token.text(text).trim_end();
        #[expect(clippy::disallowed_methods, reason = "`// MARK:` is the section comment Xcode defines")]
        if let Some(rest) = comment.strip_prefix("// MARK:") {
            let name = rest.trim_start().trim_start_matches('-').trim();
            if section_names.contains(&name) {
                had_marks = true;
                pending_comment = None;
                continue;
            }
        }
        if !token.first_on_line {
            continue;
        }
        if pending_comment.is_none() {
            pending_comment = Some(index);
        }
    }
    if pending_comment.is_some() {
        return None;
    }
    let mut units = Vec::new();
    let mut previous_end: Option<usize> = None;
    for (position, member) in members.iter().enumerate() {
        let first = leading[position].unwrap_or(member.first);
        if !file.tokens[first].first_on_line {
            return None;
        }
        let start = file.line_start(file.tokens[first].start());
        let end = file.line_end(file.tokens[member.last].end());
        if let Some(next) = members.get(position + 1) {
            let next_first = leading[position + 1].unwrap_or(next.first);
            if file.tokens[next_first].start() < end {
                return None;
            }
        }
        #[expect(clippy::disallowed_methods, reason = "`// MARK:` is the section comment Xcode defines")]
        let has_own_mark = leading[position].is_some_and(|comment| file.token_text(comment).starts_with("// MARK:"));
        units.push(Unit {
            start,
            end,
            rank: ranks[position],
            follows_previous: previous_end == Some(start),
            has_own_mark,
        });
        previous_end = Some(end);
    }
    let first_content = units.first()?.start;
    let indent: String = text[first_content..].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
    let lead_blank =
        text[open_line_end..file.line_end(open_line_end)].trim().is_empty() && open_line_end < first_content;
    let last_end = units.iter().map(|unit| unit.end).max()?;
    if !text[last_end..close_line_start].trim().is_empty() {
        return None;
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "keeps the blank line before the closing brace in the rewritten text"
    )]
    let trailing_blank = text[last_end..close_line_start].contains('\n');
    let mut out = String::new();
    if lead_blank {
        out.push('\n');
    }
    let mut first_group = true;
    let mut marked = None;
    for (rank, &name) in section_names.iter().enumerate() {
        let group: Vec<(usize, &Unit)> = units.iter().enumerate().filter(|(_, unit)| unit.rank == rank).collect();
        if group.is_empty() {
            continue;
        }
        if !first_group {
            out.push('\n');
        }
        first_group = false;
        if had_marks && !group[0].1.has_own_mark && marked != Some(name) {
            let _ = writeln!(out, "{indent}// MARK: - {name}\n");
        }
        marked = Some(name);
        let mut previous: Option<usize> = None;
        for (position, unit) in group {
            if let Some(before) = previous
                && !(before + 1 == position && unit.follows_previous)
            {
                out.push('\n');
            }
            out.push_str(&text[unit.start..unit.end]);
            previous = Some(position);
        }
    }
    if trailing_blank {
        out.push('\n');
    }
    Some(vec![Edit { start: open_line_end, end: close_line_start, text: out }])
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;
    use crate::norm::Severity;

    #[test]
    fn memberOrder_WithABodyInATypeThatIsNotAView_ReadsItAsAProperty() {
        let mut options = Options::default();
        options.values.insert("enforced_style".to_string(), toml::Value::String("sections".to_string()));
        let found = |sources: &[&str]| crate::module::settled_with(MemberOrder, sources, Vec::new(), &options)[0].len();
        let owner = |inherits: &str| format!("struct S{inherits} {{\n  var body: Int {{ 1 }}\n  var count = 0\n}}\n");
        let view = "protocol View {}\n";
        let other = "protocol Other {}\n";

        assert_eq!(found(&[&owner(": View"), view]), 1);
        assert_eq!(found(&[&owner(": Other"), other]), 0);
    }

    #[test]
    fn memberOrder_WithAViewBuilderTheRunDeclares_ReadsItAsAnOrdinaryAttribute() {
        let mut options = Options::default();
        options.values.insert("enforced_style".to_string(), toml::Value::String("sections".to_string()));
        let found = |sources: &[&str]| crate::module::settled_with(MemberOrder, sources, Vec::new(), &options)[0].len();
        let owner = "struct S {\n  func run() {}\n  @ViewBuilder func part() -> Int { 1 }\n}\n";
        let own = "@resultBuilder struct ViewBuilder {}\n";

        assert_eq!(found(&[owner]), 1);
        assert_eq!(found(&[owner, own]), 0);
    }

    fn fixed(style: &str, source: &str) -> (String, String) {
        let mut options = Options::default();
        options.values.insert("enforced_style".to_string(), toml::Value::String(style.to_string()));
        let file = SourceFile::parse("App/S.swift", source.to_string());
        let mut reporter = Reporter::new("member-order", Severity::Warning);
        MemberOrder.check(&file, &options, &mut reporter).unwrap();
        let finding = &reporter.findings[0];
        let edit = &finding.fix[0];
        (finding.message.clone(), format!("{}{}{}", &source[..edit.start], edit.text, &source[edit.end..]))
    }

    #[test]
    fn memberOrder_WithSectionsStyle_MovesPrivateMethodsBelowTests() {
        let source = concat!(
            "struct ClosedPanePositionTests {\n",
            "\n",
            "  // MARK: - Properties\n",
            "\n",
            "  private let a = UUID()\n",
            "\n",
            "  private func makeTab() -> Int {\n",
            "    1\n",
            "  }\n",
            "\n",
            "  // MARK: - Tests\n",
            "\n",
            "  @Test\n",
            "  func init_ForAPane_HasNoAnchor() {}\n",
            "}\n"
        );

        let (message, text) = fixed("sections", source);

        assert_eq!(message, "Move `init_ForAPane_HasNoAnchor` (tests) above the private methods section.");
        assert_eq!(
            text,
            concat!(
                "struct ClosedPanePositionTests {\n",
                "\n",
                "  // MARK: - Properties\n",
                "\n",
                "  private let a = UUID()\n",
                "\n",
                "  // MARK: - Tests\n",
                "\n",
                "  @Test\n",
                "  func init_ForAPane_HasNoAnchor() {}\n",
                "\n",
                "  // MARK: - Private methods\n",
                "\n",
                "  private func makeTab() -> Int {\n",
                "    1\n",
                "  }\n",
                "}\n"
            )
        );
    }

    #[test]
    fn memberOrder_WithKindsStyle_ReportsEveryMemberAmongALaterGroup() {
        let mut options = Options::default();
        options.values.insert("enforced_style".to_string(), toml::Value::String("kinds".to_string()));
        let source = "class C {\n  func a() {}\n  static func b() {}\n  func c() {}\n  static func d() {}\n}\n";
        let file = SourceFile::parse("App/C.swift", source.to_string());
        let mut reporter = Reporter::new("member-order", Severity::Warning);

        MemberOrder.check(&file, &options, &mut reporter).unwrap();

        let messages: Vec<&str> = reporter.findings.iter().map(|finding| finding.message.as_str()).collect();
        assert_eq!(
            messages,
            ["Move `a` (method) below the type methods.", "Move `c` (method) below the type methods."]
        );
    }

    #[test]
    fn memberOrder_WithVisibilityStyle_GroupsByAccessThenKind() {
        let mut options = Options::default();
        options.values.insert("enforced_style".to_string(), toml::Value::String("visibility".to_string()));
        let source = concat!(
            "struct S {\n",
            "  // MARK: - Private\n",
            "  private func helper() {}\n",
            "  private let b = 2\n",
            "  // MARK: - Internal\n",
            "  func run() {}\n",
            "  let a = 1\n",
            "  init() {}\n",
            "}\n"
        );
        let file = SourceFile::parse("App/S.swift", source.to_string());
        let mut reporter = Reporter::new("member-order", Severity::Warning);

        MemberOrder.check(&file, &options, &mut reporter).unwrap();

        let finding = &reporter.findings[0];
        assert_eq!(finding.message, "Move `b` (properties) above the private methods section.");
        let edit = &finding.fix[0];
        let fixed = format!("{}{}{}", &source[..edit.start], edit.text, &source[edit.end..]);
        assert_eq!(
            fixed,
            concat!(
                "struct S {\n",
                "  // MARK: - Lifecycle\n\n",
                "  init() {}\n",
                "\n",
                "  // MARK: - Internal\n\n",
                "  let a = 1\n",
                "\n",
                "  func run() {}\n",
                "\n",
                "  // MARK: - Private\n\n",
                "  private let b = 2\n",
                "\n",
                "  private func helper() {}\n",
                "}\n"
            )
        );
    }

    #[test]
    fn memberOrder_TreatsBodyAsBodySectionForSwiftUiAppAndSceneTypes() {
        let mut options = Options::default();
        options.values.insert("enforced_style".to_string(), toml::Value::String("sections".to_string()));
        for protocol in ["View", "App", "Scene", "Commands", "Widget", "WidgetBundle"] {
            let valid = format!(
                "struct MyType: {protocol} {{\n  init() {{}}\n  var body: some {protocol} {{ fatalError() }}\n}}\n"
            );
            let settled = crate::module::settled_with(MemberOrder, &[&valid], Vec::new(), &options);
            assert!(settled[0].is_empty(), "{protocol}: {:?}", settled[0]);

            let invalid = format!(
                "struct MyType: {protocol} {{\n  var body: some {protocol} {{ fatalError() }}\n  init() {{}}\n}}\n"
            );
            let settled = crate::module::settled_with(MemberOrder, &[&invalid], Vec::new(), &options);
            assert_eq!(settled[0].len(), 1, "{protocol}");
            assert_eq!(settled[0][0].message, "Move `init` (initialization) above the body section.");
        }

        let plain = "struct Plain {\n  init() {}\n  var body: String { \"\" }\n}\n";
        let settled = crate::module::settled_with(MemberOrder, &[plain], Vec::new(), &options);
        assert_eq!(settled[0].len(), 1);
        assert_eq!(settled[0][0].message, "Move `body` (properties) above the initialization section.");
    }

    #[test]
    fn memberOrder_WithNestedAppOrSceneAndCrossFileExtension_TreatsBodyAsBodySection() {
        let mut options = Options::default();
        options.values.insert("enforced_style".to_string(), toml::Value::String("sections".to_string()));

        let nested_valid =
            "struct Outer {\n  struct Inner: App {\n    init() {}\n    var body: some Scene { fatalError() }\n  }\n}\n";
        assert!(crate::module::settled_with(MemberOrder, &[nested_valid], Vec::new(), &options)[0].is_empty());

        let nested_invalid =
            "struct Outer {\n  struct Inner: App {\n    var body: some Scene { fatalError() }\n    init() {}\n  }\n}\n";
        let nested_findings = crate::module::settled_with(MemberOrder, &[nested_invalid], Vec::new(), &options);
        assert_eq!(nested_findings[0].len(), 1);
        assert_eq!(nested_findings[0][0].message, "Move `init` (initialization) above the body section.");

        let ext = "extension MyApp: App {}\n";
        let valid_app = "struct MyApp {\n  init() {}\n  var body: some Scene { fatalError() }\n}\n";
        assert!(crate::module::settled_with(MemberOrder, &[valid_app, ext], Vec::new(), &options)[0].is_empty());

        let invalid_app = "struct MyApp {\n  var body: some Scene { fatalError() }\n  init() {}\n}\n";
        let ext_findings = crate::module::settled_with(MemberOrder, &[invalid_app, ext], Vec::new(), &options);
        assert_eq!(ext_findings[0].len(), 1);
        assert_eq!(ext_findings[0][0].message, "Move `init` (initialization) above the body section.");
    }
}
