use crate::norm::{Examples, Norm, OptionSpec, Options, Reporter};
use crate::suppression::{MISSING_ENABLE, REASON, REDUNDANT, REDUNDANT_ENABLE, UNKNOWN};
use crate::syntax::SourceFile;

pub(super) struct SuppressionReason;

impl Norm for SuppressionReason {
    norm_meta! {
        id: REASON,
        group: Suppression,
        description: "Give a suppression comment a reason after ` -- `, and name the norms it suppresses instead of `all` (options: allow_no_reason, allow_all)",
        source: Community,
        on_by_default: false,
        options: &[
            OptionSpec::strings("allow_no_reason", &[]),
            OptionSpec::boolean("allow_all", false),
        ],
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String> {
        let exempt = options.strings("allow_no_reason", &[]);
        let allow_all = options.boolean("allow_all", false);
        for written in crate::suppression::written(file) {
            let word = &written.word;
            if !allow_all && written.names.iter().any(|name| name == "all") {
                reporter.report(
                    written.start,
                    written.end,
                    format!("Name the norms this `regula:{word}` comment suppresses instead of `all`."),
                );
            }
            if !written.reason && written.names.iter().any(|name| !exempt.contains(&name.as_str())) {
                reporter.report(
                    written.start,
                    written.end,
                    format!("Add a reason after ` -- ` to this `regula:{word}` comment, saying why the finding stays."),
                );
            }
        }
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: vec![
                "print(a) // regula:disable-line no-print -- the CLI writes to stdout\n".to_string(),
                "// regula:disable no-print -- the CLI writes to stdout\nprint(a)\n// regula:enable no-print\n"
                    .to_string(),
            ],
            invalid: vec![
                "print(a) // regula:disable-line no-print\n".to_string(),
                "// regula:disable-next-line all -- generated\nprint(a)\n".to_string(),
                "// regula:todo\nprint(a)\n".to_string(),
            ],
            ..Examples::default()
        }
    }
}

fn pair(input: &str, output: &str) -> (String, String) {
    (input.to_string(), output.to_string())
}

pub(super) struct RedundantSuppression;

impl Norm for RedundantSuppression {
    norm_meta! {
        id: REDUNDANT,
        group: Suppression,
        description: "Remove a suppression comment, or a name in one, that suppresses no finding",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, _file: &SourceFile, _options: &Options, _reporter: &mut Reporter) -> Result<(), String> {
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: vec!["let a = 1\n".to_string()],
            invalid: vec![
                "let a = 1 // regula:disable-line all\n".to_string(),
                "// regula:disable-next-line all\nlet a = 1\n".to_string(),
            ],
            fixed: vec![
                pair("// regula:disable-next-line all\nlet a = 1\n", "let a = 1\n"),
                pair("let a = 1 // regula:todo-line all -- later\n", "let a = 1\n"),
            ],
            ..Examples::default()
        }
    }
}

pub(super) struct RedundantEnable;

impl Norm for RedundantEnable {
    norm_meta! {
        id: REDUNDANT_ENABLE,
        group: Suppression,
        description: "Remove a `regula:enable` that closes no `regula:disable`",
        source: Community,
        autocorrect: Safe,
    }
    fn check(&self, _file: &SourceFile, _options: &Options, _reporter: &mut Reporter) -> Result<(), String> {
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: vec!["// regula:disable all\nlet a = 1\n// regula:enable all\n".to_string()],
            invalid: vec!["let a = 1\n// regula:enable all\n".to_string()],
            fixed: vec![pair("let a = 1\n// regula:enable all\n", "let a = 1\n")],
            ..Examples::default()
        }
    }
}

pub(super) struct MissingEnable;

impl Norm for MissingEnable {
    norm_meta! {
        id: MISSING_ENABLE,
        group: Suppression,
        description: "Close every `regula:disable` with a `regula:enable`, or say `regula:disable-file`",
        source: Community,
    }
    fn check(&self, _file: &SourceFile, _options: &Options, _reporter: &mut Reporter) -> Result<(), String> {
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: vec![
                "// regula:disable all\nlet a = 1\n// regula:enable all\n".to_string(),
                "// regula:disable-file all\nlet a = 1\n".to_string(),
            ],
            invalid: vec!["// regula:disable all\nlet a = 1\n".to_string()],
            ..Examples::default()
        }
    }
}

pub(super) struct UnknownNormInSuppression;

impl Norm for UnknownNormInSuppression {
    norm_meta! {
        id: UNKNOWN,
        group: Suppression,
        description: "Name only norms that exist in a suppression comment",
        source: Community,
    }
    fn check(&self, _file: &SourceFile, _options: &Options, _reporter: &mut Reporter) -> Result<(), String> {
        Ok(())
    }
    fn examples(&self) -> Examples {
        Examples {
            valid: vec!["let a = 1 // regula:disable-line all\n".to_string()],
            invalid: vec!["let a = 1 // regula:disable-line no-such-norm\n".to_string()],
            ..Examples::default()
        }
    }
}
