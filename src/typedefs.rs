pub(crate) const DEFINITIONS: &str = include_str!("regula.d.lua");

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::DEFINITIONS;
    use crate::lua::{DECL_KEYS, INTERPOLATION_KEYS, KIND_NAMES, PARAM_KEYS, PRELUDE, TOKEN_KEYS};

    fn class(name: &str) -> &'static str {
        let header = format!("---@class {name}\n");
        let start = DEFINITIONS.find(&header).unwrap_or_else(|| panic!("no class {name}"));
        let rest = &DEFINITIONS[start + header.len()..];
        let end = rest.find("\n\n").unwrap_or(rest.len());
        &rest[..end]
    }

    fn fields(name: &str) -> Vec<&'static str> {
        class(name)
            .lines()
            .filter_map(|line| line.strip_prefix("---@field "))
            .filter_map(|line| line.split_whitespace().next())
            .map(|field| field.trim_end_matches('?'))
            .collect()
    }

    fn methods() -> Vec<&'static str> {
        DEFINITIONS
            .lines()
            .filter_map(|line| line.strip_prefix("function File:"))
            .filter_map(|line| line.split('(').next())
            .collect()
    }

    #[test]
    fn definitions_StartAsAMetaFile() {
        assert!(DEFINITIONS.starts_with("---@meta\n"));
    }

    #[test]
    fn token_WithEveryFieldTheTableCarries_IsDeclared() {
        let declared = fields("regula.Token");
        for key in TOKEN_KEYS.iter().chain(&["line", "column"]) {
            assert!(declared.contains(key), "regula.Token lacks {key}");
        }
        assert_eq!(declared.len(), TOKEN_KEYS.len() + 2, "{declared:?}");
    }

    #[test]
    fn decl_WithEveryFieldTheTableCarries_IsDeclared() {
        let declared = fields("regula.Decl");
        for key in DECL_KEYS.iter().chain(&["params"]) {
            assert!(declared.contains(key), "regula.Decl lacks {key}");
        }
        assert_eq!(declared.len(), DECL_KEYS.len() + 1, "{declared:?}");
    }

    #[test]
    fn param_WithEveryFieldTheTableCarries_IsDeclared() {
        assert_eq!(fields("regula.Param"), PARAM_KEYS);
    }

    #[test]
    fn interpolation_WithEveryFieldTheTableCarries_IsDeclared() {
        assert_eq!(fields("regula.Interpolation"), INTERPOLATION_KEYS);
    }

    #[test]
    fn tokenKind_WithEveryKindName_IsAnAliasMember() {
        for name in KIND_NAMES {
            assert!(DEFINITIONS.contains(&format!("---| \"{name}\"\n")), "no kind {name}");
        }
        let members = DEFINITIONS.lines().filter(|line| line.starts_with("---| ")).count();
        assert_eq!(
            members,
            KIND_NAMES.len() + 3 + 3 + 4 + crate::norm::Group::ALL.len() + crate::module::TYPE_KINDS.len(),
            "severity, autocorrect, the option types, the groups, the token kinds and the type kinds"
        );
    }

    #[test]
    fn typeKind_WithEveryKindTheTableAnswers_IsAnAliasMember() {
        let alias = DEFINITIONS.split("---@alias regula.TypeKind\n").nth(1).unwrap_or_default();
        let mut declared: Vec<&str> = alias
            .lines()
            .map_while(|line| line.strip_prefix("---| \"").and_then(|rest| rest.strip_suffix('"')))
            .collect();
        let mut answered = crate::module::TYPE_KINDS.to_vec();

        declared.sort_unstable();
        answered.sort_unstable();
        assert_eq!(declared, answered);
    }

    #[test]
    fn optionType_WithEveryTypeTheNormTakes_IsAnAliasMember() {
        let header = "---@alias regula.OptionType\n";
        let start = DEFINITIONS.find(header).expect("no regula.OptionType") + header.len();
        let rest = &DEFINITIONS[start..];
        let block = &rest[..rest.find("\n\n").unwrap_or(rest.len())];
        for name in ["integer", "boolean", "string", "strings"] {
            let kind = crate::norm::Kind::parse(name).expect(name);
            assert_eq!(kind.name(), name);
            assert!(block.contains(&format!("---| \"{name}\" ")), "no option type {name}");
        }
        assert_eq!(block.lines().count(), 4, "{block}");
    }

    #[test]
    fn group_WithEveryGroupName_IsAnAliasMember() {
        let header = "---@alias regula.Group\n";
        let start = DEFINITIONS.find(header).expect("no regula.Group") + header.len();
        let rest = &DEFINITIONS[start..];
        let block = &rest[..rest.find("\n\n").unwrap_or(rest.len())];
        let declared: Vec<&str> = block.lines().filter_map(|line| line.strip_prefix("---| ")).collect();
        let names: Vec<String> = crate::norm::Group::ALL.iter().map(|group| format!("\"{}\"", group.name())).collect();
        assert_eq!(declared, names);
    }

    #[test]
    fn file_WithEveryMethodThePreludeDefines_IsDeclared() {
        let defined: Vec<&str> = PRELUDE
            .lines()
            .filter_map(|line| line.strip_prefix("function File:"))
            .filter_map(|line| line.split('(').next())
            .collect();
        let declared = methods();
        for method in &defined {
            assert!(declared.contains(method), "File lacks {method}");
        }
        for method in &declared {
            assert!(defined.contains(method) || *method == "report", "{method} is declared but not defined");
        }
    }

    #[test]
    fn file_WithItsDataFields_DeclaresThem() {
        let declared = fields("regula.File");
        for field in ["path", "has_errors", "text", "tokens", "decls", "roots"] {
            assert!(declared.contains(&field), "regula.File lacks {field}");
        }
    }

    #[test]
    fn norm_WithEverySpecKey_IsDeclared() {
        let declared = fields("regula.Norm");
        for key in [
            "id",
            "description",
            "known_problems",
            "severity",
            "autocorrect",
            "url",
            "references",
            "group",
            "include",
            "options",
            "setup",
            "check",
            "examples",
        ] {
            assert!(declared.contains(&key), "regula.Norm lacks {key}");
        }
        assert_eq!(declared.len(), 13, "{declared:?}");
        let examples = fields("regula.Examples");
        assert_eq!(examples, ["valid", "invalid", "fixed", "path"]);
    }

    #[test]
    fn report_WithEveryArgument_IsDeclared() {
        assert_eq!(fields("regula.Report"), ["start", "finish", "node", "message", "fix"]);
        assert_eq!(fields("regula.Edit"), ["start", "finish", "text"]);
    }

    #[test]
    fn regula_WithItsFunctions_DeclaresThem() {
        for function in ["function regula.norm(", "function regula.match(", "function regula.find("] {
            assert!(DEFINITIONS.contains(function), "no {function}");
        }
    }
}
