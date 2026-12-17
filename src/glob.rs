use regex::Regex;

#[derive(Debug, Clone)]
pub(crate) struct Glob {
    pub pattern: String,
    prefix: String,
    regexes: Vec<Regex>,
}

impl Glob {
    pub(crate) fn new(pattern: &str) -> Result<Self, String> {
        use std::collections::HashMap;
        use std::sync::{Mutex, OnceLock};
        static COMPILED: OnceLock<Mutex<HashMap<String, Glob>>> = OnceLock::new();
        let compiled = COMPILED.get_or_init(|| Mutex::new(HashMap::new()));
        if let Some(found) = compiled.lock().ok().and_then(|compiled| compiled.get(pattern).cloned()) {
            return Ok(found);
        }
        let glob = Self::compile(pattern)?;
        if let Ok(mut compiled) = compiled.lock() {
            compiled.insert(pattern.to_string(), glob.clone());
        }
        Ok(glob)
    }

    fn compile(pattern: &str) -> Result<Self, String> {
        let mut normalized = pattern;
        while let Some(rest) = normalized.strip_prefix("./") {
            normalized = rest;
        }
        let variants = if normalized.ends_with(".swift") || normalized.ends_with("/**") {
            vec![normalized.to_string()]
        } else if normalized.ends_with('/') {
            vec![format!("{normalized}**")]
        } else {
            vec![normalized.to_string(), format!("{normalized}/**")]
        };
        let regexes = variants.iter().map(|variant| Self::regex(pattern, variant)).collect::<Result<_, _>>()?;
        let mut literal = String::new();
        let mut chars = normalized.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => literal.extend(chars.next()),
                '*' | '?' | '{' => break,
                c => literal.push(c),
            }
        }
        let prefix = &literal[..literal.rfind('/').map_or(0, |slash| slash + 1)];
        Ok(Self { pattern: pattern.to_string(), prefix: prefix.to_string(), regexes })
    }

    fn regex(original: &str, pattern: &str) -> Result<Regex, String> {
        let mut out = String::from("^");
        let chars: Vec<char> = pattern.chars().collect();
        let mut index = 0;
        let mut braces = 0;
        while index < chars.len() {
            let c = chars[index];
            match c {
                '*' if chars.get(index + 1) == Some(&'*') => {
                    let slash_after = chars.get(index + 2) == Some(&'/');
                    if slash_after {
                        out.push_str("(?:.*/)?");
                        index += 3;
                    } else {
                        out.push_str(".*");
                        index += 2;
                    }
                    continue;
                }
                '\\' if index + 1 < chars.len() => {
                    out.push_str(&regex::escape(&chars[index + 1].to_string()));
                    index += 2;
                    continue;
                }
                '*' => out.push_str("[^/]*"),
                '?' => out.push_str("[^/]"),
                '{' => {
                    braces += 1;
                    out.push_str("(?:");
                }
                '}' if braces > 0 => {
                    braces -= 1;
                    out.push(')');
                }
                ',' if braces > 0 => out.push('|'),
                _ => out.push_str(&regex::escape(&c.to_string())),
            }
            index += 1;
        }
        if braces != 0 {
            return Err(format!("unclosed `{{` in pattern {original:?}"));
        }
        out.push('$');
        Regex::new(&out).map_err(|error| format!("pattern {original:?}: {error}"))
    }

    pub(crate) fn matches(&self, path: &str) -> bool {
        self.regexes.iter().any(|regex| regex.is_match(path))
    }

    pub(crate) fn may_match_under(&self, directory: &str) -> bool {
        let prefix = self.prefix.as_bytes();
        let directory = directory.as_bytes();
        directory.starts_with(prefix) || prefix.strip_prefix(directory).is_some_and(|tail| tail.first() == Some(&b'/'))
    }

    pub(crate) fn covers_directory(&self, directory: &str) -> bool {
        self.matches(&format!("{directory}/\u{0}\u{0}/\u{0}\u{0}")) && self.matches(&format!("{directory}/\u{0}\u{0}"))
    }
}

pub(crate) fn compile(patterns: &[String]) -> Result<Vec<Glob>, String> {
    patterns.iter().map(|pattern| Glob::new(pattern)).collect()
}

pub(crate) fn any(globs: &[Glob], path: &str) -> bool {
    globs.iter().any(|glob| glob.matches(path))
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn may_match_under_WithLiteralLeadingDirectories_SeesOnlyThatTree() {
        let glob = Glob::new("Packages/*/Sources/**/*.swift").unwrap();

        assert!(glob.may_match_under("Packages"));
        assert!(glob.may_match_under("Packages/Kit/Sources/A"));
        assert!(!glob.may_match_under("Vendor"));
        assert!(Glob::new("**/*.swift").unwrap().may_match_under(".build"));
    }

    #[test]
    fn covers_directory_WithTreePatterns_SkipsOnlyWholeTrees() {
        assert!(Glob::new("**/.build/**").unwrap().covers_directory("Packages/Kit/.build"));
        assert!(Glob::new("tmp/**").unwrap().covers_directory("tmp"));
        assert!(Glob::new("tmp/*").unwrap().covers_directory("tmp"));
        assert!(Glob::new("tmp").unwrap().covers_directory("tmp"));
        assert!(!Glob::new("tmp/**/*.swift").unwrap().covers_directory("tmp"));
        assert!(!Glob::new("tmp/*.swift").unwrap().covers_directory("tmp"));
    }

    #[test]
    fn covers_directory_WithSingleCharacterComponent_DoesNotSkipTree() {
        assert!(!Glob::new("tmp/?").unwrap().covers_directory("tmp"));
    }

    fn assert_matches(pattern: &str, hits: &[&str], misses: &[&str]) {
        let glob = Glob::new(pattern).unwrap();
        let mut wrong = Vec::new();
        wrong.extend(
            hits.iter().filter(|path| !glob.matches(path)).map(|path| format!("{pattern:?} should match {path:?}")),
        );
        wrong.extend(
            misses
                .iter()
                .filter(|path| glob.matches(path))
                .map(|path| format!("{pattern:?} should not match {path:?}")),
        );

        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    macro_rules! glob_matches {
        ($($test:ident: $pattern:expr => $hits:expr, $misses:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    assert_matches($pattern, $hits, $misses);
                }
            )*
        };
    }

    glob_matches! {
        matches_WithABareDirectoryName_MatchesItsContents: "Pods" => &["Pods", "Pods/A.swift", "Pods/X/Y/B.swift"], &["App/Pods/A.swift", "PodsX/A.swift"],
        matches_WithADirectoryNameAndATrailingSlash_MatchesItsContents: "Pods/" => &["Pods/A.swift", "Pods/X/B.swift"], &["Pods", "App/Pods/A.swift"],
        matches_WithALeadingDotSlash_MatchesItsContents: "./Pods" => &["Pods/A.swift"], &["./Pods/A.swift", "App/Pods/A.swift"],
        matches_WithRepeatedDotSlashesAndDoubleStar_MatchesItsContents: "././Pods/**" => &["Pods/A.swift"], &["App/Pods/A.swift"],
        matches_WithADoubleStarBeforeTheName_MatchesItsContents: "**/.build" => &[".build/A.swift", "App/.build/B.swift"], &["App/.builds/B.swift"],
        matches_WithADotDirectoryName_MatchesItsContents: ".build" => &[".build/A.swift"], &["App/.build/B.swift"],
        matches_WithAStarInTheDirectoryName_MatchesItsContents: "Gen*" => &["Generated/A.swift", "Gen/B/C.swift"], &["App/Generated/A.swift"],
        matches_WithAStarFilePattern_MatchesOnlyThatDirectory: "App/*.swift" => &["App/A.swift"], &["App/Sub/A.swift"],
        matches_WithATrailingDoubleStar_MatchesItsContents: "Sources/**" => &["Sources/A.swift", "Sources/X/B.swift"], &["Other/A.swift"],
    }

    #[test]
    fn mayMatchUnder_WithALeadingDotSlash_StillSeesOnlyThatTree() {
        let glob = Glob::new("./Packages/Kit").unwrap();

        assert!(glob.may_match_under("Packages"));
        assert!(glob.may_match_under("Packages/Kit/Sources"));
        assert!(!glob.may_match_under("Vendor"));
        assert_eq!(glob.pattern, "./Packages/Kit");
    }

    #[test]
    fn matches_WithDoubleStar_CrossesDirectories() {
        let glob = Glob::new("**/*Tests/**/*.swift").unwrap();

        assert!(glob.matches("AppTests/A/B.swift"));
        assert!(glob.matches("Packages/Kit/Tests/KitTests/C.swift"));
        assert!(!glob.matches("App/A.swift"));
    }

    #[test]
    fn matches_WithSingleStar_StaysInOneDirectory() {
        let glob = Glob::new("App/*.swift").unwrap();

        assert!(glob.matches("App/A.swift"));
        assert!(!glob.matches("App/Sub/A.swift"));
    }

    glob_matches! {
        matches_WithAPlusAndParentheses_MatchesOnlyThePathItself: "a+b (1).swift" => &["a+b (1).swift"], &["aab (1).swift", "a+b 1.swift"],
        matches_WithSquareBrackets_MatchesOnlyThePathItself: "[ab].swift" => &["[ab].swift"], &["a.swift"],
        matches_WithEscapedWildcards_MatchesThemLiterally: "Gen/\\*\\?\\{a\\,b\\}.swift" => &["Gen/*?{a,b}.swift"], &["Gen/xy{a,b}.swift", "Gen/*?a.swift"],
        matches_WithRegexCharacters_MatchesOnlyThePathItself: "$^|.swift" => &["$^|.swift"], &["x.swift"],
        matches_WithAQuestionMark_MatchesOneCharacter: "?.swift" => &["a.swift", "é.swift"], &["ab.swift", "/.swift", ".swift"],
        matches_WithJapaneseNames_MatchesTheirFiles: "日本/*.swift" => &["日本/画面.swift"], &["日本/a/b.swift"],
        matches_WithOnlyDoubleStar_MatchesEverything: "**" => &["", "a", "a/b/c.swift"], &[],
        matches_WithDoubleStarAndAnExtension_MatchesAnyDepth: "**/*.swift" => &["a.swift", "a/b.swift"], &["a.swiftx", "a.swift/b"],
        matches_WithDoubleStarBetweenNames_MatchesAnyDepth: "a/**/b.swift" => &["a/b.swift", "a/x/y/b.swift"], &["ab.swift", "a/xb.swift"],
        matches_WithNestedBraces_MatchesEveryAlternative: "{a,{b,c}}.swift" => &["a.swift", "b.swift", "c.swift"], &["d.swift", "{a.swift"],
        matches_WithAnEmptyAlternative_MatchesWithAndWithout: "{a,}.swift" => &["a.swift", ".swift"], &["b.swift"],
        matches_WithAClosingBraceAlone_MatchesItLiterally: "a,b}.swift" => &["a,b}.swift"], &["a.swift"],
        matches_WithAnEmptyPattern_MatchesOnlyTheEmptyPath: "" => &[""], &["a"],
    }

    #[test]
    fn new_WithAnUnclosedBrace_Refuses() {
        for pattern in ["{a,b", "a/{b/{c}", "{"] {
            assert!(Glob::new(pattern).is_err(), "{pattern:?}");
        }
    }

    #[test]
    fn new_WithTheSamePatternTwice_GivesTheSameMatches() {
        let first = Glob::new("Sources/**/*.swift").unwrap();
        let second = Glob::new("Sources/**/*.swift").unwrap();

        assert_eq!(first.matches("Sources/A/B.swift"), second.matches("Sources/A/B.swift"));
        assert_eq!(first.pattern, second.pattern);
    }

    #[test]
    fn matches_WithBraces_PicksEither() {
        let glob = Glob::new("**/{UseCases,Policies}/**").unwrap();

        assert!(glob.matches("App/UseCases/Works/A.swift"));
        assert!(glob.matches("App/Policies/B.swift"));
        assert!(!glob.matches("App/Views/C.swift"));
    }
}
