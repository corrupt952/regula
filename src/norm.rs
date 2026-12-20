use crate::module::{Check, Query, ScanNeeds};
use crate::syntax::SourceFile;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text {
            "warning" => Some(Self::Warning),
            "error" => Some(Self::Error),
            _ => None,
        }
    }

    pub(crate) fn parse_setting(text: &str) -> Option<Self> {
        match text {
            "info" => Some(Self::Info),
            _ => Self::parse(text),
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }

    pub(crate) fn note_as(self, info: &'static str) -> &'static str {
        if self == Self::Info { info } else { self.name() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Autocorrect {
    None,
    Safe,
    Unsafe,
}

impl Autocorrect {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text {
            "none" => Some(Self::None),
            "safe" => Some(Self::Safe),
            "unsafe" => Some(Self::Unsafe),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Safe => "safe",
            Self::Unsafe => "unsafe",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Finding {
    pub norm: String,
    pub severity: Severity,
    pub start: usize,
    pub end: usize,
    pub message: String,
    pub fix: Vec<Edit>,
    pub measured: Vec<Measured>,
    pub unless: Option<Query>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Measured {
    pub key: &'static str,
    pub value: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Profile {
    BuiltIn,
    Lua,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Group {
    Naming,
    Files,
    Style,
    Idioms,
    Lint,
    Safety,
    Concurrency,
    Testing,
    Architecture,
    Metrics,
    Suppression,
}

impl Group {
    pub(crate) const ALL: [Self; 11] = [
        Self::Naming,
        Self::Files,
        Self::Style,
        Self::Idioms,
        Self::Lint,
        Self::Safety,
        Self::Concurrency,
        Self::Testing,
        Self::Architecture,
        Self::Metrics,
        Self::Suppression,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Naming => "naming",
            Self::Files => "files",
            Self::Style => "style",
            Self::Idioms => "idioms",
            Self::Lint => "lint",
            Self::Safety => "safety",
            Self::Concurrency => "concurrency",
            Self::Testing => "testing",
            Self::Architecture => "architecture",
            Self::Metrics => "metrics",
            Self::Suppression => "suppression",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|group| group.name() == text)
    }

    pub(crate) fn names() -> String {
        Self::ALL.map(Self::name).join(", ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Skill,
    Community,
}

impl Source {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::Community => "community",
        }
    }
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecordedKind {
    Integer,
    Boolean,
    Text,
    Texts,
    TextOrTexts,
    Style { supported_key: String, supported: Vec<String> },
}

#[cfg(test)]
impl RecordedKind {
    pub(crate) fn from_kind(kind: Kind<'_>) -> Self {
        match kind {
            Kind::Integer => Self::Integer,
            Kind::Boolean => Self::Boolean,
            Kind::Text => Self::Text,
            Kind::Texts => Self::Texts,
            Kind::TextOrTexts => Self::TextOrTexts,
            Kind::Style { supported_key, supported } => Self::Style {
                supported_key: supported_key.to_string(),
                supported: supported.iter().map(|style| (*style).to_string()).collect(),
            },
        }
    }
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RecordedOption {
    pub name: String,
    pub kind: RecordedKind,
    pub default: toml::Value,
}

#[cfg(test)]
pub(crate) type OptionsRead = std::sync::Arc<std::sync::Mutex<Vec<RecordedOption>>>;

#[derive(Debug, Clone, Default)]
pub(crate) struct Options {
    pub values: BTreeMap<String, toml::Value>,
    #[cfg(test)]
    pub read: Option<OptionsRead>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind<'a> {
    Integer,
    Boolean,
    Text,
    Texts,
    TextOrTexts,
    Style { supported_key: &'a str, supported: &'a [&'a str] },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptionSpec {
    Integer { name: &'static str, default: usize },
    Boolean { name: &'static str, default: bool },
    Text { name: &'static str, default: &'static str },
    Texts { name: &'static str, default: &'static [&'static str] },
    TextOrTexts { name: &'static str, default: &'static [&'static str] },
    Style { name: &'static str, supported_key: &'static str, supported: &'static [&'static str] },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OptionEntry {
    pub name: &'static str,
    pub kind: Kind<'static>,
    pub default: toml::Value,
}

fn strings_value(items: &[&str]) -> toml::Value {
    toml::Value::Array(items.iter().map(|item| toml::Value::String((*item).to_string())).collect())
}

impl OptionSpec {
    pub(crate) const fn integer(name: &'static str, default: usize) -> Self {
        Self::Integer { name, default }
    }

    pub(crate) const fn boolean(name: &'static str, default: bool) -> Self {
        Self::Boolean { name, default }
    }

    pub(crate) const fn string(name: &'static str, default: &'static str) -> Self {
        Self::Text { name, default }
    }

    pub(crate) const fn strings(name: &'static str, default: &'static [&'static str]) -> Self {
        Self::Texts { name, default }
    }

    pub(crate) const fn string_or_strings(name: &'static str, default: &'static [&'static str]) -> Self {
        Self::TextOrTexts { name, default }
    }

    pub(crate) const fn style(
        name: &'static str,
        supported_key: &'static str,
        supported: &'static [&'static str],
    ) -> Self {
        Self::Style { name, supported_key, supported }
    }

    fn push_entries(self, out: &mut Vec<OptionEntry>) {
        match self {
            Self::Integer { name, default } => {
                out.push(OptionEntry { name, kind: Kind::Integer, default: toml::Value::Integer(default as i64) });
            }
            Self::Boolean { name, default } => {
                out.push(OptionEntry { name, kind: Kind::Boolean, default: toml::Value::Boolean(default) });
            }
            Self::Text { name, default } => {
                out.push(OptionEntry { name, kind: Kind::Text, default: toml::Value::String(default.to_string()) });
            }
            Self::Texts { name, default } => {
                out.push(OptionEntry { name, kind: Kind::Texts, default: strings_value(default) });
            }
            Self::TextOrTexts { name, default } => {
                out.push(OptionEntry { name, kind: Kind::TextOrTexts, default: strings_value(default) });
            }
            Self::Style { name, supported_key, supported } => {
                let default = supported[0];
                out.push(OptionEntry {
                    name,
                    kind: Kind::Style { supported_key, supported },
                    default: toml::Value::String(default.to_string()),
                });
                out.push(OptionEntry { name: supported_key, kind: Kind::Texts, default: strings_value(supported) });
            }
        }
    }
}

pub(crate) fn option_entries(specs: &[OptionSpec]) -> Vec<OptionEntry> {
    let mut entries = Vec::with_capacity(specs.len());
    for &spec in specs {
        spec.push_entries(&mut entries);
    }
    entries
}

pub(crate) const OPTION_TYPES: &str = "\"integer\", \"boolean\", \"string\" or \"strings\"";

#[derive(Clone)]
pub(crate) struct DeclaredOption {
    pub name: String,
    pub kind: Option<Kind<'static>>,
}

impl Kind<'static> {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text {
            "integer" => Some(Self::Integer),
            "boolean" => Some(Self::Boolean),
            "string" => Some(Self::Text),
            "strings" => Some(Self::Texts),
            _ => None,
        }
    }
}

impl Kind<'_> {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Integer => "integer",
            Self::Boolean => "boolean",
            Self::Text | Self::Style { .. } => "string",
            Self::Texts | Self::TextOrTexts => "strings",
        }
    }

    pub(crate) fn refused(self, key: &str, value: &toml::Value) -> Option<String> {
        (!self.accepts(value)).then(|| self.refusal(key, value))
    }

    fn accepts(self, value: &toml::Value) -> bool {
        match (self, value) {
            (Self::Integer, toml::Value::Integer(number)) => *number >= 0,
            (Self::Boolean, toml::Value::Boolean(_)) | (Self::Text | Self::TextOrTexts, toml::Value::String(_)) => true,
            (Self::Texts | Self::TextOrTexts, toml::Value::Array(items)) => items.iter().all(toml::Value::is_str),
            (Self::Style { supported, .. }, toml::Value::String(text)) => supported.contains(&text.as_str()),
            _ => false,
        }
    }

    fn refusal(self, key: &str, value: &toml::Value) -> String {
        let value = crate::todo::value(value);
        let takes = match self {
            Self::Integer => "a whole number, 0 or more",
            Self::Boolean => "true or false",
            Self::Text => "a string",
            Self::Texts => "a list of strings",
            Self::TextOrTexts => "a string or a list of strings",
            Self::Style { supported_key, supported } => {
                return format!("{key} = {value} is not supported; {supported_key} are {}", supported.join(", "));
            }
        };
        format!("{key} = {value} is not supported; {key} takes {takes}")
    }
}

impl Options {
    pub(crate) fn from_values(values: BTreeMap<String, toml::Value>) -> Self {
        Self {
            values,
            #[cfg(test)]
            read: None,
        }
    }

    #[cfg(test)]
    fn record(&self, key: &str, kind: Kind<'_>, default: impl FnOnce() -> toml::Value) {
        let Some(read) = &self.read else { return };
        if let Ok(mut read) = read.lock() {
            if read.iter().any(|known| known.name == key) {
                return;
            }
            read.push(RecordedOption {
                name: key.to_string(),
                kind: RecordedKind::from_kind(kind),
                default: default(),
            });
        }
    }

    pub(crate) fn strings<'a>(&'a self, key: &str, default: &[&'a str]) -> Vec<&'a str> {
        #[cfg(test)]
        self.record(key, Kind::Texts, || strings_value(default));
        match self.values.get(key) {
            Some(toml::Value::Array(items)) => items.iter().filter_map(toml::Value::as_str).collect(),
            _ => default.to_vec(),
        }
    }

    pub(crate) fn string_or_strings<'a>(&'a self, key: &str, default: &[&'a str]) -> Vec<&'a str> {
        #[cfg(test)]
        self.record(key, Kind::TextOrTexts, || strings_value(default));
        match self.values.get(key) {
            Some(toml::Value::String(text)) => vec![text.as_str()],
            Some(toml::Value::Array(items)) => items.iter().filter_map(toml::Value::as_str).collect(),
            _ => default.to_vec(),
        }
    }

    pub(crate) fn string<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        #[cfg(test)]
        self.record(key, Kind::Text, || toml::Value::String(default.to_string()));
        match self.values.get(key) {
            Some(toml::Value::String(text)) => text,
            _ => default,
        }
    }

    pub(crate) fn boolean(&self, key: &str, default: bool) -> bool {
        #[cfg(test)]
        self.record(key, Kind::Boolean, || toml::Value::Boolean(default));
        match self.values.get(key) {
            Some(toml::Value::Boolean(value)) => *value,
            _ => default,
        }
    }

    pub(crate) fn style<'a>(&self, key: &str, supported_key: &str, supported: &[&'a str]) -> &'a str {
        let default = supported[0];
        let _ = supported_key;
        #[cfg(test)]
        {
            self.record(key, Kind::Style { supported_key, supported }, || toml::Value::String(default.to_string()));
            self.record(supported_key, Kind::Texts, || strings_value(supported));
        }
        let found = self
            .values
            .get(key)
            .and_then(toml::Value::as_str)
            .and_then(|text| supported.iter().find(|style| **style == text));
        found.copied().unwrap_or(default)
    }

    pub(crate) fn integer(&self, key: &str, default: usize) -> usize {
        #[cfg(test)]
        self.record(key, Kind::Integer, || toml::Value::Integer(default as i64));
        match self.values.get(key) {
            Some(toml::Value::Integer(value)) if *value >= 0 => *value as usize,
            _ => default,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Examples {
    pub valid: Vec<String>,
    pub invalid: Vec<String>,
    pub fixed: Vec<(String, String)>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExampleTarget {
    pub deployed: bool,
    pub executable: bool,
    pub localized_package: bool,
}

impl ExampleTarget {
    pub(crate) const PLAIN: Self = Self { deployed: false, executable: false, localized_package: false };
}

pub(crate) type StyleExamples = (Vec<(String, toml::Value)>, Examples);

pub(crate) fn style_examples(key: &str, value: &str, valid: Vec<String>, invalid: Vec<String>) -> StyleExamples {
    (
        vec![(key.to_string(), toml::Value::String(value.to_string()))],
        Examples { valid, invalid, ..Examples::default() },
    )
}

#[derive(Default)]
pub(crate) struct Prepared(pub std::cell::OnceCell<Box<dyn std::any::Any>>);

impl Clone for Prepared {
    fn clone(&self) -> Self {
        Self::default()
    }
}

pub(crate) struct Reporter<'a> {
    pub norm: &'a str,
    pub severity: Severity,
    pub findings: Vec<Finding>,
    pub pending: Vec<Pending>,
    pub names: String,
    pub shapes: Vec<Shape>,
    pub index: Option<&'a crate::module::Index>,
    pub deferred: bool,
    pub prepared: Option<&'a Prepared>,
    pub resources: Option<&'a crate::resources::ResourceCache>,
}

pub(crate) struct Shape {
    pub norm: &'static str,
    pub severity: Severity,
    pub message: fn(&str, &Options) -> String,
    pub insert: Option<&'static str>,
}

pub(crate) struct Pending {
    pub start: u32,
    pub end: u32,
    pub name: (u32, u32),
    pub shape: u32,
    pub check: Check,
}

fn offset(at: u32) -> usize {
    usize::try_from(at).unwrap_or(usize::MAX)
}

fn narrow(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

impl Pending {
    pub(crate) fn start(&self) -> usize {
        offset(self.start)
    }

    pub(crate) fn end(&self) -> usize {
        offset(self.end)
    }

    pub(crate) fn shape(&self) -> usize {
        offset(self.shape)
    }

    pub(crate) fn norm(&self, shapes: &[Shape]) -> &'static str {
        shapes[self.shape()].norm
    }

    pub(crate) fn name<'a>(&self, names: &'a str) -> &'a str {
        &names[offset(self.name.0)..offset(self.name.1)]
    }

    pub(crate) fn finding(&self, shapes: &[Shape], names: &str, options: &Options) -> Finding {
        let shape = &shapes[self.shape()];
        let (start, end) = (self.start(), self.end());
        Finding {
            norm: shape.norm.to_string(),
            severity: shape.severity,
            start,
            end,
            message: (shape.message)(self.name(names), options),
            fix: shape.insert.map(|text| vec![Edit { start: end, end, text: text.to_string() }]).unwrap_or_default(),
            measured: Vec::new(),
            unless: None,
        }
    }
}

impl<'a> Reporter<'a> {
    pub(crate) fn new(norm: &'a str, severity: Severity) -> Self {
        Reporter {
            norm,
            severity,
            findings: Vec::new(),
            pending: Vec::new(),
            names: String::new(),
            shapes: Vec::new(),
            index: None,
            deferred: false,
            prepared: None,
            resources: None,
        }
    }

    pub(crate) fn report_pending(
        &mut self,
        (start, end): (usize, usize),
        name: &str,
        check: Check,
        message: fn(&str, &Options) -> String,
        insert: Option<&'static str>,
    ) {
        let from = self.names.len();
        self.names.push_str(name);
        let name = (narrow(from), narrow(self.names.len()));
        let shape = self
            .shapes
            .iter()
            .position(|shape| std::ptr::fn_addr_eq(shape.message, message) && shape.insert == insert)
            .unwrap_or_else(|| {
                self.shapes.push(Shape { norm: "", severity: self.severity, message, insert });
                self.shapes.len() - 1
            });
        self.pending.push(Pending { start: narrow(start), end: narrow(end), name, shape: narrow(shape), check });
    }

    pub(crate) fn report(&mut self, start: usize, end: usize, message: impl Into<String>) {
        self.report_with_fix(start, end, message, Vec::new());
    }

    pub(crate) fn report_with_fix(&mut self, start: usize, end: usize, message: impl Into<String>, fix: Vec<Edit>) {
        self.findings.push(Finding {
            norm: self.norm.to_string(),
            severity: self.severity,
            start,
            end,
            message: message.into(),
            fix,
            measured: Vec::new(),
            unless: None,
        });
    }

    pub(crate) fn unless(&mut self, query: Query) {
        if let Some(finding) = self.findings.last_mut() {
            finding.unless = Some(match finding.unless.take() {
                Some(earlier) => Query::Either(Box::new(earlier), Box::new(query)),
                None => query,
            });
        }
    }

    pub(crate) fn report_measured(&mut self, start: usize, end: usize, message: impl Into<String>, measured: Measured) {
        self.report(start, end, message);
        self.also_measured(measured);
    }

    pub(crate) fn also_measured(&mut self, measured: Measured) {
        if let Some(finding) = self.findings.last_mut() {
            finding.measured.push(measured);
        }
    }
}

pub(crate) trait Norm {
    fn id(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn known_problems(&self) -> &'static [&'static str] {
        &[]
    }
    fn scan_needs(&self) -> ScanNeeds {
        ScanNeeds::NONE
    }
    // A norm whose findings and fixes depend on its own file alone is left out of the context
    // pass; any other norm stays in it, since its queries or errors can change which
    // dependencies are read and which diagnostics are shown.
    fn file_local(&self) -> bool {
        false
    }
    fn references(&self) -> &'static [&'static str] {
        &[]
    }
    fn profile(&self) -> Profile {
        Profile::BuiltIn
    }
    fn source(&self) -> Source {
        Source::Skill
    }
    fn group(&self) -> Option<Group> {
        None
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn autocorrect(&self) -> Autocorrect {
        Autocorrect::None
    }
    fn url(&self) -> Option<&'static str> {
        None
    }
    fn default_include(&self) -> Vec<String> {
        Vec::new()
    }
    fn default_exclude(&self) -> Vec<String> {
        Vec::new()
    }
    fn on_by_default(&self) -> bool {
        true
    }
    fn pending(&self) -> bool {
        false
    }
    fn check(&self, file: &SourceFile, options: &Options, reporter: &mut Reporter) -> Result<(), String>;
    fn examples(&self) -> Examples;
    fn example_isolation(&self) -> Option<&'static str> {
        None
    }
    fn example_headers(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
    fn example_target(&self) -> ExampleTarget {
        ExampleTarget::PLAIN
    }
    fn example_conformances(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
    fn style_examples(&self) -> Vec<StyleExamples> {
        Vec::new()
    }
    fn options(&self) -> &'static [OptionSpec] {
        &[]
    }
    fn validate_options(&self, _options: &Options) -> Result<(), String> {
        Ok(())
    }
    fn declared_options(&self) -> Option<Vec<DeclaredOption>> {
        None
    }
}

macro_rules! norm_meta {
    ($(,)?) => {};
    (id: $value:expr $(, $($rest:tt)*)?) => {
        fn id(&self) -> &'static str {
            $value
        }
        $(norm_meta! { $($rest)* })?
    };
    (description: $value:expr $(, $($rest:tt)*)?) => {
        fn description(&self) -> &'static str {
            $value
        }
        $(norm_meta! { $($rest)* })?
    };
    (known_problems: $value:expr $(, $($rest:tt)*)?) => {
        fn known_problems(&self) -> &'static [&'static str] {
            $value
        }
        $(norm_meta! { $($rest)* })?
    };
    (scan_needs: $value:expr $(, $($rest:tt)*)?) => {
        fn scan_needs(&self) -> $crate::module::ScanNeeds {
            $value
        }
        $(norm_meta! { $($rest)* })?
    };
    (file_local: $value:expr $(, $($rest:tt)*)?) => {
        fn file_local(&self) -> bool {
            $value
        }
        $(norm_meta! { $($rest)* })?
    };
    (references: $value:expr $(, $($rest:tt)*)?) => {
        fn references(&self) -> &'static [&'static str] {
            $value
        }
        $(norm_meta! { $($rest)* })?
    };
    (source: $value:ident $(, $($rest:tt)*)?) => {
        fn source(&self) -> $crate::norm::Source {
            $crate::norm::Source::$value
        }
        $(norm_meta! { $($rest)* })?
    };
    (group: $value:ident $(, $($rest:tt)*)?) => {
        fn group(&self) -> Option<$crate::norm::Group> {
            Some($crate::norm::Group::$value)
        }
        $(norm_meta! { $($rest)* })?
    };
    (severity: $value:ident $(, $($rest:tt)*)?) => {
        fn default_severity(&self) -> $crate::norm::Severity {
            $crate::norm::Severity::$value
        }
        $(norm_meta! { $($rest)* })?
    };
    (autocorrect: $value:ident $(, $($rest:tt)*)?) => {
        fn autocorrect(&self) -> $crate::norm::Autocorrect {
            $crate::norm::Autocorrect::$value
        }
        $(norm_meta! { $($rest)* })?
    };
    (on_by_default: $value:expr $(, $($rest:tt)*)?) => {
        fn on_by_default(&self) -> bool {
            $value
        }
        $(norm_meta! { $($rest)* })?
    };
    (example_isolation: $value:expr $(, $($rest:tt)*)?) => {
        fn example_isolation(&self) -> Option<&'static str> {
            Some($value)
        }
        $(norm_meta! { $($rest)* })?
    };
    (example_headers: $value:expr $(, $($rest:tt)*)?) => {
        fn example_headers(&self) -> &'static [(&'static str, &'static str)] {
            $value
        }
        $(norm_meta! { $($rest)* })?
    };
    (example_target: $value:expr $(, $($rest:tt)*)?) => {
        fn example_target(&self) -> $crate::norm::ExampleTarget {
            $value
        }
        $(norm_meta! { $($rest)* })?
    };
    (example_conformances: $value:expr $(, $($rest:tt)*)?) => {
        fn example_conformances(&self) -> &'static [(&'static str, &'static str)] {
            $value
        }
        $(norm_meta! { $($rest)* })?
    };
    (options: $value:expr $(, $($rest:tt)*)?) => {
        fn options(&self) -> &'static [$crate::norm::OptionSpec] {
            const { $value }
        }
        $(norm_meta! { $($rest)* })?
    };
}
