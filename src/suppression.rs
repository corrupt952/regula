use crate::engine::Configured;
use crate::norm::{Edit, Finding};
use crate::obsolete::{self, Lookup};
use crate::syntax::SourceFile;
use crate::syntax::TokenKind;

pub(crate) const REDUNDANT: &str = "redundant-suppression";
pub(crate) const REDUNDANT_ENABLE: &str = "redundant-enable";
pub(crate) const MISSING_ENABLE: &str = "missing-enable";
pub(crate) const UNKNOWN: &str = "unknown-norm-in-suppression";
pub(crate) const REASON: &str = "suppression-reason";
pub(crate) const HYGIENE: [&str; 5] = [REDUNDANT, REDUNDANT_ENABLE, MISSING_ENABLE, UNKNOWN, REASON];

const PREFIX: &str = "// regula:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Line,
    NextLine,
    Disable,
    Enable,
}

#[derive(Debug)]
struct Name {
    text: String,
    start: usize,
    end: usize,
}

#[derive(Debug)]
struct Directive {
    start: usize,
    end: usize,
    removal: Edit,
    kind: Kind,
    line: usize,
    word: String,
    names: Vec<Name>,
    reason: Option<String>,
}

#[derive(Debug)]
struct Cover {
    directive: usize,
    name: usize,
    first: usize,
    last: usize,
    repeated: bool,
    closed: bool,
}

#[derive(Debug, Default)]
struct Ranges {
    sorted: Vec<(usize, usize, usize)>,
    reach: Vec<usize>,
}

impl Ranges {
    fn covering(&self, line: usize) -> impl Iterator<Item = usize> + '_ {
        let before = self.sorted.partition_point(|&(first, ..)| first <= line);
        (0..before)
            .rev()
            .take_while(move |&at| self.reach[at] >= line)
            .filter(move |&at| self.sorted[at].1 >= line)
            .map(move |at| self.sorted[at].2)
    }
}

#[derive(Debug)]
struct ById {
    ranges: std::collections::HashMap<String, Ranges>,
}

#[derive(Debug)]
pub(crate) struct Suppressions {
    directives: Vec<Directive>,
    covers: Vec<Cover>,
    idle: Vec<(usize, usize)>,
    by_id: std::cell::OnceCell<Box<ById>>,
}

impl Suppressions {
    pub(crate) fn read(file: &SourceFile) -> Self {
        let mut suppressions =
            Self { directives: Vec::new(), covers: Vec::new(), idle: Vec::new(), by_id: std::cell::OnceCell::new() };
        let mut open: Vec<usize> = Vec::new();
        for (index, token) in file.tokens.iter().enumerate() {
            if token.kind != TokenKind::LineComment {
                continue;
            }
            let Some(directive) = parse(file, index) else { continue };
            let at = suppressions.directives.len();
            let line = directive.line;
            let kind = directive.kind;
            let names: Vec<String> = directive.names.iter().map(|name| name.text.clone()).collect();
            suppressions.directives.push(directive);
            let cover = |name: usize, first: usize, last: usize, repeated: bool| Cover {
                directive: at,
                name,
                first,
                last,
                repeated,
                closed: true,
            };
            match kind {
                Kind::File => {
                    for name in 0..names.len() {
                        suppressions.covers.push(cover(name, 1, usize::MAX, false));
                    }
                }
                Kind::Line => {
                    for name in 0..names.len() {
                        suppressions.covers.push(cover(name, line, line, false));
                    }
                }
                Kind::NextLine => {
                    let next = file.tokens[index + 1..].iter().find(|next| !next.is_comment());
                    let next_line = next.map_or(0, |next| file.line_of(next.start()));
                    for name in 0..names.len() {
                        suppressions.covers.push(cover(name, next_line, next_line, false));
                    }
                }
                Kind::Disable => {
                    for (name, id) in names.iter().enumerate() {
                        let repeated = open.iter().any(|&held| suppressions.id(held) == id);
                        let mut range = cover(name, line, usize::MAX, repeated);
                        range.closed = false;
                        open.push(suppressions.covers.len());
                        suppressions.covers.push(range);
                    }
                }
                Kind::Enable => {
                    for (name, id) in names.iter().enumerate() {
                        let (closed, still_open): (Vec<usize>, Vec<usize>) =
                            open.iter().partition(|&&held| id == "all" || suppressions.id(held) == id);
                        open = still_open;
                        if closed.is_empty() {
                            suppressions.idle.push((at, name));
                        }
                        for held in closed {
                            suppressions.covers[held].last = line;
                            suppressions.covers[held].closed = true;
                        }
                    }
                }
            }
        }
        suppressions
    }

    fn id(&self, cover: usize) -> &str {
        let cover = &self.covers[cover];
        &self.directives[cover.directive].names[cover.name].text
    }

    fn by_id(&self) -> &std::collections::HashMap<String, Ranges> {
        &self
            .by_id
            .get_or_init(|| {
                let mut by_id: std::collections::HashMap<String, Ranges> = std::collections::HashMap::new();
                for (index, cover) in self.covers.iter().enumerate() {
                    by_id.entry(self.id(index).to_string()).or_default().sorted.push((cover.first, cover.last, index));
                }
                for ranges in by_id.values_mut() {
                    ranges.sorted.sort_unstable();
                    let mut reach = 0;
                    ranges.reach = ranges
                        .sorted
                        .iter()
                        .map(|&(_, last, _)| {
                            reach = reach.max(last);
                            reach
                        })
                        .collect();
                }
                Box::new(ById { ranges: by_id })
            })
            .ranges
    }

    fn covering(&self, norm: &str, line: usize) -> Option<usize> {
        let by_id = self.by_id();
        let own = by_id.get(norm).into_iter().flat_map(|ranges| ranges.covering(line));
        let all =
            by_id.get("all").filter(|_| !HYGIENE.contains(&norm)).into_iter().flat_map(|ranges| ranges.covering(line));
        own.chain(all).min()
    }

    pub(crate) fn covers(&self, norm: &str, line: usize) -> bool {
        self.covering(norm, line).is_some()
    }

    pub(crate) fn offsets(&self) -> impl Iterator<Item = usize> + '_ {
        self.directives.iter().flat_map(|directive| {
            [directive.start, directive.end, directive.removal.start, directive.removal.end]
                .into_iter()
                .chain(directive.names.iter().flat_map(|name| [name.start, name.end]))
        })
    }

    pub(crate) fn reason_covering(&self, norm: &str, line: usize) -> Option<Option<String>> {
        let index = self.covering(norm, line)?;
        Some(self.directives[self.covers[index].directive].reason.clone())
    }

    pub(crate) fn unjudged<'a>(&'a self, file: &SourceFile, norms: &[Configured]) -> Vec<&'a str> {
        let applies = |configured: &Configured| configured.applies_to(&file.path);
        let find = |id: &str| norms.iter().find(|configured| configured.norm.id() == id);
        if !find(REDUNDANT).is_some_and(|configured| configured.enabled && applies(configured)) {
            return Vec::new();
        }
        let left_out = norms.iter().any(|configured| configured.left_out);
        (0..self.covers.len())
            .map(|index| self.id(index))
            .filter(|&id| {
                if id == "all" {
                    left_out
                } else {
                    !HYGIENE.contains(&id)
                        && find(id).is_some_and(|configured| configured.left_out && applies(configured))
                }
            })
            .collect()
    }

    pub(crate) fn judge(&self, file: &SourceFile, norms: &[Configured], select: bool, raw: &[Finding]) -> Vec<Finding> {
        let runs = |configured: &Configured| !select || (configured.enabled && configured.applies_to(&file.path));
        let find = |id: &str| norms.iter().find(|configured| configured.norm.id() == id);
        let known = |id: &str| id == "all" || find(id).is_some();
        let ran = |id: &str| find(id).is_some_and(runs);
        let judge_all = !norms.iter().any(|configured| configured.left_out);
        let mut findings = Vec::new();
        let mut emit = |id: &str, start: usize, end: usize, message: String, fix: Vec<Edit>| {
            if let Some(configured) = find(id).filter(|configured| runs(configured)) {
                findings.push(Finding {
                    norm: id.to_string(),
                    severity: configured.severity,
                    start,
                    end,
                    message,
                    fix,
                    measured: Vec::new(),
                    unless: None,
                });
            }
        };

        let mut lines_of: std::collections::HashMap<&str, Vec<usize>> = std::collections::HashMap::new();
        let mut every_line: Vec<usize> = Vec::with_capacity(raw.len());
        for finding in raw {
            let line = file.line_of(finding.start);
            lines_of.entry(finding.norm.as_str()).or_default().push(line);
            every_line.push(line);
        }
        for lines in lines_of.values_mut() {
            lines.sort_unstable();
        }
        every_line.sort_unstable();
        let any_within = |lines: &[usize], first: usize, last: usize| {
            lines.get(lines.partition_point(|&line| line < first)).is_some_and(|&line| line <= last)
        };
        let mut redundant: Vec<Vec<usize>> = vec![Vec::new(); self.directives.len()];
        for (index, cover) in self.covers.iter().enumerate() {
            let id = self.id(index);
            let judged = if id == "all" { judge_all } else { ran(id) && !HYGIENE.contains(&id) };
            if !judged {
                continue;
            }
            let used = if id == "all" {
                any_within(&every_line, cover.first, cover.last)
            } else {
                lines_of.get(id).is_some_and(|lines| any_within(lines, cover.first, cover.last))
            };
            if cover.repeated || !used {
                redundant[cover.directive].push(cover.name);
            }
        }
        for (at, names) in redundant.iter().enumerate() {
            self.report(at, names, false, REDUNDANT, &mut emit);
        }

        let mut idle: Vec<Vec<usize>> = vec![Vec::new(); self.directives.len()];
        for &(at, name) in &self.idle {
            if known(&self.directives[at].names[name].text) {
                idle[at].push(name);
            }
        }
        for (at, names) in idle.iter().enumerate() {
            self.report(at, names, true, REDUNDANT_ENABLE, &mut emit);
        }

        for (index, cover) in self.covers.iter().enumerate() {
            let id = self.id(index);
            if cover.closed || !(id == "all" || ran(id)) {
                continue;
            }
            let directive = &self.directives[cover.directive];
            let name = &directive.names[cover.name];
            let (start, end) = span(directive, name);
            emit(
                MISSING_ENABLE,
                start,
                end,
                format!(
                    "Re-enable `{id}` with `// regula:enable {id}` after disabling it, or disable it for the whole file with `// regula:disable-file {id}`."
                ),
                Vec::new(),
            );
        }

        for directive in &self.directives {
            for name in &directive.names {
                if known(&name.text) {
                    continue;
                }
                let (word, text) = (&directive.word, &name.text);
                let message = match crate::suggest::nearest(text, norms.iter().map(|configured| configured.norm.id())) {
                    Some(similar) => format!(
                        "Replace `{text}` in this `regula:{word}` comment with `{similar}`; no norm is named `{text}`."
                    ),
                    None => format!("Remove `{text}` from this `regula:{word}` comment; no norm is named `{text}`."),
                };
                emit(UNKNOWN, name.start, name.end, message, Vec::new());
            }
        }
        findings
    }

    fn report(
        &self,
        at: usize,
        names: &[usize],
        enabling: bool,
        norm: &str,
        emit: &mut impl FnMut(&str, usize, usize, String, Vec<Edit>),
    ) {
        if names.is_empty() {
            return;
        }
        let directive = &self.directives[at];
        let word = &directive.word;
        if names.len() == directive.names.len() {
            let listed: Vec<String> = directive.names.iter().map(|name| format!("`{}`", name.text)).collect();
            let listed = match listed.split_last() {
                Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
                _ => listed.join(""),
            };
            let message = if enabling {
                format!("Remove this `regula:{word}` comment; no `regula:disable` of {listed} is open.")
            } else {
                format!("Remove this `regula:{word}` comment; it suppresses no finding of {listed}.")
            };
            emit(norm, directive.start, directive.end, message, vec![directive.removal.clone()]);
            return;
        }
        let Some(first_kept) = (0..directive.names.len()).find(|index| !names.contains(index)) else { return };
        for &index in names {
            let name = &directive.names[index];
            let (start, end) = if index < first_kept {
                (name.start, directive.names[index + 1].start)
            } else {
                (directive.names[index - 1].end, name.end)
            };
            let text = &name.text;
            let message = if enabling {
                format!("Remove `{text}` from this `regula:{word}` comment; no `regula:disable` of it is open.")
            } else {
                format!("Remove `{text}` from this `regula:{word}` comment; it suppresses no finding.")
            };
            emit(norm, name.start, name.end, message, vec![Edit { start, end, text: String::new() }]);
        }
    }
}

fn span(directive: &Directive, name: &Name) -> (usize, usize) {
    if name.start == name.end { (directive.start, directive.end) } else { (name.start, name.end) }
}

fn parse(file: &SourceFile, index: usize) -> Option<Directive> {
    let token = &file.tokens[index];
    let text = token.text(&file.text).trim_end();
    let rest = text.strip_prefix(PREFIX)?;
    let word_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let word = &rest[..word_end];
    let kind = match word {
        "disable-file" => Kind::File,
        "disable-line" | "todo-line" => Kind::Line,
        "disable-next-line" | "todo-next-line" => Kind::NextLine,
        "disable" | "todo" => Kind::Disable,
        "enable" => Kind::Enable,
        _ => return None,
    };
    let list_start = token.start() + PREFIX.len() + word_end;
    let mut list = &rest[word_end..];
    let mut reason = None;
    if let Some(at) = list.find("--") {
        reason = Some(list[at + 2..].trim()).filter(|text| !text.is_empty()).map(str::to_string);
        list = &list[..at];
    }
    let mut names = Vec::new();
    let mut start = None;
    for (offset, c) in list.char_indices().chain([(list.len(), ' ')]) {
        let separator = c == ',' || c.is_whitespace();
        match (start, separator) {
            (None, false) => start = Some(offset),
            (Some(from), true) => {
                let text = &list[from..offset];
                let text = match obsolete::NORMS.lookup(text) {
                    Lookup::Renamed(new) => new,
                    _ => text,
                };
                names.push(Name { text: text.to_string(), start: list_start + from, end: list_start + offset });
                start = None;
            }
            _ => {}
        }
    }
    if names.is_empty() {
        names.push(Name { text: "all".to_string(), start: token.end(), end: token.end() });
    }
    let removal = crate::norms::removal_of(file, index);
    Some(Directive {
        start: token.start(),
        end: token.end(),
        removal,
        kind,
        line: file.line_of(token.start()),
        word: word.to_string(),
        names,
        reason,
    })
}

pub(crate) fn renamed_warnings(file: &SourceFile) -> Vec<String> {
    let mut warnings = Vec::new();
    if obsolete::NORMS.renamed.is_empty() {
        return warnings;
    }
    for (index, token) in file.tokens.iter().enumerate() {
        if token.kind != TokenKind::LineComment || parse(file, index).is_none() {
            continue;
        }
        let text = token.text(&file.text);
        let list = text.split("--").next().unwrap_or("");
        for word in list.split(|c: char| c == ',' || c.is_whitespace()) {
            if let Lookup::Renamed(new) = obsolete::NORMS.lookup(word) {
                let place = format!("{}:{}", file.path, file.line_of(token.start()));
                warnings.push(obsolete::Table::renamed_warning(word, new, &place));
            }
        }
    }
    warnings
}

pub(crate) struct Written {
    pub word: String,
    pub start: usize,
    pub end: usize,
    pub names: Vec<String>,
    pub reason: bool,
}

pub(crate) fn written(file: &SourceFile) -> Vec<Written> {
    let mut out = Vec::new();
    for (index, token) in file.tokens.iter().enumerate() {
        if token.kind != TokenKind::LineComment {
            continue;
        }
        let Some(directive) = parse(file, index).filter(|directive| directive.kind != Kind::Enable) else { continue };
        out.push(Written {
            word: directive.word,
            start: token.start(),
            end: token.end(),
            names: directive.names.into_iter().map(|name| name.text).collect(),
            reason: directive.reason.is_some(),
        });
    }
    out
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn covering_OnRandomDirectives_AgreesWithAScanOfEveryCover() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |bound: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % bound
        };
        for _ in 0..40 {
            let mut source = String::new();
            for _ in 0..60 {
                let name = ["a", "b", "all"][next(3) as usize];
                let line = match next(6) {
                    0 => format!("// regula:disable-next-line {name}\n"),
                    1 => format!("let x = 1 // regula:disable-line {name}\n"),
                    2 => format!("// regula:disable {name}\n"),
                    3 => format!("// regula:enable {name}\n"),
                    _ => "let y = 2\n".to_string(),
                };
                source.push_str(&line);
            }
            let file = SourceFile::parse("A.swift", source.clone());
            let suppressions = Suppressions::read(&file);
            for norm in ["a", "b", "redundant-suppression"] {
                for line in 1..=62 {
                    let scanned = suppressions
                        .covers
                        .iter()
                        .enumerate()
                        .filter(|&(index, cover)| {
                            let id = suppressions.id(index);
                            (id == norm || (id == "all" && !HYGIENE.contains(&norm)))
                                && cover.first <= line
                                && line <= cover.last
                        })
                        .map(|(index, _)| index)
                        .min();

                    assert_eq!(suppressions.covering(norm, line), scanned, "{norm} at {line} in\n{source}");
                }
            }
        }
    }

    #[test]
    fn report_WithSeveralRedundantNames_ProducesDisjointEdits() {
        let source = "let value = 1 // regula:disable-line a, b, c -- reason\n";
        let file = SourceFile::parse("A.swift", source.to_string());
        let suppressions = Suppressions::read(&file);
        for (redundant, kept) in [([1, 2], "a"), ([0, 2], "b"), ([0, 1], "c")] {
            let mut edits = Vec::new();
            suppressions.report(0, &redundant, false, REDUNDANT, &mut |_, _, _, _, fix| edits.extend(fix));
            assert_eq!(edits.len(), redundant.len());
            assert_eq!(
                crate::engine::apply(source, &edits.iter().collect::<Vec<_>>()),
                format!("let value = 1 // regula:disable-line {kept} -- reason\n")
            );
        }
    }

    #[test]
    fn read_WithAReason_LeavesItOutOfTheNames() {
        let file =
            SourceFile::parse("A.swift", "let a = 1 // regula:todo-line no-print, final-class -- later\n".into());

        let suppressions = Suppressions::read(&file);

        let names: Vec<&str> = suppressions.directives[0].names.iter().map(|name| name.text.as_str()).collect();
        assert_eq!(names, vec!["no-print", "final-class"]);
        assert!(suppressions.covers("final-class", 1));
        assert!(!suppressions.covers("final-class", 2));
    }

    #[test]
    fn covers_WithAll_LeavesTheHygieneNormsOut() {
        let file = SourceFile::parse("A.swift", "// regula:disable-file all\nlet a = 1\n".into());

        let suppressions = Suppressions::read(&file);

        assert!(suppressions.covers("no-print", 2));
        assert!(!suppressions.covers(REDUNDANT, 1));
    }

    #[test]
    fn read_WithARenamedNorm_CoversTheNewIdAndWarns() {
        let file = SourceFile::parse("A.swift", "print(a) // regula:disable-line no-prints -- the CLI\n".into());

        let suppressions = Suppressions::read(&file);
        let warnings = renamed_warnings(&file);

        assert!(suppressions.covers("no-print", 1));
        assert_eq!(
            warnings,
            vec!["A.swift:1 names `no-prints`, which is now `no-print`; it is read as `no-print`, so rename it"]
        );
    }

    #[test]
    fn written_WithEveryKindOfComment_ListsTheSuppressingOnes() {
        let file = SourceFile::parse(
            "A.swift",
            "// regula:disable no-print -- why\nprint(a)\n// regula:enable no-print\n// regula:todo-next-line\nlet b = 1\n"
                .into(),
        );

        let written = written(&file);

        let shown: Vec<(&str, Vec<String>, bool)> =
            written.iter().map(|comment| (comment.word.as_str(), comment.names.clone(), comment.reason)).collect();
        assert_eq!(
            shown,
            vec![("disable", vec!["no-print".to_string()], true), ("todo-next-line", vec!["all".to_string()], false)]
        );
    }

    fn covered(source: &str, norm: &str) -> Vec<usize> {
        let file = SourceFile::parse("A.swift", source.to_string());
        let suppressions = Suppressions::read(&file);
        let lines = source.split('\n').count() + 1;
        (1..=lines).filter(|&line| suppressions.covers(norm, line)).collect()
    }

    macro_rules! covered_lines {
        ($($test:ident: $source:expr, $norm:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let source = $source;
                    let norm = $norm;
                    let expected: &[usize] = $expected;

                    assert_eq!(covered(source, norm), expected, "{source:?} {norm}");
                }
            )*
        };
    }

    covered_lines! {
        covers_WithADisableLine_CoversOnlyThatLine: "print(a) // regula:disable-line no-print\nprint(b)\n", "no-print" => &[1],
        covers_WithADisableLineAndCrlf_CoversOnlyThatLine: "print(a) // regula:disable-line no-print\r\nprint(b)\r\n", "no-print" => &[1],
        covers_WithTrailingSpacesAfterTheName_CoversOnlyThatLine: "print(a) // regula:disable-line no-print   \n", "no-print" => &[1],
        covers_WithAListOfNames_CoversTheLineForEachName: "print(a) // regula:disable-line  no-print ,final-class,\n", "final-class" => &[1],
        covers_WithAReasonGluedToTheName_CoversOnlyThatLine: "print(a) // regula:disable-line no-print--why\n", "no-print" => &[1],
        covers_WithOnlyAReason_CoversOnlyThatLine: "print(a) // regula:disable-line -- only a reason\n", "no-print" => &[1],
        covers_WithADisableLineForAnotherNorm_CoversNothing: "print(a) // regula:disable-line no-print\n", "no-force-cast" => &[],
        covers_WithNoSpaceAfterTheSlashes_CoversNothing: "print(a) //regula:disable-line no-print\n", "no-print" => &[],
        covers_WithABlockComment_CoversNothing: "print(a) /* regula:disable-line no-print */\n", "no-print" => &[],
        covers_WithADocComment_CoversNothing: "print(a) /// regula:disable-line no-print\n", "no-print" => &[],
        covers_WithADirectiveInAString_CoversNothing: "let s = \"// regula:disable-file no-print\"\nprint(a)\n", "no-print" => &[],
        covers_WithADirectiveInAMultilineString_CoversNothing: "let s = \"\"\"\n// regula:disable-file no-print\n\"\"\"\nprint(a)\n", "no-print" => &[],
        covers_WithAMisspeltDirective_CoversNothing: "// regula:disable-line-typo no-print\nprint(a)\n", "no-print" => &[],
        covers_WithADisableNextLine_CoversTheNextLine: "// regula:disable-next-line no-print\nprint(a)\nprint(b)\n", "no-print" => &[2],
        covers_WithADisableNextLineBeforeCommentsAndBlankLines_CoversTheNextCodeLine: "// regula:disable-next-line no-print\n// note\n\n/* more */\nprint(a)\n", "no-print" => &[5],
        covers_WithADisableNextLineAtTheEnd_CoversNothing: "print(a)\n// regula:disable-next-line no-print", "no-print" => &[],
        covers_WithADisableAndAnEnable_CoversTheLinesBetween: "// regula:disable no-print\nprint(a)\n// regula:enable no-print\nprint(b)\n", "no-print" => &[1, 2, 3],
        covers_WithAnEnableAll_CoversTheLinesBetween: "// regula:disable no-print\nprint(a)\n// regula:enable all\nprint(b)\n", "no-print" => &[1, 2, 3],
        covers_WithAnEnableForAnotherNorm_CoversToTheEnd: "// regula:disable no-print\nprint(a)\n// regula:enable final-class\nprint(b)\n", "no-print" => &[1, 2, 3, 4, 5, 6],
        covers_WithAnEnableAlone_CoversNothing: "// regula:enable no-print\nprint(a)\n", "no-print" => &[],
        covers_WithTwoDisablesAndOneEnable_CoversTheLinesBetween: "// regula:disable no-print\n// regula:disable no-print\nprint(a)\n// regula:enable no-print\nprint(b)\n", "no-print" => &[1, 2, 3, 4],
        covers_WithADisableFileAfterCode_CoversTheWholeFile: "print(a)\n// regula:disable-file no-print\n", "no-print" => &[1, 2, 3, 4],
        covers_WithADisableFileAndNoNames_CoversTheWholeFile: "// regula:disable-file\nprint(a)\n", "no-print" => &[1, 2, 3, 4],
        covers_WithADisableFileAll_CoversNothingForTheRedundantNorm: "// regula:disable-file all\n", REDUNDANT => &[],
    }

    #[test]
    fn read_WithNoTokensOrOnlyDirectives_DoesNotPanic() {
        for source in [
            "",
            "// regula:disable",
            "// regula:enable",
            "// regula:disable-next-line",
            "// regula:",
            "// regula:disable ,,, -- ",
        ] {
            let file = SourceFile::parse("A.swift", source.to_string());

            let _ = Suppressions::read(&file);
            let _ = written(&file);
            let _ = renamed_warnings(&file);
        }
    }
}
