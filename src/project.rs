use crate::syntax::{LanguageMode, SourceFile, TokenKind};
use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Target {
    pub(crate) name: String,
    pub(crate) isolation: Option<String>,
    pub(crate) isolation_unsettled: bool,
    pub(crate) swift_version: Option<String>,
    pub(crate) swift_versions: Vec<String>,
    pub(crate) uses: Vec<String>,
    pub(crate) exports: Vec<String>,
    pub(crate) kind: TargetKind,
    pub(crate) package_default_localization: Option<Arc<str>>,
    pub(crate) has_package_resources: bool,
    pub(crate) deployment: Deployment,
    pub(crate) tools_version: Option<Version>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum TargetKind {
    #[default]
    Unknown,
    Library,
    Executable,
    Test,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Version([u16; 3]);

impl Version {
    pub(crate) const fn new(major: u16, minor: u16) -> Self {
        Self([major, minor, 0])
    }

    pub(crate) const fn with_patch(mut self, patch: u16) -> Self {
        self.0[2] = patch;
        self
    }

    fn parse(text: &str, separator: char) -> Option<Self> {
        let mut parts = text.split(separator);
        let number = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit()).then(|| part.parse().ok()).flatten();
        let major = number(parts.next()?)?;
        let minor = parts.next().map_or(Some(0), number)?;
        let patch = parts.next().map_or(Some(0), number)?;
        parts.next().is_none().then_some(Self::new(major, minor).with_patch(patch))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DeploymentTarget {
    // A known minimum still rules out an API when another configuration is unresolved.
    pub(crate) minimum: Option<Version>,
    pub(crate) unresolved: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Deployment(Option<Arc<Deployments>>);

impl Deployment {
    pub(crate) fn current_mac() -> Self {
        let mut deployments = Deployments::default();
        deployments.note(Family::MacOs, Some(Version::new(999, 0)));
        deployments.finish()
    }

    pub(crate) fn platforms(&self) -> impl Iterator<Item = (Family, DeploymentTarget)> + '_ {
        self.0.iter().flat_map(|deployment| {
            Family::ALL.into_iter().filter_map(|family| deployment.targets[family as usize].map(|v| (family, v)))
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Deployments {
    targets: [Option<DeploymentTarget>; Family::ALL.len()],
    unknown_platforms: bool,
}

impl Deployments {
    fn note(&mut self, family: Family, version: Option<Version>) {
        let target = self.targets[family as usize].get_or_insert_with(DeploymentTarget::default);
        if let Some(version) = version {
            target.minimum = Some(target.minimum.map_or(version, |known| known.min(version)));
        } else {
            target.unresolved = true;
        }
    }

    fn finish(self) -> Deployment {
        Deployment(self.targets.iter().any(Option::is_some).then(|| Arc::new(self)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Introduced([Option<Version>; Family::ALL.len()]);

#[allow(dead_code, reason = "deployment thresholds are supplied by availability-aware norms")]
impl Introduced {
    /// Sets the four original Apple platform thresholds. visionOS defaults to 1.0.
    pub(crate) const fn new(macos: Version, ios: Version, tvos: Version, watchos: Version) -> Self {
        Self([Some(macos), Some(ios), Some(tvos), Some(watchos), Some(Version::new(1, 0)), None])
    }

    pub(crate) const fn with_platform(mut self, family: Family, version: Version) -> Self {
        self.0[family as usize] = Some(version);
        self
    }

    pub(crate) fn judge(self, deployment: &Deployment) -> Option<bool> {
        let mut unknown = deployment.0.as_ref().is_none_or(|deployment| deployment.unknown_platforms);
        for (family, target) in deployment.platforms() {
            match (self.0[family as usize], target.minimum) {
                (Some(introduced), Some(minimum)) if minimum < introduced => return Some(false),
                (Some(_), Some(_)) => unknown |= target.unresolved,
                _ => unknown = true,
            }
        }
        (!unknown).then_some(true)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct PackageTarget {
    target: Target,
    path: Option<String>,
    settings: Option<String>,
    bare_slash_regex: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Family {
    MacOs,
    Ios,
    TvOs,
    WatchOs,
    VisionOs,
    Catalyst,
}

impl Family {
    pub(crate) const ALL: [Family; 6] =
        [Family::MacOs, Family::Ios, Family::TvOs, Family::WatchOs, Family::VisionOs, Family::Catalyst];

    fn bit(self) -> u8 {
        1 << self as u8
    }

    fn of_platform(name: &str) -> Option<Self> {
        match name {
            "macOS" => Some(Self::MacOs),
            "iOS" => Some(Self::Ios),
            "tvOS" => Some(Self::TvOs),
            "watchOS" => Some(Self::WatchOs),
            "visionOS" => Some(Self::VisionOs),
            "macCatalyst" => Some(Self::Catalyst),
            _ => None,
        }
    }

    fn of_sdk(name: &str) -> Option<Self> {
        match name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') {
            "macosx" => Some(Self::MacOs),
            "iphoneos" | "iphonesimulator" => Some(Self::Ios),
            "appletvos" | "appletvsimulator" => Some(Self::TvOs),
            "watchos" | "watchsimulator" => Some(Self::WatchOs),
            "xros" | "xrsimulator" => Some(Self::VisionOs),
            _ => None,
        }
    }

    fn deployment_key(self) -> Option<&'static str> {
        match self {
            Self::MacOs => Some("MACOSX_DEPLOYMENT_TARGET"),
            Self::Ios => Some("IPHONEOS_DEPLOYMENT_TARGET"),
            Self::TvOs => Some("TVOS_DEPLOYMENT_TARGET"),
            Self::WatchOs => Some("WATCHOS_DEPLOYMENT_TARGET"),
            Self::VisionOs => Some("XROS_DEPLOYMENT_TARGET"),
            Self::Catalyst => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Platforms(u8);

impl Platforms {
    pub(crate) fn contains(self, family: Family) -> bool {
        self.0 & family.bit() != 0
    }

    pub(crate) fn add(&mut self, family: Family) {
        self.0 |= family.bit();
    }

    pub(crate) fn merge(&mut self, other: Platforms) {
        self.0 |= other.0;
    }

    #[cfg(test)]
    pub(crate) fn of(family: Family) -> Platforms {
        Platforms(family.bit())
    }

    pub(crate) fn of_xcode(text: &str) -> Platforms {
        let mut platforms = Platforms::default();
        for key in ["SDKROOT = ", "SUPPORTED_PLATFORMS = "] {
            for part in text.split(key).skip(1) {
                let value = part.split(';').next().unwrap_or("");
                platforms.add_sdks(Some(value.trim_matches('"')));
            }
        }
        platforms
    }

    fn add_sdks(&mut self, text: Option<&str>) {
        for family in text.into_iter().flat_map(str::split_whitespace).filter_map(Family::of_sdk) {
            self.add(family);
        }
    }

    fn add_platforms(&mut self, file: &SourceFile, code: &[u32]) {
        let Some(&open) = code.first().filter(|&&open| file.code_text(open) == "[") else { return };
        let end = file.code_closing(open).map_or(code.len(), |close| code.partition_point(|&token| token < close));
        for at in 1..end.saturating_sub(1) {
            if file.code_text(code[at]) == "."
                && let Some(family) = Family::of_platform(file.code_text(code[at + 1]))
            {
                self.add(family);
            }
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Package {
    targets: Vec<PackageTarget>,
    pub(crate) platforms: Platforms,
    deployment: Deployment,
    tools_version: Option<Version>,
    pub(crate) swift_version: Option<String>,
    pub(crate) unattributed_versions: Vec<Option<String>>,
    pub(crate) unattributed_regex: bool,
    pub(crate) local: Vec<String>,
    products: Vec<(String, Vec<String>)>,
}

const TARGET_KINDS: [&str; 5] = ["target", "executableTarget", "testTarget", "macro", "plugin"];

const REGEX_FEATURE: &str = "BareSlashRegexLiterals";

fn either_regex(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    match (a, b) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (Some(false), Some(false)) => Some(false),
        _ => None,
    }
}

fn enables_bare_slash_regex(file: &SourceFile, code: &[u32], at: usize) -> bool {
    match literal(file, code[at]) {
        Some("-enable-bare-slash-regex") => true,
        Some(REGEX_FEATURE) => {
            let mut before = at;
            while before > 0 {
                before -= 1;
                let token = code[before];
                if file.code_text(token) == "," || literal(file, token) == Some("-Xfrontend") {
                    continue;
                }
                return match literal(file, token) {
                    Some(flag) => matches!(flag, "-enable-upcoming-feature" | "-enable-experimental-feature"),
                    None => {
                        file.code_text(token) == "("
                            && before > 0
                            && matches!(
                                file.code_text(code[before - 1]),
                                "enableUpcomingFeature" | "enableExperimentalFeature"
                            )
                    }
                };
            }
            false
        }
        _ => false,
    }
}

fn regex_setting(file: &SourceFile, code: &[u32], at: usize, ifs: usize) -> Option<Option<bool>> {
    if !enables_bare_slash_regex(file, code, at) {
        return None;
    }
    if ifs > 0 {
        return Some(None);
    }
    let mut depth = 0usize;
    let mut call = None;
    for index in (0..at).rev() {
        match file.code_text(code[index]) {
            ")" | "]" | "}" => depth += 1,
            "(" | "[" | "{" if depth > 0 => depth -= 1,
            "(" => {
                call = Some(index);
                break;
            }
            "{" => break,
            _ => {}
        }
    }
    let Some(open) = call else { return Some(Some(true)) };
    let end = file.code_closing(code[open]).map_or(code.len(), |close| code.partition_point(|&token| token < close));
    let conditional = (at + 1..end).any(|inner| file.code_text(code[inner]) == "when");
    Some(if conditional { None } else { Some(true) })
}

fn initializer_name<'f>(file: &'f SourceFile, code: &[u32], at: usize) -> Option<&'f str> {
    let text = |index: usize| file.code_text(code[index]);
    let mut depth = 0usize;
    let mut index = at;
    while index > 0 {
        index -= 1;
        match text(index) {
            ")" | "]" | "}" => depth += 1,
            "(" | "[" | "{" if depth > 0 => depth -= 1,
            "{" => return None,
            "[" if index > 0 && text(index - 1) == "=" => {
                let assign = index - 1;
                let keyword = (assign.saturating_sub(12)..assign).rev().find(|&k| matches!(text(k), "let" | "var"))?;
                let annotated = keyword + 2 < assign && text(keyword + 2) == ":";
                return (keyword + 2 == assign || annotated).then(|| text(keyword + 1));
            }
            _ => {}
        }
    }
    None
}

fn literal(file: &SourceFile, token: u32) -> Option<&str> {
    let text = file.code_text(token);
    if file.code_token(token).kind != TokenKind::String || text.contains("\\(") {
        return None;
    }
    text.strip_prefix('"')?.strip_suffix('"')
}

fn enclosed<'a>(file: &SourceFile, code: &'a [u32]) -> Option<(&'a [u32], &'a [u32])> {
    let close = file.code_closing(*code.first()?)?;
    let end = code.partition_point(|&token| token < close);
    (code.get(end) == Some(&close)).then(|| (&code[1..end], &code[end + 1..]))
}

fn package_default_localization<'a>(file: &'a SourceFile, call: &[u32]) -> Option<&'a str> {
    let (mut arguments, _) = enclosed(file, call)?;
    let mut start_of_argument = true;
    while let [token, rest @ ..] = arguments {
        let text = file.code_text(*token);
        if start_of_argument && text == "defaultLocalization" {
            let [colon, value, after @ ..] = rest else { return None };
            if file.code_text(*colon) == ":" && after.first().is_none_or(|&token| file.code_text(token) == ",") {
                return literal(file, *value).filter(|value| !value.is_empty());
            }
        }
        start_of_argument = text == ",";
        arguments = enclosed(file, arguments).map_or(rest, |(_, after)| after);
    }
    None
}

fn package_deployment(file: &SourceFile, call: &[u32], deployment: &mut Deployments) -> Option<()> {
    let (mut arguments, _) = enclosed(file, call)?;
    let is = |code: &[u32], expected| code.first().is_some_and(|&token| file.code_text(token) == expected);
    while let [label, colon, rest @ ..] = arguments {
        if file.code_text(*label) == "platforms" && file.code_text(*colon) == ":" {
            if !is(rest, "[") {
                return None;
            }
            let (entries, after) = enclosed(file, rest)?;
            if entries.is_empty() || (!after.is_empty() && !is(after, ",")) {
                return None;
            }
            let mut entries = entries;
            while let [dot, name, call @ ..] = entries {
                if file.code_text(*dot) != "." || !is(call, "(") {
                    return None;
                }
                let (argument, after) = enclosed(file, call)?;
                if let Some(family) = Family::of_platform(file.code_text(*name)) {
                    let version = match argument {
                        [dot, version] if file.code_text(*dot) == "." => {
                            file.code_text(*version).strip_prefix('v').and_then(|version| Version::parse(version, '_'))
                        }
                        [token] => literal(file, *token).and_then(|version| Version::parse(version, '.')),
                        _ => None,
                    };
                    deployment.note(family, version);
                } else {
                    deployment.unknown_platforms = true;
                }
                entries = if is(after, ",") { &after[1..] } else { after };
                if !after.is_empty() && !is(after, ",") {
                    return None;
                }
            }
            return entries.is_empty().then_some(());
        }
        arguments = enclosed(file, arguments).map_or(&arguments[1..], |(_, after)| after);
    }
    None
}

fn string_literals(file: &SourceFile, code: &[u32]) -> Vec<String> {
    let mut found = Vec::new();
    let mut nested = 0usize;
    for &token in code {
        match file.code_text(token) {
            "[" | "(" => nested += 1,
            "]" | ")" => {
                nested = nested.saturating_sub(1);
                if nested == 0 {
                    break;
                }
            }
            _ => found.extend(literal(file, token).map(str::to_string)),
        }
    }
    found
}

fn language_version(file: &SourceFile, code: &[u32]) -> Option<String> {
    let text = |at: usize| code.get(at).map(|&token| file.code_text(token));
    match (text(0), text(1), text(2)) {
        (Some("."), Some("version"), Some("(")) => {
            code.get(3).and_then(|&token| literal(file, token)).map(str::to_string)
        }
        (Some("."), Some(version), _) => Some(version.trim_start_matches('v').replace('_', ".")),
        _ => None,
    }
}

pub(crate) fn major(version: &str) -> Option<u64> {
    let version = version.trim().trim_start_matches('v');
    version[..version.find(|c: char| !c.is_ascii_digit()).unwrap_or(version.len())].parse().ok()
}

fn tools_major(text: &str) -> Option<u64> {
    let line = text.trim_start_matches('\u{feff}').lines().next()?;
    major(line.split("swift-tools-version:").nth(1)?)
}

fn tools_version(text: &str) -> Option<Version> {
    let line = text.trim_start_matches('\u{feff}').lines().next()?;
    let written = line.split("swift-tools-version:").nth(1)?.trim();
    let end = written.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(written.len());
    Version::parse(&written[..end], '.')
}

pub(crate) fn mode_of_major(major: u64) -> LanguageMode {
    if major >= 6 { LanguageMode::Swift6 } else { LanguageMode::Swift5 }
}

pub(crate) fn with_regex(mode: LanguageMode, bare_slash_regex: Option<bool>) -> Option<LanguageMode> {
    match (mode, bare_slash_regex) {
        (LanguageMode::Swift5, Some(true)) => Some(LanguageMode::Swift5BareSlashRegex),
        (LanguageMode::Swift5, None) => None,
        (mode, _) => Some(mode),
    }
}

pub(crate) fn manifest_mode(path: &str, text: &str) -> Option<LanguageMode> {
    if path.rsplit('/').next() != Some("Package.swift") {
        return None;
    }
    tools_major(text).map(mode_of_major)
}

pub(crate) fn read_version_manifests<'a>(
    directory: &Path,
    names: impl Iterator<Item = &'a std::ffi::OsStr>,
) -> Vec<Package> {
    names
        .filter(|name| name.to_str().is_some_and(|name| name.starts_with("Package@swift-") && name.ends_with(".swift")))
        .filter_map(|name| {
            let text = std::fs::read_to_string(directory.join(name)).ok()?;
            Some(Package::read(&SourceFile::parse("Package.swift", text)))
        })
        .collect()
}

pub(crate) fn read_version_manifests_in(directory: &Path) -> Vec<Package> {
    let Ok(entries) = std::fs::read_dir(directory) else { return Vec::new() };
    let names: Vec<std::ffi::OsString> = entries.flatten().map(|entry| entry.file_name()).collect();
    read_version_manifests(directory, names.iter().map(std::ffi::OsString::as_os_str))
}

fn newest_version(file: &SourceFile, code: &[u32]) -> Option<String> {
    let &open = code.first()?;
    if file.code_text(open) != "[" {
        return None;
    }
    let end = file.code_closing(open).map_or(code.len(), |close| code.partition_point(|&token| token < close));
    let mut newest: Option<String> = None;
    let mut depth = 0usize;
    let mut start = 1;
    for at in 1..=end {
        let text = code.get(at).filter(|_| at < end).map_or(",", |&token| file.code_text(token));
        match text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            "," if depth == 0 => {
                if let Some(version) = language_version(file, &code[start..at])
                    && newest.as_deref().is_none_or(|newest| major(&version) > major(newest))
                {
                    newest = Some(version);
                }
                start = at + 1;
            }
            _ => {}
        }
    }
    newest
}

impl Package {
    pub(crate) fn read(file: &SourceFile) -> Self {
        let code = &file.code;
        let text = |at: usize| file.code_text(code[at]);
        let tools = tools_major(&file.text).map(|major| major.to_string());
        let mut package_version = None;
        let mut default_localization = None;
        let mut targets = Vec::new();
        let mut unattributed_versions = Vec::new();
        let mut platforms = Platforms::default();
        let mut deployment = Deployments::default();
        for at in 0..code.len().saturating_sub(2) {
            if text(at) == "platforms" && text(at + 1) == ":" {
                platforms.add_platforms(file, &code[at + 2..]);
            }
            if text(at) == "Package" && text(at + 1) == "(" {
                let call = &code[at + 1..];
                default_localization = default_localization.or_else(|| package_default_localization(file, call));
                if package_deployment(file, call, &mut deployment).is_none() {
                    deployment.unknown_platforms = true;
                }
            }
        }
        let mut local = Vec::new();
        let mut products = Vec::new();
        let mut variables: HashMap<&str, Option<bool>> = HashMap::new();
        let mut unattributed_regex = false;
        let mut ifs = 0usize;
        let mut at = 0;
        while at + 2 < code.len() {
            match text(at) {
                "#if" => ifs += 1,
                "#endif" => ifs = ifs.saturating_sub(1),
                _ => {}
            }
            if let Some(setting) = regex_setting(file, code, at, ifs) {
                match initializer_name(file, code, at) {
                    Some(name) => {
                        let known = variables.entry(name).or_insert(Some(false));
                        *known = either_regex(*known, setting);
                    }
                    None => unattributed_regex = true,
                }
            }
            if text(at) == "."
                && matches!(text(at + 1), "swiftLanguageMode" | "swiftLanguageVersion")
                && text(at + 2) == "("
            {
                unattributed_versions.push(language_version(file, &code[at + 3..]));
            }
            if package_version.is_none()
                && matches!(text(at), "swiftLanguageModes" | "swiftLanguageVersions")
                && text(at + 1) == ":"
            {
                package_version = newest_version(file, &code[at + 2..]);
            }
            let close = file.code_closing(code[at + 2]);
            if text(at) == "."
                && text(at + 1) == "package"
                && text(at + 2) == "("
                && let Some(close) = close
            {
                let end = code.partition_point(|&token| token < close);
                for inner in at + 3..end.saturating_sub(1) {
                    if text(inner) == "path"
                        && text(inner + 1) == ":"
                        && let Some(value) = literal(file, code[inner + 2])
                    {
                        local.push(value.to_string());
                    }
                }
            }
            if text(at) == "."
                && matches!(text(at + 1), "library" | "executable" | "plugin")
                && text(at + 2) == "("
                && let Some(close) = close
            {
                let end = code.partition_point(|&token| token < close);
                let mut name = None;
                let mut members = Vec::new();
                for inner in at + 3..end.saturating_sub(1) {
                    if text(inner) == "name" && text(inner + 1) == ":" && name.is_none() {
                        name = literal(file, code[inner + 2]).map(str::to_string);
                    }
                    if text(inner) == "targets" && text(inner + 1) == ":" && text(inner + 2) == "[" {
                        members = string_literals(file, &code[inner + 2..]);
                    }
                }
                products.extend(name.map(|name| (name, members)));
            }
            if text(at) == "."
                && TARGET_KINDS.contains(&text(at + 1))
                && text(at + 2) == "("
                && let Some(close) = close
            {
                let end = code.partition_point(|&token| token < close);
                targets.push(Self::target(file, text(at + 1), &code[at + 3..end], &mut unattributed_versions));
                at = end;
                continue;
            }
            at += 1;
        }
        let swift_version = package_version.or(tools);
        let default_localization = default_localization.map(Arc::<str>::from);
        for target in &mut targets {
            target.target.package_default_localization.clone_from(&default_localization);
            if target.target.swift_version.is_none() {
                target.target.swift_version.clone_from(&swift_version);
            }
            if let Some(&shared) = target.settings.as_deref().and_then(|name| variables.get(name)) {
                target.bare_slash_regex = either_regex(target.bare_slash_regex, shared);
            }
        }
        Self {
            targets,
            platforms,
            deployment: deployment.finish(),
            tools_version: tools_version(&file.text),
            swift_version,
            unattributed_versions,
            unattributed_regex,
            local,
            products,
        }
    }

    fn target_mode(&self, target: &PackageTarget) -> LanguageMode {
        let version = |version: Option<&str>| version.and_then(major).map(mode_of_major);
        let Some(mode) = version(target.target.swift_version.as_deref()) else { return LanguageMode::Unknown };
        if self.unattributed_versions.iter().any(|unattributed| version(unattributed.as_deref()) != Some(mode)) {
            return LanguageMode::Unknown;
        }
        let regex = target.bare_slash_regex.filter(|&on| on || !self.unattributed_regex);
        with_regex(mode, regex).unwrap_or(LanguageMode::Unknown)
    }

    pub(crate) fn target_modes(&self) -> impl Iterator<Item = LanguageMode> + '_ {
        self.targets.iter().map(|target| self.target_mode(target))
    }

    pub(crate) fn exported(&self) -> Vec<String> {
        let targets = self.targets().filter(|target| target.kind != TargetKind::Test).map(|target| target.name.clone());
        self.products.iter().map(|(name, _)| name.clone()).chain(targets).collect()
    }

    pub(crate) fn uses(&self) -> Vec<String> {
        self.targets().filter(|target| target.kind != TargetKind::Test).flat_map(|target| target.uses.clone()).collect()
    }

    pub(crate) fn targets(&self) -> impl Iterator<Item = &Target> {
        self.targets.iter().map(|target| &target.target)
    }

    pub(crate) fn library_folders(&self, directory: &str) -> Vec<String> {
        let base = folder(directory);
        let mut folders = Vec::new();
        for PackageTarget { target, path, .. } in &self.targets {
            if target.kind == TargetKind::Test {
                continue;
            }
            match path {
                Some(path) => folders.extend(join(directory, path)),
                None => folders.extend(
                    ["Sources", "Source", "src", "srcs", "Plugins"]
                        .iter()
                        .map(|root| format!("{base}{root}/{}", target.name)),
                ),
            }
        }
        folders
    }

    fn target(
        file: &SourceFile,
        kind: &str,
        code: &[u32],
        unattributed_versions: &mut Vec<Option<String>>,
    ) -> PackageTarget {
        let text = |at: usize| code.get(at).map_or("", |&token| file.code_text(token));
        let mut target = PackageTarget::default();
        target.target.kind = match kind {
            "target" => TargetKind::Library,
            "executableTarget" => TargetKind::Executable,
            "testTarget" => TargetKind::Test,
            _ => TargetKind::Unknown,
        };
        target.bare_slash_regex = Some(false);
        let mut depth = 0usize;
        let mut ifs = 0usize;
        for at in 0..code.len() {
            if let Some(setting) = regex_setting(file, code, at, ifs) {
                target.bare_slash_regex = either_regex(target.bare_slash_regex, setting);
            }
            match text(at) {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                "#if" => ifs += 1,
                "#endif" => ifs = ifs.saturating_sub(1),
                "swiftSettings" if depth == 0 && text(at + 1) == ":" && text(at + 2) != "[" => {
                    target.settings = code.get(at + 2).map(|&token| file.code_text(token).to_string());
                }
                label @ ("name" | "path") if depth == 0 && text(at + 1) == ":" => {
                    let value = code.get(at + 2).and_then(|&token| literal(file, token)).map(str::to_string);
                    if label == "name" {
                        target.target.name = value.unwrap_or_default();
                    } else {
                        target.path = value;
                    }
                }
                "dependencies" if depth == 0 && text(at + 1) == ":" && text(at + 2) == "[" => {
                    target.target.uses.extend(string_literals(file, &code[at + 2..]));
                }
                "resources" if depth == 0 && text(at + 1) == ":" && text(at + 2) == "[" => {
                    target.target.has_package_resources =
                        enclosed(file, &code[at + 2..]).is_some_and(|(items, after)| {
                            !items.is_empty() && after.first().is_none_or(|&token| file.code_text(token) == ",")
                        });
                }
                "defaultIsolation" if text(at + 1) == "(" => {
                    target.target.isolation =
                        Some(if text(at + 2) == "nil" { "nonisolated" } else { text(at + 2) }.to_string());
                }
                "swiftLanguageMode" | "swiftLanguageVersion" if text(at + 1) == "(" => {
                    target.target.swift_version = language_version(file, &code[at + 2..]);
                    if target.target.swift_version.is_none() {
                        unattributed_versions.push(None);
                    }
                }
                _ if code.get(at).and_then(|&token| literal(file, token)) == Some("-default-isolation") => {
                    target.target.isolation =
                        code.get(at + 2).and_then(|&token| literal(file, token)).map(str::to_string);
                }
                _ => {}
            }
        }
        target
    }
}

enum Node<'a> {
    Text(Cow<'a, str>),
    Number(&'a str),
    List(std::ops::Range<usize>),
    Dict(std::ops::Range<usize>),
    Scalar,
}

#[derive(Default)]
struct Document<'a> {
    nodes: Vec<Node<'a>>,
    entries: Vec<(Cow<'a, str>, usize)>,
}

impl Document<'_> {
    fn entries(&self, node: usize) -> &[(Cow<'_, str>, usize)] {
        match &self.nodes[node] {
            Node::Dict(range) | Node::List(range) => &self.entries[range.clone()],
            Node::Text(_) | Node::Number(_) | Node::Scalar => &[],
        }
    }

    fn get(&self, node: usize, key: &str) -> Option<usize> {
        match &self.nodes[node] {
            Node::Dict(range) => self.entries[range.clone()].iter().find(|(name, _)| name == key).map(|&(_, at)| at),
            _ => None,
        }
    }

    fn as_text(&self, node: usize) -> Option<&str> {
        match &self.nodes[node] {
            Node::Text(text) => Some(text),
            _ => None,
        }
    }

    fn text(&self, node: usize, key: &str) -> Option<&str> {
        self.as_text(self.get(node, key)?)
    }

    fn items(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        match &self.nodes[node] {
            Node::List(range) => &self.entries[range.clone()],
            _ => &[],
        }
        .iter()
        .map(|&(_, at)| at)
    }

    fn array(&self, node: usize, key: &str) -> impl Iterator<Item = usize> + '_ {
        self.get(node, key).into_iter().flat_map(|at| self.items(at))
    }

    fn list(&self, node: usize, key: &str) -> impl Iterator<Item = &str> {
        self.array(node, key).filter_map(|at| self.as_text(at))
    }
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

const WORD: [bool; 256] = {
    let mut word = [false; 256];
    let mut byte = 0;
    while byte < 256 {
        let c = byte as u8;
        word[byte] =
            c.is_ascii_alphanumeric() || c >= 0x80 || matches!(c, b'_' | b'$' | b'+' | b'/' | b':' | b'.' | b'-');
        byte += 1;
    }
    word
};

fn find(bytes: &[u8], from: usize, wanted: impl Fn(u8) -> bool) -> usize {
    bytes[from..].iter().position(|&byte| wanted(byte)).map_or(bytes.len(), |at| from + at)
}

impl<'a> Reader<'a> {
    fn skip(&mut self) {
        let bytes = self.text.as_bytes();
        loop {
            self.at = find(bytes, self.at, |byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\r'));
            match bytes.get(self.at..self.at + 2) {
                Some(b"//") => self.at = find(bytes, self.at, |byte| byte == b'\n'),
                Some(b"/*") => {
                    let mut star = find(bytes, self.at + 2, |byte| byte == b'*');
                    while star + 1 < bytes.len() && bytes[star + 1] != b'/' {
                        star = find(bytes, star + 1, |byte| byte == b'*');
                    }
                    if star + 1 >= bytes.len() {
                        return;
                    }
                    self.at = star + 2;
                }
                _ => return,
            }
        }
    }

    fn expect(&mut self, punctuation: u8) -> Result<(), String> {
        self.skip();
        if self.text.as_bytes().get(self.at) == Some(&punctuation) {
            self.at += 1;
            return Ok(());
        }
        Err(format!("expected `{}` at byte {}", char::from(punctuation), self.at))
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip();
        self.text.as_bytes().get(self.at).copied()
    }

    fn string(&mut self) -> Result<Cow<'a, str>, String> {
        self.skip();
        let bytes = self.text.as_bytes();
        if bytes.get(self.at) == Some(&b'"') {
            let start = self.at + 1;
            let mut end = find(bytes, start, |byte| byte == b'"' || byte == b'\\');
            while bytes.get(end) == Some(&b'\\') {
                end = find(bytes, (end + 2).min(bytes.len()), |byte| byte == b'"' || byte == b'\\');
            }
            if end >= bytes.len() {
                return Err(format!("unterminated string at byte {}", self.at));
            }
            self.at = end + 1;
            let raw = &self.text[start..end];
            if !raw.contains('\\') {
                return Ok(Cow::Borrowed(raw));
            }
            let mut text = String::with_capacity(raw.len());
            let mut chars = raw.chars();
            while let Some(c) = chars.next() {
                text.push(match (c, c == '\\') {
                    (_, true) => match chars.next() {
                        Some('n') => '\n',
                        Some('t') => '\t',
                        Some(other) => other,
                        None => break,
                    },
                    (c, false) => c,
                });
            }
            return Ok(Cow::Owned(text));
        }
        let start = self.at;
        let end = find(bytes, start, |byte| !WORD[usize::from(byte)]);
        if end == start {
            return Err(format!("expected a value at byte {}", self.at));
        }
        self.at = end;
        Ok(Cow::Borrowed(&self.text[start..end]))
    }

    fn value(
        &mut self,
        plist: &mut Document<'a>,
        pending: &mut Vec<(Cow<'a, str>, usize)>,
        depth: usize,
    ) -> Result<usize, String> {
        if depth == 128 {
            return Err("property list nesting exceeds 128 levels".to_string());
        }
        let mark = pending.len();
        let node = match self.peek() {
            Some(b'{') => {
                self.expect(b'{')?;
                while self.peek() != Some(b'}') {
                    let key = self.string()?;
                    self.expect(b'=')?;
                    let value = self.value(plist, pending, depth + 1)?;
                    self.expect(b';')?;
                    pending.push((key, value));
                }
                self.expect(b'}')?;
                let start = plist.entries.len();
                plist.entries.extend(pending.drain(mark..));
                Node::Dict(start..plist.entries.len())
            }
            Some(b'(') => {
                self.expect(b'(')?;
                while self.peek() != Some(b')') {
                    let value = self.value(plist, pending, depth + 1)?;
                    pending.push((Cow::Borrowed(""), value));
                    if self.peek() == Some(b',') {
                        self.expect(b',')?;
                    }
                }
                self.expect(b')')?;
                let start = plist.entries.len();
                plist.entries.extend(pending.drain(mark..));
                Node::List(start..plist.entries.len())
            }
            _ => Node::Text(self.string()?),
        };
        plist.nodes.push(node);
        Ok(plist.nodes.len() - 1)
    }

    fn json_hex(&mut self) -> Option<u16> {
        let hex = self.text.get(self.at..self.at + 4)?;
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        self.at += 4;
        u16::from_str_radix(hex, 16).ok()
    }

    fn json_escape(&mut self) -> Option<char> {
        let byte = *self.text.as_bytes().get(self.at)?;
        self.at += 1;
        Some(match byte {
            b'"' | b'\\' | b'/' => char::from(byte),
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let first = self.json_hex()?;
                let mut pair = None;
                if (0xd800..=0xdbff).contains(&first) {
                    self.text.get(self.at..)?.strip_prefix("\\u")?;
                    self.at += 2;
                    pair = Some(self.json_hex()?);
                }
                char::decode_utf16(std::iter::once(first).chain(pair)).next()?.ok()?
            }
            _ => return None,
        })
    }

    fn json_string(&mut self) -> Result<Cow<'a, str>, String> {
        self.expect(b'"')?;
        let mut decoded = None::<String>;
        let bytes = self.text.as_bytes();
        loop {
            let end = find(bytes, self.at, |byte| matches!(byte, b'"' | b'\\' | 0..=31));
            let part = &self.text[self.at..end];
            self.at = end + 1;
            match bytes.get(end) {
                Some(b'"') => {
                    return Ok(decoded.map_or(Cow::Borrowed(part), |mut decoded| {
                        decoded.push_str(part);
                        Cow::Owned(decoded)
                    }));
                }
                Some(b'\\') => {
                    let escaped = self.json_escape().ok_or_else(|| format!("invalid JSON escape at byte {end}"))?;
                    let decoded = decoded.get_or_insert_with(String::new);
                    decoded.push_str(part);
                    decoded.push(escaped);
                }
                _ => return Err(format!("invalid JSON string at byte {end}")),
            }
        }
    }

    fn json_scalar(&mut self) -> Result<Node<'a>, String> {
        let bytes = self.text.as_bytes();
        let start = self.at;
        self.at =
            find(bytes, start, |byte| !matches!(byte, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'+' | b'-'));
        let literal = &self.text[start..self.at];
        if matches!(literal, "true" | "false" | "null") {
            return Ok(Node::Scalar);
        }
        if json_number(literal) {
            return Ok(Node::Number(literal));
        }
        Err(format!("invalid JSON value at byte {start}"))
    }

    fn json_value(
        &mut self,
        document: &mut Document<'a>,
        pending: &mut Vec<(Cow<'a, str>, usize)>,
        depth: usize,
    ) -> Result<usize, String> {
        if depth == 128 {
            return Err("JSON nesting exceeds 128 levels".to_string());
        }
        let node = match self.peek() {
            Some(open @ (b'{' | b'[')) => {
                let object = open == b'{';
                let close = if object { b'}' } else { b']' };
                self.at += 1;
                let mark = pending.len();
                while self.peek() != Some(close) {
                    let key = if object {
                        let key = self.json_string()?;
                        self.expect(b':')?;
                        key
                    } else {
                        Cow::Borrowed("")
                    };
                    let value = self.json_value(document, pending, depth + 1)?;
                    pending.push((key, value));
                    if self.peek() == Some(close) {
                        break;
                    }
                    self.expect(b',')?;
                }
                self.expect(close)?;
                let start = document.entries.len();
                document.entries.extend(pending.drain(mark..));
                let range = start..document.entries.len();
                if object { Node::Dict(range) } else { Node::List(range) }
            }
            Some(b'"') => Node::Text(self.json_string()?),
            _ => self.json_scalar()?,
        };
        document.nodes.push(node);
        Ok(document.nodes.len() - 1)
    }
}

fn json_number(text: &str) -> bool {
    let text = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = text.split_once(['e', 'E']).map_or((text, None), |(left, right)| (left, Some(right)));
    let (integer, fraction) = mantissa.split_once('.').map_or((mantissa, None), |(left, right)| (left, Some(right)));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    digits(integer)
        && (integer.len() == 1 || !integer.starts_with('0'))
        && fraction.is_none_or(digits)
        && exponent.is_none_or(|exponent| digits(exponent.strip_prefix(['+', '-']).unwrap_or(exponent)))
}

fn read_xcproj(text: &str) -> Result<(Document<'_>, usize), String> {
    let mut document = Document::default();
    let mut reader = Reader { text: text.trim_start_matches('\u{feff}'), at: 0 };
    let root = reader.json_value(&mut document, &mut Vec::new(), 0)?;
    if reader.peek().is_some() {
        return Err(format!("unexpected text at byte {}", reader.at));
    }
    if !matches!(document.nodes[root], Node::Dict(_)) {
        return Err("expected an XCProj object".to_string());
    }
    Ok((document, root))
}

fn join(base: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in base.split('/').chain(path.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

pub(crate) fn xcode_manifest(project: &Path) -> PathBuf {
    let pbxproj = project.join("project.pbxproj");
    let xcproj = project.join("project.xcproj");
    if std::fs::symlink_metadata(&pbxproj).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        && std::fs::symlink_metadata(&xcproj).is_ok()
    {
        xcproj
    } else {
        pbxproj
    }
}

pub(crate) fn xcode_local_packages(path: &Path, text: &str) -> Vec<String> {
    if path.extension().is_some_and(|extension| extension == "xcproj") {
        let Ok((document, root)) = read_xcproj(text) else { return Vec::new() };
        return document
            .array(root, "packages")
            .filter(|&package| document.text(package, "kind") == Some("local"))
            .filter_map(|package| document.text(package, "path").map(str::to_string))
            .collect();
    }
    if !text.contains("XCLocalSwiftPackageReference") {
        return Vec::new();
    }
    let mut plist = Document::default();
    let Ok(root) = (Reader { text, at: 0 }).value(&mut plist, &mut Vec::new(), 0) else { return Vec::new() };
    let Some(objects) = plist.get(root, "objects") else { return Vec::new() };
    plist
        .entries(objects)
        .iter()
        .filter(|(_, object)| plist.text(*object, "isa") == Some("XCLocalSwiftPackageReference"))
        .filter_map(|(_, object)| plist.text(*object, "relativePath").map(str::to_string))
        .collect()
}

struct Xcode<'p> {
    plist: &'p Document<'p>,
    objects: HashMap<&'p str, usize>,
    parents: HashMap<&'p str, &'p str>,
    groups: std::cell::RefCell<HashMap<&'p str, Option<String>>>,
    directory: String,
    root: Option<PathBuf>,
    xcconfigs: Xcconfigs,
}

type Assignment = (String, Option<String>, String);
type Assignments = Vec<Assignment>;

enum XcconfigLine {
    Include { path: PathBuf, optional: bool },
    Assignment(Assignment),
    InvalidInclude,
}

struct Xcconfig {
    path: PathBuf,
    lines: OnceCell<Result<Vec<XcconfigLine>, std::io::ErrorKind>>,
    resolved: OnceCell<(Assignments, bool)>,
}

#[derive(Default)]
struct Xcconfigs(RefCell<HashMap<PathBuf, Rc<Xcconfig>>>);

impl Xcconfigs {
    fn file(&self, path: &Path) -> Rc<Xcconfig> {
        let mut files = self.0.borrow_mut();
        if let Some(file) = files.get(path) {
            return Rc::clone(file);
        }
        let file = Rc::new(Xcconfig { path: path.to_path_buf(), lines: OnceCell::new(), resolved: OnceCell::new() });
        files.insert(path.to_path_buf(), Rc::clone(&file));
        file
    }

    fn layer(&self, path: Option<PathBuf>) -> Layer {
        path.map_or(Layer::Unreadable, |path| Layer::File(self.file(&path)))
    }

    fn read(&self, file: &Xcconfig, out: &mut Assignments, active: &mut Vec<PathBuf>, optional: bool) -> bool {
        let path = file.path.canonicalize().unwrap_or_else(|_| file.path.clone());
        if active.contains(&path) {
            return false;
        }
        let lines = file.lines.get_or_init(|| parse_xcconfig(&file.path));
        let lines = match lines {
            Ok(lines) => lines,
            Err(kind) => return optional && *kind == std::io::ErrorKind::NotFound,
        };
        active.push(path);
        let mut complete = true;
        for line in lines {
            match line {
                XcconfigLine::Include { path, optional } if active.len() <= 16 => {
                    complete &= self.read(&self.file(path), out, active, *optional);
                }
                XcconfigLine::Include { .. } | XcconfigLine::InvalidInclude => complete = false,
                XcconfigLine::Assignment(assignment) => out.push(assignment.clone()),
            }
        }
        active.pop();
        complete
    }
}

fn split_condition(key: &str) -> (&str, Option<&str>) {
    match key.find('[') {
        Some(at) => (key[..at].trim(), Some(key[at..].trim())),
        None => (key.trim(), None),
    }
}

fn flags_enable_bare_slash_regex(flags: &str) -> bool {
    let mut feature = false;
    for flag in flags.split_whitespace().map(|flag| flag.trim_matches('"')) {
        match flag {
            "-enable-bare-slash-regex" => return true,
            REGEX_FEATURE if feature => return true,
            "-Xfrontend" => continue,
            _ => {}
        }
        feature = matches!(flag, "-enable-upcoming-feature" | "-enable-experimental-feature");
    }
    false
}

fn xcconfig_without_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    if !bytes.contains(&b'/') {
        return line;
    }
    let mut quote = None;
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        match quote {
            Some(end) if byte == end => quote = None,
            Some(_) if byte == b'\\' => at += 1,
            None if matches!(byte, b'\'' | b'"') => quote = Some(byte),
            None if byte == b'/' && bytes.get(at + 1) == Some(&b'/') => {
                if at == 0 || bytes[at - 1] != b':' {
                    return &line[..at];
                }
                while bytes.get(at + 1) == Some(&b'/') {
                    at += 1;
                }
            }
            _ => {}
        }
        at += 1;
    }
    line
}

fn parse_xcconfig(file: &Path) -> Result<Vec<XcconfigLine>, std::io::ErrorKind> {
    let text = std::fs::read_to_string(file).map_err(|error| error.kind())?;
    let mut lines = Vec::new();
    for line in text.lines() {
        let line = xcconfig_without_comment(line).trim();
        if let Some(rest) = line.strip_prefix("#include") {
            let optional = rest.starts_with('?');
            let rest = rest.strip_prefix('?').unwrap_or(rest).trim();
            if let Some((name, _)) = rest.strip_prefix('"').and_then(|rest| rest.split_once('"'))
                && let Some(parent) = file.parent()
            {
                lines.push(XcconfigLine::Include { path: parent.join(name), optional });
            } else {
                lines.push(XcconfigLine::InvalidInclude);
            }
            continue;
        }
        let mut open = 0usize;
        let Some(equals) = line.char_indices().find_map(|(at, character)| {
            match character {
                '[' => open += 1,
                ']' => open = open.saturating_sub(1),
                '=' if open == 0 => return Some(at),
                _ => {}
            }
            None
        }) else {
            continue;
        };
        let (key, value) = (&line[..equals], &line[equals + 1..]);
        let (name, condition) = split_condition(key);
        lines.push(XcconfigLine::Assignment((
            name.to_string(),
            condition.map(str::to_string),
            value.trim().to_string(),
        )));
    }
    Ok(lines)
}

enum Layer {
    Nothing,
    Unreadable,
    Settings(usize),
    File(Rc<Xcconfig>),
}

enum Resolved {
    Found(String),
    Unset,
    Unknown,
}

impl Layer {
    fn assignments(&self, configs: &Xcconfigs) -> Option<&(Assignments, bool)> {
        let Self::File(file) = self else { return None };
        Some(file.resolved.get_or_init(|| {
            let mut assignments = Assignments::new();
            let complete = configs.read(file, &mut assignments, &mut Vec::new(), false);
            (assignments, complete)
        }))
    }

    fn unreadable(&self, configs: &Xcconfigs) -> bool {
        matches!(self, Self::Unreadable) || self.assignments(configs).is_some_and(|(_, complete)| !complete)
    }
}

#[derive(Clone, Copy)]
struct Settings<'a> {
    document: &'a Document<'a>,
    xcconfigs: &'a Xcconfigs,
    configuration: Option<&'a str>,
    deployment: bool,
}

impl Settings<'_> {
    fn condition(&self, condition: Option<&str>) -> Option<(String, u8)> {
        let suffix = condition.unwrap_or_default();
        let Some(configuration) = self.configuration else { return Some((suffix.to_string(), 0)) };
        let mut other = String::new();
        let mut priority = 0;
        for clause in suffix.split_inclusive(']') {
            if let Some(pattern) = clause.strip_prefix("[config=").and_then(|clause| clause.strip_suffix(']')) {
                let weight = if pattern == configuration {
                    2
                } else if pattern.contains(['*', '?'])
                    && crate::glob::Glob::new(pattern).is_ok_and(|pattern| pattern.matches(configuration))
                {
                    1
                } else {
                    return None;
                };
                priority = priority.max(weight);
            } else if !self.deployment || clause != "[sdk=*]" {
                other.push_str(clause);
            }
        }
        Some((other, priority))
    }

    fn assigned(&self, layer: &Layer, key: &str) -> Vec<(String, u8, String)> {
        let mut found = Vec::<(String, u8, String)>::new();
        let mut note = |condition: Option<&str>, value: &str| {
            let Some((condition, priority)) = self.condition(condition) else { return };
            match found.iter_mut().find(|(known, _, _)| *known == condition) {
                Some(entry) if entry.1 <= priority => {
                    entry.1 = priority;
                    entry.2 = value.to_string();
                }
                Some(_) => {}
                None => found.push((condition, priority, value.to_string())),
            }
        };
        match layer {
            Layer::Nothing | Layer::Unreadable => {}
            Layer::Settings(settings) => {
                for (name, value) in self.document.entries(*settings) {
                    let (name, condition) = split_condition(name);
                    if name == key {
                        match &self.document.nodes[*value] {
                            Node::Text(value) => note(condition, value),
                            Node::Number(value) if self.deployment => note(condition, value),
                            Node::List(_) => {
                                let words: Vec<&str> =
                                    self.document.items(*value).filter_map(|at| self.document.as_text(at)).collect();
                                note(condition, &words.join(" "));
                            }
                            _ => {}
                        }
                    }
                }
            }
            Layer::File(..) => {
                if let Some((all, _)) = layer.assignments(self.xcconfigs) {
                    for (name, condition, value) in all {
                        if name == key {
                            note(condition.as_deref(), value);
                        }
                    }
                }
            }
        }
        found
    }

    fn resolve(&self, layers: &[&Layer], upto: usize, key: &str, depth: usize) -> Resolved {
        if depth > 16 {
            return Resolved::Unknown;
        }
        for at in (0..upto).rev() {
            if self.deployment && layers[at].unreadable(self.xcconfigs) {
                return Resolved::Unknown;
            }
            let list = self.assigned(layers[at], key);
            if list.is_empty() {
                continue;
            }
            if self.deployment && list.iter().all(|(condition, _, _)| !condition.is_empty()) {
                // A conditional assignment can fall back to a lower layer or an SDK default.
                return Resolved::Unknown;
            }
            let mut values: Vec<String> = Vec::new();
            for (_, _, raw) in &list {
                let Some(value) = self.expand(raw, layers, at, key, depth) else { return Resolved::Unknown };
                values.push(value);
            }
            return match values.split_first() {
                Some((first, rest)) if rest.iter().all(|value| value == first) => Resolved::Found(first.clone()),
                _ => Resolved::Unknown,
            };
        }
        Resolved::Unset
    }

    fn setting(&self, layers: &[&Layer], key: &str) -> Option<String> {
        match self.resolve(layers, layers.len(), key, 0) {
            Resolved::Found(value) => Some(value),
            Resolved::Unset | Resolved::Unknown => None,
        }
    }

    fn platforms(&self, layers: &[&Layer], platforms: &mut Platforms) -> bool {
        let mut unresolved = false;
        for key in ["SDKROOT", "SUPPORTED_PLATFORMS", "SUPPORTS_MACCATALYST"] {
            for (at, layer) in layers.iter().enumerate().rev() {
                unresolved |= layer.unreadable(self.xcconfigs);
                let settings = self.assigned(layer, key);
                for (_, _, raw) in &settings {
                    let Some(value) = self.expand(raw, layers, at, key, 0) else {
                        unresolved = true;
                        continue;
                    };
                    if key == "SUPPORTS_MACCATALYST" {
                        if value.eq_ignore_ascii_case("yes") {
                            platforms.add(Family::Catalyst);
                        } else if !value.eq_ignore_ascii_case("no") && !value.is_empty() {
                            unresolved = true;
                        }
                    } else {
                        for sdk in value.split_whitespace() {
                            if let Some(family) = Family::of_sdk(sdk) {
                                platforms.add(family);
                            } else if sdk != "auto" {
                                unresolved = true;
                            }
                        }
                    }
                }
                if settings.iter().any(|(condition, _, _)| condition.is_empty()) {
                    break;
                }
            }
        }
        unresolved
    }

    fn note_deployment(&self, layers: &[&Layer], deployment: &mut Deployments) -> Platforms {
        let mut platforms = Platforms::default();
        let unresolved = self.platforms(layers, &mut platforms);
        deployment.unknown_platforms |= unresolved || platforms == Platforms::default();
        let settings = Self { deployment: true, ..*self };
        for family in Family::ALL.into_iter().filter(|&family| platforms.contains(family)) {
            let version = family.deployment_key().and_then(|key| settings.setting(layers, key));
            deployment.note(family, version.and_then(|version| Version::parse(version.trim(), '.')));
        }
        platforms
    }

    fn expand(&self, raw: &str, layers: &[&Layer], at: usize, key: &str, depth: usize) -> Option<String> {
        let mut out = String::new();
        let mut rest = raw;
        while let Some(start) = rest.find('$') {
            out.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            let close = match after.as_bytes().first() {
                Some(b'(') => ')',
                Some(b'{') => '}',
                _ => {
                    out.push('$');
                    rest = after;
                    continue;
                }
            };
            let end = after.find(close)?;
            let name = &after[1..end];
            if name == "inherited" {
                match self.resolve(layers, at, key, depth + 1) {
                    Resolved::Found(value) => out.push_str(&value),
                    Resolved::Unset => {}
                    Resolved::Unknown => return None,
                }
            } else if let Resolved::Found(value) = self.resolve(layers, layers.len(), name, depth + 1) {
                out.push_str(&value);
            } else {
                return None;
            }
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        Some(out.trim().trim_matches('"').to_string())
    }

    fn isolation(&self, layers: &[&Layer]) -> (Option<String>, bool) {
        match self.resolve(layers, layers.len(), "SWIFT_DEFAULT_ACTOR_ISOLATION", 0) {
            Resolved::Found(value) if !value.is_empty() => (Some(value), false),
            Resolved::Unknown => (None, true),
            _ => (None, false),
        }
    }

    fn bare_slash_regex(&self, layers: &[&Layer]) -> Option<bool> {
        let switch = match self.resolve(layers, layers.len(), "SWIFT_ENABLE_BARE_SLASH_REGEX", 0) {
            Resolved::Found(value) => Some(matches!(value.to_ascii_lowercase().as_str(), "yes" | "true" | "1")),
            Resolved::Unset => Some(true),
            Resolved::Unknown => None,
        };
        if switch == Some(true) {
            return switch;
        }
        match self.resolve(layers, layers.len(), "OTHER_SWIFT_FLAGS", 0) {
            Resolved::Found(flags) if flags_enable_bare_slash_regex(&flags) => Some(true),
            Resolved::Found(_) | Resolved::Unset => switch,
            Resolved::Unknown => None,
        }
    }
}

impl<'p> Xcode<'p> {
    fn xcconfig(&self, configuration: Option<usize>) -> Layer {
        let Some(configuration) = configuration else { return Layer::Nothing };
        let path = if let Some(reference) = self.text(configuration, "baseConfigurationReference") {
            self.path(reference)
        } else if let Some(anchor) = self.text(configuration, "baseConfigurationReferenceAnchor") {
            self.path(anchor)
                .and_then(|path| join(&path, self.text(configuration, "baseConfigurationReferenceRelativePath")?))
        } else {
            return Layer::Nothing;
        };
        self.xcconfigs.layer(path.zip(self.root.as_ref()).map(|(path, root)| root.join(path)))
    }

    fn object(&self, id: &str) -> Option<usize> {
        self.objects.get(id).copied()
    }

    fn uses(&self, target: usize) -> Vec<String> {
        let mut found = Vec::new();
        let mut note = |name: Option<&str>| {
            if let Some(name) = name.filter(|name| !name.is_empty()) {
                found.push(name.to_string());
            }
        };
        let identity = |reference: usize| {
            let source = self.text(reference, "repositoryURL").or_else(|| self.text(reference, "relativePath"))?;
            let last = source.trim_end_matches('/').rsplit('/').next()?;
            Some(last.strip_suffix(".git").unwrap_or(last))
        };
        for product in self.list(target, "packageProductDependencies").filter_map(|id| self.object(id)) {
            note(self.text(product, "productName"));
            note(self.text(product, "package").and_then(|id| self.object(id)).and_then(identity));
        }
        for dependency in self.list(target, "dependencies").filter_map(|id| self.object(id)) {
            note(self.text(dependency, "name"));
            note(self.text(dependency, "target").and_then(|id| self.object(id)).and_then(|at| self.text(at, "name")));
            note(
                self.text(dependency, "productRef")
                    .and_then(|id| self.object(id))
                    .and_then(|at| self.text(at, "productName")),
            );
        }
        found
    }

    fn text(&self, object: usize, key: &str) -> Option<&'p str> {
        self.plist.text(object, key)
    }

    fn list(&self, object: usize, key: &str) -> impl Iterator<Item = &'p str> {
        self.plist.list(object, key)
    }

    fn path(&self, id: &str) -> Option<String> {
        let object = self.object(id)?;
        let path = self.text(object, "path").unwrap_or("");
        match self.text(object, "sourceTree").unwrap_or("<group>") {
            "<group>" => match self.parents.get(id) {
                Some(&parent) => join(self.group(parent)?.as_str(), path),
                None => join(&self.directory, path),
            },
            "SOURCE_ROOT" => join(&self.directory, path),
            _ => None,
        }
    }

    fn group(&self, id: &'p str) -> Option<String> {
        match self.groups.borrow_mut().entry(id) {
            std::collections::hash_map::Entry::Occupied(known) => return known.get().clone(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(None);
            }
        }
        let path = self.path(id)?;
        self.groups.borrow_mut().insert(id, Some(path.clone()));
        Some(path)
    }

    fn configurations(&self, list: Option<&str>) -> impl Iterator<Item = usize> {
        let list = list.and_then(|list| self.object(list));
        list.into_iter().flat_map(|list| self.list(list, "buildConfigurations")).filter_map(|id| self.object(id))
    }

    fn chosen(&self, list: Option<&str>) -> Option<usize> {
        let default = self.object(list?).and_then(|list| self.text(list, "defaultConfigurationName"));
        let mut configurations = self.configurations(list);
        let first = configurations.next()?;
        Some(
            std::iter::once(first)
                .chain(configurations)
                .find(|&configuration| default.is_some() && self.text(configuration, "name") == default)
                .unwrap_or(first),
        )
    }

    fn inline_settings(&self, configuration: Option<usize>) -> Layer {
        configuration
            .and_then(|configuration| self.plist.get(configuration, "buildSettings"))
            .map_or(Layer::Nothing, Layer::Settings)
    }
}

type SeededXcode = (PathBuf, Result<Layout, String>);

impl std::fmt::Debug for Seed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Seed").field("has_package", &self.has_package).finish_non_exhaustive()
    }
}

#[derive(Default)]
pub(crate) struct Seed {
    package: Mutex<Option<Package>>,
    file: Mutex<Option<SourceFile>>,
    versions: Vec<Package>,
    xcode: Mutex<Vec<SeededXcode>>,
    pub(crate) has_package: bool,
    pub(crate) platforms: Platforms,
    targets: std::sync::OnceLock<Option<Layout>>,
}

impl Seed {
    pub(crate) fn of_package(package: Package, versions: Vec<Package>, file: SourceFile) -> Self {
        Self {
            versions,
            platforms: package.platforms,
            package: Mutex::new(Some(package)),
            file: Mutex::new(Some(file)),
            xcode: Mutex::default(),
            has_package: true,
            targets: std::sync::OnceLock::new(),
        }
    }

    pub(crate) fn of_xcode(xcode: Vec<SeededXcode>) -> Self {
        let mut platforms = Platforms::default();
        for (_, read) in &xcode {
            if let Ok(layout) = read {
                platforms.merge(layout.platforms);
            }
        }
        Self {
            package: Mutex::default(),
            file: Mutex::default(),
            versions: Vec::new(),
            xcode: Mutex::new(xcode),
            has_package: false,
            platforms,
            targets: std::sync::OnceLock::new(),
        }
    }

    pub(crate) fn remember_xcproj(&self, path: &Path, directory: &str) {
        let mut xcode = self.xcode.lock().unwrap_or_else(PoisonError::into_inner);
        if !xcode.iter().any(|(known, _)| known == path) {
            xcode.push((path.to_path_buf(), Layout::read_xcode(directory, path)));
        }
    }

    pub(crate) fn outside_tests(&self, path: &str) -> bool {
        let package = self.targets.get_or_init(|| {
            let package = self.package.lock().unwrap_or_else(PoisonError::into_inner);
            package.as_ref().map(|package| Layout::of_packages("", package, &self.versions))
        });
        if let Some(test) = package.as_ref().and_then(|layout| layout.membership(path)) {
            return !test;
        }
        let xcode = self.xcode.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut outside, mut test) = (false, false);
        for layout in xcode.iter().filter_map(|(_, read)| read.as_ref().ok()) {
            match layout.membership(path) {
                Some(true) => test = true,
                Some(false) => outside = true,
                None => {}
            }
        }
        outside && !test
    }

    pub(crate) fn mode_of(&self, path: &str) -> Option<LanguageMode> {
        let package = self.targets.get_or_init(|| {
            let package = self.package.lock().unwrap_or_else(PoisonError::into_inner);
            package.as_ref().map(|package| Layout::of_packages("", package, &self.versions))
        });
        if let Some(mode) = package.as_ref().and_then(|layout| layout.mode_of(path)) {
            return Some(mode);
        }
        let xcode = self.xcode.lock().unwrap_or_else(PoisonError::into_inner);
        let mut found = None;
        for layout in xcode.iter().filter_map(|(_, read)| read.as_ref().ok()) {
            if let Some(mode) = layout.mode_of(path) {
                found = Some(found.map_or(mode, |found: LanguageMode| found.and(mode)));
            }
        }
        found
    }

    pub(crate) fn take_file(&self, mode: LanguageMode, location: &Path) -> Option<SourceFile> {
        let mut slot = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        let mut file = slot.take_if(|file| file.parsed_as(mode))?;
        file.location = Some(location.to_path_buf());
        Some(file)
    }

    pub(crate) fn local_packages(&self) -> Option<Vec<String>> {
        self.package.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|package| package.local.clone())
    }

    pub(crate) fn take_package(&self) -> Option<Package> {
        self.package.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    pub(crate) fn take_xcode(&self, path: &Path) -> Option<Result<Layout, String>> {
        let mut xcode = self.xcode.lock().unwrap_or_else(PoisonError::into_inner);
        let at = xcode.iter().position(|(known, _)| known == path)?;
        Some(xcode.remove(at).1)
    }
}

#[derive(Debug, Default)]
pub(crate) struct Layout {
    targets: Vec<Target>,
    folders: Folders,
    files: HashMap<String, Vec<usize>>,
    packages: HashMap<String, usize>,
    package_count: usize,
    platforms: Platforms,
    modes: Vec<Option<LanguageMode>>,
}

#[derive(Debug)]
struct Folder {
    order: usize,
    target: usize,
    excluded: Vec<String>,
}

impl Folder {
    fn includes(&self, path: &str) -> bool {
        !self.excluded.iter().any(|excluded| {
            excluded == path || path.strip_prefix(excluded.as_str()).is_some_and(|rest| rest.starts_with('/'))
        })
    }
}

#[derive(Debug, Default)]
struct Folders {
    paths: HashMap<String, Vec<Folder>>,
    count: usize,
}

impl Folders {
    fn push(&mut self, path: String, target: usize, excluded: Vec<String>) {
        self.paths.entry(path).or_default().push(Folder { order: self.count, target, excluded });
        self.count += 1;
    }

    fn append(&mut self, other: Self, targets: usize) {
        for (path, folders) in other.paths {
            self.paths.entry(path).or_default().extend(folders.into_iter().map(|mut folder| {
                folder.order += self.count;
                folder.target += targets;
                folder
            }));
        }
        self.count += other.count;
    }

    fn in_directory<'a>(&'a self, path: &'a str) -> impl Iterator<Item = &'a Folder> {
        directory_prefixes(path).filter_map(|prefix| self.paths.get(prefix)).flatten()
    }
}

fn directory_prefixes(path: &str) -> impl Iterator<Item = &str> {
    std::iter::once("").chain(path.match_indices('/').map(|(at, _)| &path[..=at]))
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct FileTargets {
    targets: Vec<u32>,
    // Successive offsets delimit each file's nonempty row.
    offsets: Vec<usize>,
}

impl FileTargets {
    pub(crate) fn with_capacity(files: usize) -> Self {
        let mut offsets = Vec::with_capacity(files + 1);
        offsets.push(0);
        Self { targets: Vec::with_capacity(files), offsets }
    }

    pub(crate) fn push(&mut self, targets: impl IntoIterator<Item = u32>) {
        let start = self.targets.len();
        self.targets.extend(targets);
        if self.targets.len() == start {
            self.targets.push(0);
        }
        self.offsets.push(self.targets.len());
    }

    pub(crate) fn at(&self, slot: usize) -> &[u32] {
        self.offsets
            .get(slot..)
            .and_then(<[_]>::first_chunk::<2>)
            .map_or(&[0], |&[start, end]| &self.targets[start..end])
    }
}

fn folder(path: &str) -> String {
    if path.is_empty() { String::new() } else { format!("{path}/") }
}

fn package_folders(directory: &str, name: &str, test: bool, path: Option<&str>) -> Vec<String> {
    let base = folder(directory);
    match path {
        Some(path) => join(directory, path).into_iter().collect(),
        None if test => vec![format!("{base}Tests/{name}")],
        None => {
            ["Sources", "Source", "src", "srcs", "Plugins"].iter().map(|root| format!("{base}{root}/{name}")).collect()
        }
    }
}

fn xcode_root(file: Option<&Path>, directory: &str) -> Option<PathBuf> {
    let mut root = file?.parent()?.parent()?;
    for _ in directory.split('/').filter(|part| !part.is_empty()) {
        root = root.parent()?;
    }
    Some(root.to_path_buf())
}

fn note_version(versions: &mut Vec<String>, found: Option<String>) {
    if let Some(found) = found
        && !versions.contains(&found)
    {
        versions.push(found);
    }
}

fn xcode_mode(versions: &[String], regex: Option<bool>) -> Option<LanguageMode> {
    let mut modes = versions.iter().filter_map(|version| major(version).map(mode_of_major));
    modes.next().map(|first| {
        if modes.all(|mode| mode == first) {
            with_regex(first, regex).unwrap_or(LanguageMode::Unknown)
        } else {
            LanguageMode::Unknown
        }
    })
}

struct XcprojReference<'a> {
    node: usize,
    id: Option<&'a str>,
    names: Vec<String>,
    path: Option<PathBuf>,
}

struct XcprojFiles<'a> {
    document: &'a Document<'a>,
    directory: &'a Path,
    references: Vec<XcprojReference<'a>>,
}

fn xcproj_path(raw: &str, directory: &Path, parent: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = raw.strip_prefix("<PROJECT>/") {
        return Some(directory.join(path));
    }
    if raw.starts_with('<') {
        return None;
    }
    let mut path = Cow::Borrowed(raw);
    if raw.contains('\\') {
        let mut decoded = String::new();
        let mut chars = raw.chars();
        while let Some(character) = chars.next() {
            decoded.push(if character == '\\' { chars.next()? } else { character });
        }
        path = Cow::Owned(decoded);
    }
    let path = Path::new(path.as_ref());
    if path.is_absolute() { Some(path.to_path_buf()) } else { Some(parent?.join(path)) }
}

fn name_path<'a>(document: &'a Document<'_>, node: usize) -> Vec<&'a str> {
    match document.as_text(node) {
        Some(path) => path.split('/').collect(),
        None => {
            document.items(node).filter_map(|at| document.as_text(at).or_else(|| document.text(at, "name"))).collect()
        }
    }
}

impl<'a> XcprojFiles<'a> {
    fn visit(&mut self, node: usize, parent: Option<&Path>, names: &[String]) {
        let document = self.document;
        let raw = document.text(node, "path").unwrap_or_default();
        let path = xcproj_path(raw, self.directory, parent);
        let mut names = names.to_vec();
        let physical_name = path.as_deref().filter(|_| !raw.is_empty()).and_then(Path::file_name);
        if let Some(name) = document.text(node, "name").or_else(|| physical_name?.to_str()) {
            names.push(name.to_string());
        }
        for child in document.array(node, "children") {
            self.visit(child, path.as_deref(), &names);
        }
        self.references.push(XcprojReference { node, id: document.text(node, "id"), names, path });
    }

    fn resolve(&self, reference: usize) -> Option<&Path> {
        let id = self.document.as_text(reference).and_then(|text| text.strip_prefix("id:"));
        let names = name_path(self.document, reference);
        let mut found = self.references.iter().filter(|entry| match id {
            Some(id) => entry.id == Some(id),
            None => entry.names.iter().map(String::as_str).eq(names.iter().copied()),
        });
        let first = found.next()?;
        if found.next().is_some() { None } else { first.path.as_deref() }
    }

    fn xcconfig(&self, configs: &Xcconfigs, reference: Option<usize>, root: Option<&Path>) -> Layer {
        if reference.is_none() {
            return Layer::Nothing;
        }
        configs.layer(reference.zip(root).and_then(|(reference, root)| {
            let anchor = self.document.get(reference, "anchor").unwrap_or(reference);
            let mut path = root.join(self.resolve(anchor)?);
            if let Some(relative) = self.document.get(reference, "relative-path") {
                path.extend(name_path(self.document, relative));
            }
            Some(path)
        }))
    }
}

fn source_phase(
    document: &Document<'_>,
    node: usize,
    targets: &HashMap<&str, usize>,
    phases: &HashMap<&str, usize>,
) -> Option<usize> {
    if let Some(id) = document.as_text(node).and_then(|reference| reference.strip_prefix("id:")) {
        return phases.get(id).copied();
    }
    let names = name_path(document, node);
    match names.as_slice() {
        [target, "compile-sources"] | [target, "compile-sources", _] => targets.get(target).copied(),
        _ => None,
    }
}

fn xcode_target_kind(product_type: &str) -> TargetKind {
    let kind = product_type.strip_prefix("com.apple.product-type.").unwrap_or(product_type);
    if kind.ends_with(".unit-test") || kind.ends_with(".ui-testing") {
        return TargetKind::Test;
    }
    match kind.split('.').next() {
        Some("application" | "tool") => TargetKind::Executable,
        Some("framework" | "library") => TargetKind::Library,
        _ => TargetKind::Unknown,
    }
}

fn xcproj_uses(document: &Document<'_>, target: usize) -> Vec<String> {
    let mut uses = Vec::new();
    for node in document.array(target, "dependencies").chain(document.array(target, "package-product-members")) {
        for name in [
            document.as_text(node).or_else(|| document.text(node, "target")),
            document.text(node, "product-name"),
            document.text(node, "package"),
        ]
        .into_iter()
        .flatten()
        {
            if !name.is_empty() && !uses.iter().any(|known| known == name) {
                uses.push(name.to_string());
            }
        }
    }
    uses
}

impl Layout {
    #[cfg(test)]
    pub(crate) fn targets(&self) -> &[Target] {
        &self.targets
    }

    pub(crate) fn append(&mut self, other: Layout) {
        let offset = self.targets.len();
        self.targets.extend(other.targets);
        self.folders.append(other.folders, offset);
        for (path, targets) in other.files {
            self.files.entry(path).or_default().extend(targets.into_iter().map(|target| target + offset));
        }
        for (base, order) in other.packages {
            self.packages.entry(base).or_insert(self.package_count + order);
        }
        self.package_count += other.package_count;
        self.platforms.merge(other.platforms);
        self.modes.extend(other.modes);
    }

    pub(crate) fn modes(&self) -> impl Iterator<Item = Option<LanguageMode>> + '_ {
        self.modes.iter().copied()
    }

    pub(crate) fn platforms(&self) -> Platforms {
        self.platforms
    }

    pub(crate) fn read_xcode(directory: &str, path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
        let mut layout = Self::default();
        layout.add_xcode_at(directory, &text, Some(path))?;
        Ok(layout)
    }

    pub(crate) fn mode_of(&self, path: &str) -> Option<LanguageMode> {
        let mut found = None;
        for target in self.targets_of(path) {
            let mode = self.modes.get(target).copied().flatten()?;
            found = Some(found.map_or(mode, |found: LanguageMode| found.and(mode)));
        }
        found
    }

    pub(crate) fn add_package(&mut self, directory: &str, package: Package) {
        let base = folder(directory);
        self.platforms.merge(package.platforms);
        self.modes.extend(package.target_modes().map(Some));
        let products = package.products;
        for PackageTarget { mut target, path, .. } in package.targets {
            target.deployment = package.deployment.clone();
            target.tools_version = package.tools_version;
            let test = target.kind == TargetKind::Test;
            if !test {
                target.exports = products
                    .iter()
                    .filter(|(name, members)| {
                        members.contains(&target.name) || (members.is_empty() && *name == target.name)
                    })
                    .map(|(name, _)| name.clone())
                    .collect();
            }
            let at = self.targets.len();
            for path in package_folders(directory, &target.name, test, path.as_deref()) {
                self.folders.push(folder(&path), at, Vec::new());
            }
            self.targets.push(target);
        }
        self.add_package_root(base);
    }

    pub(crate) fn of_packages(directory: &str, package: &Package, versions: &[Package]) -> Self {
        let mut layout = Self::of_package(directory, package);
        for version in versions {
            layout.append(Self::of_package(directory, version));
        }
        layout
    }

    pub(crate) fn of_package(directory: &str, package: &Package) -> Self {
        let mut layout = Self { modes: package.target_modes().map(Some).collect(), ..Self::default() };
        for PackageTarget { target, path, .. } in &package.targets {
            let at = layout.targets.len();
            let test = target.kind == TargetKind::Test;
            for path in package_folders(directory, &target.name, test, path.as_deref()) {
                layout.folders.push(folder(&path), at, Vec::new());
            }
            layout.targets.push(Target {
                kind: target.kind,
                package_default_localization: target.package_default_localization.clone(),
                has_package_resources: target.has_package_resources,
                deployment: package.deployment.clone(),
                tools_version: package.tools_version,
                ..Target::default()
            });
        }
        layout.add_package_root(folder(directory));
        layout
    }

    fn add_package_root(&mut self, base: String) {
        self.packages.entry(base).or_insert(self.package_count);
        self.package_count += 1;
    }

    fn targets_of<'a>(&'a self, path: &'a str) -> impl Iterator<Item = usize> + 'a {
        self.files
            .get(path)
            .into_iter()
            .flatten()
            .copied()
            .chain(self.folders.in_directory(path).filter(|folder| folder.includes(path)).map(|folder| folder.target))
    }

    pub(crate) fn membership(&self, path: &str) -> Option<bool> {
        let mut found = None;
        for target in self.targets_of(path) {
            if self.targets[target].kind == TargetKind::Test {
                return Some(true);
            }
            found = Some(false);
        }
        found.or_else(|| self.conventional(path).map(|(_, test)| test))
    }

    fn conventional<'a>(&self, path: &'a str) -> Option<(&'a str, bool)> {
        if self.packages.is_empty() {
            return None;
        }
        directory_prefixes(path)
            .filter_map(|base| {
                let (root, rest) = path[base.len()..].split_once('/')?;
                let test = match root {
                    "Sources" => false,
                    "Tests" => true,
                    _ => return None,
                };
                let &order = self.packages.get(base)?;
                let (name, _) = rest.split_once('/')?;
                let prefix = &path[..base.len() + root.len() + name.len() + 2];
                Some((order, prefix, test))
            })
            .min_by_key(|&(order, _, _)| order)
            .map(|(_, prefix, test)| (prefix, test))
    }

    #[cfg(test)]
    pub(crate) fn outside_tests(&self, path: &str) -> bool {
        self.membership(path) == Some(false)
    }

    #[cfg(test)]
    pub(crate) fn add_xcode(&mut self, directory: &str, text: &str) -> Result<(), String> {
        self.add_xcode_at(directory, text, None)
    }

    pub(crate) fn add_xcode_at(&mut self, directory: &str, text: &str, file: Option<&Path>) -> Result<(), String> {
        if file.and_then(Path::extension).is_some_and(|extension| extension == "xcproj") {
            return self.add_xcproj(directory, text, file);
        }
        let mut plist = Document::default();
        let root = Reader { text, at: 0 }.value(&mut plist, &mut Vec::new(), 0)?;
        let objects = plist.get(root, "objects").ok_or("no objects")?;
        let mut xcode = Xcode {
            plist: &plist,
            objects: plist.entries(objects).iter().map(|(id, object)| (id.as_ref(), *object)).collect(),
            parents: HashMap::new(),
            groups: std::cell::RefCell::new(HashMap::new()),
            directory: String::new(),
            root: xcode_root(file, directory),
            xcconfigs: Xcconfigs::default(),
        };
        let settings =
            Settings { document: &plist, xcconfigs: &xcode.xcconfigs, configuration: None, deployment: false };
        for (id, object) in plist.entries(objects) {
            for child in plist.list(*object, "children") {
                xcode.parents.insert(child, id);
            }
        }
        let project = plist.text(root, "rootObject").and_then(|id| xcode.object(id)).ok_or("no root object")?;
        xcode.directory =
            join(directory, xcode.text(project, "projectDirPath").unwrap_or("")).ok_or("a path outside the root")?;
        let project_list = xcode.text(project, "buildConfigurationList");
        let project_configurations: Vec<usize> = xcode.configurations(project_list).collect();
        let project_layers: Vec<(Option<&str>, Layer, Layer)> = project_configurations
            .iter()
            .map(|&configuration| {
                let settings = xcode.inline_settings(Some(configuration));
                (xcode.text(configuration, "name"), xcode.xcconfig(Some(configuration)), settings)
            })
            .collect();
        let chosen_project = xcode
            .chosen(project_list)
            .and_then(|chosen| project_configurations.iter().position(|&configuration| configuration == chosen));
        let project_name = chosen_project.and_then(|at| project_layers[at].0);
        let nothing = Layer::Nothing;
        let project_of = |name: Option<&str>| {
            let same = project_layers.iter().position(|(known, _, _)| name.is_some() && *known == name);
            same.or(chosen_project).map_or((&nothing, &nothing), |at| (&project_layers[at].1, &project_layers[at].2))
        };
        let ids: Vec<&str> = xcode.list(project, "targets").collect();
        let first = self.targets.len();
        for &id in &ids {
            let target = xcode.object(id).ok_or("a missing target")?;
            let list = xcode.text(target, "buildConfigurationList");
            let chosen = xcode.chosen(list);
            let target_xcconfig = xcode.xcconfig(chosen);
            let target_settings = xcode.inline_settings(chosen);
            let chosen_name = chosen.and_then(|configuration| xcode.text(configuration, "name"));
            let chosen_settings = Settings { configuration: chosen_name.or(project_name), ..settings };
            let (base, shared) = project_of(chosen_name);
            let layers = [base, shared, &target_xcconfig, &target_settings];
            let swift_version = chosen_settings.setting(&layers, "SWIFT_VERSION");
            let mut swift_versions = Vec::new();
            let mut regex = None;
            let mut deployment = Deployments::default();
            for configuration in xcode.configurations(list) {
                let name = xcode.text(configuration, "name");
                let settings = Settings { configuration: name.or(project_name), ..settings };
                let xcconfig;
                let inline;
                let layers = if Some(configuration) == chosen {
                    layers
                } else {
                    let (base, shared) = project_of(name);
                    xcconfig = xcode.xcconfig(Some(configuration));
                    inline = xcode.inline_settings(Some(configuration));
                    [base, shared, &xcconfig, &inline]
                };
                let version = if Some(configuration) == chosen {
                    swift_version.clone()
                } else {
                    settings.setting(&layers, "SWIFT_VERSION")
                };
                let value = settings.bare_slash_regex(&layers);
                note_version(&mut swift_versions, version);
                regex = Some(match regex {
                    Some(known) if known != value => None,
                    _ => value,
                });
                self.platforms.merge(settings.note_deployment(&layers, &mut deployment));
            }
            if regex.is_none() {
                for (name, base, shared) in &project_layers {
                    let settings = Settings { configuration: *name, ..settings };
                    note_version(&mut swift_versions, settings.setting(&[base, shared], "SWIFT_VERSION"));
                    self.platforms.merge(settings.note_deployment(&[base, shared], &mut deployment));
                }
            }
            let regex = regex.unwrap_or_else(|| chosen_settings.bare_slash_regex(&layers));
            self.modes.push(xcode_mode(&swift_versions, regex));
            let (isolation, isolation_unsettled) = chosen_settings.isolation(&layers);
            self.targets.push(Target {
                name: xcode.text(target, "name").unwrap_or_default().to_string(),
                isolation,
                isolation_unsettled,
                swift_version,
                swift_versions,
                uses: xcode.uses(target),
                exports: Vec::new(),
                kind: xcode.text(target, "productType").map_or(TargetKind::Unknown, xcode_target_kind),
                deployment: deployment.finish(),
                ..Target::default()
            });
        }
        let number = |id: &str| ids.iter().position(|&known| known == id).map(|at| first + at);
        for (at, &id) in ids.iter().enumerate() {
            let Some(target) = xcode.object(id) else { continue };
            for phase in xcode.list(target, "buildPhases").filter_map(|phase| xcode.object(phase)) {
                if xcode.text(phase, "isa") != Some("PBXSourcesBuildPhase") {
                    continue;
                }
                for file in xcode.list(phase, "files").filter_map(|file| xcode.text(xcode.object(file)?, "fileRef")) {
                    if let Some(path) = xcode.path(file).filter(|path| path.ends_with(".swift")) {
                        self.files.entry(path).or_default().push(first + at);
                    }
                }
            }
            for group in xcode.list(target, "fileSystemSynchronizedGroups") {
                let Some(path) = xcode.path(group) else { continue };
                let base = folder(&path);
                let mut excluded = Vec::new();
                let exceptions = xcode.object(group).into_iter().flat_map(|group| xcode.list(group, "exceptions"));
                for exception in exceptions.filter_map(|exception| xcode.object(exception)) {
                    let members = xcode.list(exception, "membershipExceptions").map(|member| format!("{base}{member}"));
                    match xcode.text(exception, "target").and_then(number) {
                        Some(owner) if owner == first + at => excluded.extend(members),
                        Some(other) if !ids.iter().any(|&id| owns(&xcode, id, group) && number(id) == Some(other)) => {
                            for member in members {
                                let targets = self.files.entry(member).or_default();
                                if !targets.contains(&other) {
                                    targets.push(other);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                self.folders.push(base, first + at, excluded);
            }
        }
        Ok(())
    }

    fn add_xcproj(&mut self, directory: &str, text: &str, file: Option<&Path>) -> Result<(), String> {
        let (document, project) = read_xcproj(text)?;
        for key in ["files", "targets", "configurations"] {
            if let Some(node) = document.get(project, key)
                && !matches!(document.nodes[node], Node::List(_))
            {
                return Err(format!("expected an array for XCProj {key}"));
            }
        }
        let targets: Vec<_> = document
            .array(project, "targets")
            .map(|node| {
                document.text(node, "name").map(|name| (name, node)).ok_or("an XCProj target is missing its name")
            })
            .collect::<Result<_, _>>()?;
        let directory_path = Path::new(directory);
        let root = xcode_root(file, directory);
        let mut files = XcprojFiles { document: &document, directory: directory_path, references: Vec::new() };
        for node in document.array(project, "files") {
            files.visit(node, Some(directory_path), &[]);
        }
        let default = document.text(project, "default-configuration").unwrap_or_default();
        let xcconfigs = Xcconfigs::default();
        let mut configurations: Vec<_> = document
            .array(project, "configurations")
            .filter_map(|node| {
                let name = document.as_text(node).or_else(|| document.text(node, "name"))?;
                Some((name, files.xcconfig(&xcconfigs, document.get(node, "file"), root.as_deref())))
            })
            .collect();
        if configurations.is_empty() {
            configurations.push((default, Layer::Nothing));
        }
        let chosen = configurations.iter().position(|(name, _)| *name == default).unwrap_or(0);
        let inline = |node| document.get(node, "build-settings").map_or(Layer::Nothing, Layer::Settings);
        let project_settings = inline(project);
        let first = self.targets.len();
        let mut names = HashMap::new();
        let mut phases = HashMap::new();
        for (at, &(name, target)) in targets.iter().enumerate() {
            names.insert(name, first + at);
            for phase in document.array(target, "build-phases") {
                if document.text(phase, "kind") == Some("compile-sources")
                    && let Some(id) = document.text(phase, "id")
                {
                    phases.insert(id, first + at);
                }
            }
            let target_settings = inline(target);
            let mut metadata = Target {
                name: name.to_string(),
                uses: xcproj_uses(&document, target),
                kind: document
                    .text(target, "product-type")
                    .or_else(|| document.text(target, "full-product-type"))
                    .map_or(TargetKind::Unknown, xcode_target_kind),
                ..Target::default()
            };
            let mut regex = None;
            let mut version_unknown = false;
            let mut deployment = Deployments::default();
            for (at, &(configuration, ref base)) in configurations.iter().enumerate() {
                let reference = document
                    .array(target, "specialized-configurations")
                    .find(|&node| document.text(node, "name") == Some(configuration))
                    .and_then(|node| document.get(node, "file"));
                let specialized = files.xcconfig(&xcconfigs, reference, root.as_deref());
                let settings = Settings {
                    document: &document,
                    xcconfigs: &xcconfigs,
                    configuration: Some(configuration),
                    deployment: false,
                };
                let layers = [base, &project_settings, &specialized, &target_settings];
                let version = settings.resolve(&layers, layers.len(), "SWIFT_VERSION", 0);
                let version = match version {
                    Resolved::Found(version) => Some(version),
                    Resolved::Unset => None,
                    Resolved::Unknown => {
                        version_unknown = true;
                        None
                    }
                };
                note_version(&mut metadata.swift_versions, version.clone());
                let value = settings.bare_slash_regex(&layers);
                regex = Some(match regex {
                    Some(known) if known != value => None,
                    _ => value,
                });
                self.platforms.merge(settings.note_deployment(&layers, &mut deployment));
                if at == chosen {
                    metadata.swift_version = version;
                    (metadata.isolation, metadata.isolation_unsettled) = settings.isolation(&layers);
                    metadata.exports.extend(
                        settings
                            .setting(&layers, "PRODUCT_MODULE_NAME")
                            .filter(|module| !module.is_empty() && module != name),
                    );
                }
            }
            self.modes.push(if version_unknown {
                Some(LanguageMode::Unknown)
            } else {
                xcode_mode(&metadata.swift_versions, regex.flatten())
            });
            metadata.deployment = deployment.finish();
            self.targets.push(metadata);
        }
        for reference in files.references {
            let Some(path) = reference
                .path
                .as_deref()
                .and_then(|path| if path.is_absolute() { path.strip_prefix(root.as_deref()?).ok() } else { Some(path) })
                .and_then(Path::to_str)
                .and_then(|path| join("", path))
            else {
                continue;
            };
            let node = reference.node;
            match document.text(node, "kind").unwrap_or("file-reference") {
                "folder" => self.xcproj_folder(&document, node, &path, &names, &phases),
                "file-reference" if Path::new(&path).extension().is_some_and(|extension| extension == "swift") => {
                    let owners = document.array(node, "target-membership").filter_map(|member| {
                        let phase = document.get(member, "build-phase").unwrap_or(member);
                        source_phase(&document, phase, &names, &phases)
                    });
                    for owner in owners {
                        self.files.entry(path.clone()).or_default().push(owner);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn xcproj_folder(
        &mut self,
        document: &Document<'_>,
        node: usize,
        path: &str,
        names: &HashMap<&str, usize>,
        phases: &HashMap<&str, usize>,
    ) {
        let mut owners: HashMap<usize, Vec<String>> = document
            .list(node, "target-membership")
            .filter_map(|name| names.get(name).map(|&owner| (owner, Vec::new())))
            .collect();
        let opaque: Vec<_> = document.list(node, "opaque-folders").filter_map(|member| join(path, member)).collect();
        for exception in document.array(node, "membership-exceptions") {
            let target = document
                .text(exception, "target")
                .and_then(|name| names.get(name).copied())
                .or_else(|| source_phase(document, document.get(exception, "build-phase")?, names, phases));
            let Some(target) = target else { continue };
            if let Some(excluded) = owners.get_mut(&target) {
                excluded.extend(document.list(exception, "exclusions").filter_map(|member| join(path, member)));
            }
            for member in document.list(exception, "inclusions").filter_map(|member| join(path, member)) {
                self.files.entry(member).or_default().push(target);
            }
        }
        let mut owners: Vec<_> = owners.into_iter().collect();
        owners.sort_unstable_by_key(|(owner, _)| *owner);
        for (owner, mut excluded) in owners {
            excluded.extend(opaque.iter().cloned());
            self.folders.push(folder(path), owner, excluded);
        }
    }

    #[cfg(test)]
    pub(crate) fn file_targets(self, paths: &[&str]) -> (Vec<Target>, FileTargets) {
        self.assign_files(paths.iter().copied())
    }

    pub(crate) fn assign_files<'a>(mut self, paths: impl Iterator<Item = &'a str>) -> (Vec<Target>, FileTargets) {
        let mut assigned = FileTargets::with_capacity(paths.size_hint().0);
        let mut implicit = HashMap::new();
        let mut modules = std::mem::take(&mut self.targets);
        let mut last_file = vec![usize::MAX; modules.len()];
        let mut folders = Vec::new();
        let mut previous_directory = None;
        let mut conventional = None;
        modules.insert(0, Target::default());
        let module_id = |number| u32::try_from(number).unwrap_or(u32::MAX);
        for (slot, path) in paths.enumerate() {
            let directory = path.rfind('/').map_or("", |at| &path[..=at]);
            // The walk emits neighboring files from the same directory together.
            if previous_directory != Some(directory) {
                previous_directory = Some(directory);
                conventional = None;
                folders.clear();
                folders.extend(self.folders.in_directory(directory));
                folders.sort_unstable_by_key(|folder| folder.order);
            }
            let mut explicit = self
                .files
                .get(path)
                .into_iter()
                .flatten()
                .copied()
                .chain(folders.iter().filter(|folder| folder.includes(path)).map(|folder| folder.target))
                .peekable();
            if explicit.peek().is_some() {
                // A source can be listed explicitly and also found in a synchronized folder.
                assigned.push(
                    explicit
                        .filter(|&target| std::mem::replace(&mut last_file[target], slot) != slot)
                        .map(|target| module_id(target + 1)),
                );
            } else if let Some(prefix) =
                *conventional.get_or_insert_with(|| self.conventional(directory).map(|(prefix, _)| prefix))
            {
                let target = *implicit.entry(prefix).or_insert_with_key(|prefix| {
                    let target = module_id(modules.len());
                    let name = prefix.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_string();
                    modules.push(Target { name, ..Target::default() });
                    target
                });
                assigned.push([target]);
            } else {
                assigned.push([0]);
            }
        }
        (modules, assigned)
    }
}

fn owns(xcode: &Xcode<'_>, target: &str, group: &str) -> bool {
    xcode
        .object(target)
        .is_some_and(|target| xcode.list(target, "fileSystemSynchronizedGroups").any(|owned| owned == group))
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    const PACKAGE: &str = r#"// swift-tools-version:6.0
import PackageDescription

let package = Package(
    name: "Kit",
    targets: [
        .target(name: "Core", swiftSettings: [.defaultIsolation(MainActor.self)]),
        .target(name: "Custom", path: "Lib/Custom", swiftSettings: [.unsafeFlags(["-default-isolation", "nonisolated"])]),
        .testTarget(name: "CoreTests", dependencies: [.target(name: "Core")], swiftSettings: [.swiftLanguageMode(.v5)]),
    ]
)
"#;

    const CLASSIC: &str = r#"// !$*UTF8*$!
{
	archiveVersion = 1;
	objects = {
		F1 /* App.swift */ = {isa = PBXFileReference; path = App.swift; sourceTree = "<group>"; };
		F2 /* Shared.swift */ = {isa = PBXFileReference; path = ../Shared/Shared.swift; sourceTree = "<group>"; };
		F3 /* Widget.swift */ = {isa = PBXFileReference; path = Widget/Widget.swift; sourceTree = SOURCE_ROOT; };
		B1 = {isa = PBXBuildFile; fileRef = F1; };
		B2 = {isa = PBXBuildFile; fileRef = F2; };
		B3 = {isa = PBXBuildFile; fileRef = F2; };
		B4 = {isa = PBXBuildFile; fileRef = F3; };
		G0 = {isa = PBXGroup; children = (G1, F3, ); sourceTree = "<group>"; };
		G1 /* App */ = {isa = PBXGroup; children = (F1, F2, ); path = App; sourceTree = "<group>"; };
		S1 = {isa = PBXSourcesBuildPhase; files = (B1, B2, ); };
		S2 = {isa = PBXSourcesBuildPhase; files = (B3, B4, ); };
		C1 = {isa = XCBuildConfiguration; buildSettings = {SWIFT_DEFAULT_ACTOR_ISOLATION = MainActor; }; name = Release; };
		C2 = {isa = XCBuildConfiguration; buildSettings = {SWIFT_VERSION = 6.0; }; name = Release; };
		L1 = {isa = XCConfigurationList; buildConfigurations = (C1, ); defaultConfigurationName = Release; };
		L2 = {isa = XCConfigurationList; buildConfigurations = (C2, ); defaultConfigurationName = Release; };
		T1 = {isa = PBXNativeTarget; buildConfigurationList = L1; buildPhases = (S1, ); name = App; };
		T2 = {isa = PBXNativeTarget; buildPhases = (S2, ); name = "Widget Extension"; };
		P0 = {isa = PBXProject; buildConfigurationList = L2; mainGroup = G0; projectDirPath = ""; targets = (T1, T2, ); };
	};
	rootObject = P0;
}
"#;

    const SYNCHRONIZED: &str = r#"{
	objects = {
		E1 /* Exceptions for "Tool" folder in "Tests" target */ = {
			isa = PBXFileSystemSynchronizedBuildFileExceptionSet;
			membershipExceptions = (
				main.swift,
			);
			target = T2;
		};
		E2 = {isa = PBXFileSystemSynchronizedBuildFileExceptionSet; membershipExceptions = (Extra.swift, ); target = T3; };
		R1 = {isa = PBXFileSystemSynchronizedRootGroup; exceptions = (E1, ); path = Tool; sourceTree = "<group>"; };
		R2 = {isa = PBXFileSystemSynchronizedRootGroup; path = Tests; sourceTree = "<group>"; };
		R3 = {isa = PBXFileSystemSynchronizedRootGroup; exceptions = (E2, ); path = "Kit Sources"; sourceTree = "<group>"; };
		G0 = {isa = PBXGroup; children = (R1, R2, R3, ); sourceTree = "<group>"; };
		T1 = {isa = PBXNativeTarget; fileSystemSynchronizedGroups = (R1, ); name = Tool; };
		T2 = {isa = PBXNativeTarget; fileSystemSynchronizedGroups = (R1, R2, ); name = Tests; };
		T3 = {isa = PBXNativeTarget; name = Kit; };
		T4 = {isa = PBXNativeTarget; fileSystemSynchronizedGroups = (R3, ); name = Other; };
		P0 = {isa = PBXProject; mainGroup = G0; targets = (T1, T2, T3, T4, ); };
	};
	rootObject = P0;
}
"#;

    fn names<'a>(modules: &'a [Target], assigned: &FileTargets, slot: usize) -> Vec<&'a str> {
        assigned.at(slot).iter().map(|&module| modules[module as usize].name.as_str()).collect()
    }

    #[test]
    fn fileTargets_WithXcprojMembership_PlacesOnlyCompiledSourcesInTheirTargets() {
        let text = r#"{
            // Synchronized folders share files and can override membership per target.
            "default-configuration": "Release",
            "configurations": ["Debug", "Release",],
            "files": [
                {
                    "kind": "folder", "path": "Shared",
                    "target-membership": ["App", "App Tests"],
                    "opaque-folders": ["Resources"],
                    "membership-exceptions": [
                        {"target": "App Tests", "exclusions": ["AppOnly.swift", "Nested/Skip.swift"]},
                        {"build-phase": "App Tests/resources", "exclusions": ["Both.swift"]},
                    ],
                },
                {"kind": "folder", "path": "Kit", "target-membership": ["Kit"],
                    "membership-exceptions": [{"build-phase": "id:TEST-SOURCES", "inclusions": ["Helper.swift"]}]},
                {"kind": "group", "name": "Sources", "path": "Explicit", "children": [
                    {"path": "\u004d\u00e9mo\ud83d\ude80.swift",
                        "target-membership": ["App/compile-sources", {"build-phase": "id:TEST-SOURCES"}]},
                    {"path": "Resource.swift", "target-membership": ["App/resources"]},
                    {"path": "<PROJECT>/Root.swift", "target-membership": ["App/compile-sources"]},
                    {"path": "<PRODUCTS>/Generated.swift", "target-membership": ["App/compile-sources"]},
                ]},
            ],
            "targets": [
                {"name": "App", "product-type": "application", "dependencies": [
                    "Kit", {"target": "Companion", "platforms": ["ios"]},
                    {"kind": "package", "package": "LocalLib", "product-name": "LocalAPI"},
                ], "package-product-members": [
                    {"package": "RemoteLib", "product-name": "RemoteAPI", "build-phase": {"build-phase": "frameworks"}},
                ]},
                {"name": "App Tests", "product-type": "bundle.unit-test",
                    "build-phases": [{"kind": "compile-sources", "id": "TEST-SOURCES"}]},
                {"name": "Kit", "full-product-type": "com.apple.product-type.framework",
                    "build-settings": {"PRODUCT_MODULE_NAME": "CustomKit"}},
            ],
            "packages": [
                {"kind": "local", "path": "../LocalLib"},
                {"kind": "remote", "repository": "https://example.com/RemoteLib.git"},
            ],
        }"#;
        let file = Path::new("/workspace/Apps/App.xcodeproj/project.xcproj");
        let mut layout = Layout::default();
        layout.add_xcode_at("Apps", text, Some(file)).unwrap();

        assert_eq!(layout.targets()[0].uses, ["Kit", "Companion", "LocalAPI", "LocalLib", "RemoteAPI", "RemoteLib"]);
        assert_eq!(layout.targets()[2].exports, ["CustomKit"]);
        assert_eq!(
            layout.targets().iter().map(|target| target.kind).collect::<Vec<_>>(),
            [TargetKind::Executable, TargetKind::Test, TargetKind::Library]
        );
        assert_eq!(xcode_local_packages(file, text), ["../LocalLib"]);
        assert_eq!(layout.membership("Apps/Shared/Both.swift"), Some(true));
        assert_eq!(layout.membership("Apps/Shared/AppOnly.swift"), Some(false));
        let paths = [
            "Apps/Shared/Both.swift",
            "Apps/Shared/AppOnly.swift",
            "Apps/Shared/Nested/Skip.swift",
            "Apps/Kit/Helper.swift",
            "Apps/Explicit/Mémo🚀.swift",
            "Apps/Root.swift",
            "Apps/Explicit/Resource.swift",
            "Apps/Shared/Resources/NotCompiled.swift",
            "Apps/Generated.swift",
        ];
        let (modules, assigned) = layout.file_targets(&paths);
        assert_eq!(names(&modules, &assigned, 0), ["App", "App Tests"]);
        assert_eq!(names(&modules, &assigned, 1), ["App"]);
        assert_eq!(names(&modules, &assigned, 2), ["App"]);
        assert_eq!(names(&modules, &assigned, 3), ["App Tests", "Kit"]);
        assert_eq!(names(&modules, &assigned, 4), ["App", "App Tests"]);
        assert_eq!(names(&modules, &assigned, 5), ["App"]);
        for (slot, path) in paths.iter().enumerate().skip(6) {
            assert_eq!(assigned.at(slot), [0], "{path}");
        }
    }

    #[test]
    fn addXcodeAt_WithXcprojConfigurations_ResolvesInlineSettingsAndXcconfigs() {
        let root = std::env::temp_dir().join(format!("regula-xcproj-configurations-{}", std::process::id()));
        let manifest = root.join("Apps/App.xcodeproj/project.xcproj");
        let configs = root.join("Apps/Configurations");
        std::fs::create_dir_all(&configs).unwrap();
        std::fs::write(configs.join("Base.xcconfig"), "#include \"Versions.xcconfig\"\nSDKROOT = iphoneos\n").unwrap();
        std::fs::write(
            configs.join("Versions.xcconfig"),
            "SWIFT_VERSION = 5.1\nMIN_IOS = 16.1.2\nIPHONEOS_DEPLOYMENT_TARGET = $(MIN_IOS)\nWATCHOS_DEPLOYMENT_TARGET = 10\n",
        )
        .unwrap();
        std::fs::write(
            configs.join("Target.xcconfig"),
            "SWIFT_VERSION[config=Release] = 5.2\nSWIFT_DEFAULT_ACTOR_ISOLATION = MainActor\nIPHONEOS_DEPLOYMENT_TARGET = 17.0\n",
        )
        .unwrap();
        let text = r#"{
            "configurations": [
                {"name": "Debug", "file": "Config/Base.xcconfig"},
                {"name": "Release", "file": "id:BASE"},
            ],
            "default-configuration": "Release",
            "files": [
                {"kind": "group", "name": "Config", "path": "Configurations", "children": [
                    {"path": "Base.xcconfig", "id": "BASE"},
                ]},
                {"kind": "folder", "path": "Configurations", "id": "CONFIGS"},
            ],
            "build-settings": {"SWIFT_ENABLE_BARE_SLASH_REGEX": "NO"},
            "targets": [
                {
                    "name": "App",
                    "specialized-configurations": [
                        {"name": "Release", "file": {"anchor": "id:CONFIGS", "relative-path": "Target.xcconfig"}},
                    ],
                    "build-settings": {
                        "OTHER_SWIFT_FLAGS": ["$(inherited)", "-enable-upcoming-feature", "BareSlashRegexLiterals"],
                        "SUPPORTED_PLATFORMS[config=Release]": ["macosx", "xros"],
                        "SUPPORTED_PLATFORMS": ["watchos", "watchsimulator"],
                        "SUPPORTS_MACCATALYST[config=Release]": "YES",
                        "IPHONEOS_DEPLOYMENT_TARGET": "$(inherited)",
                        "MACOSX_DEPLOYMENT_TARGET": 14.1,
                    },
                },
                {"name": "Mixed", "build-settings": {"SWIFT_VERSION[config=Debug]": "6.0"}},
                {"name": "QualifiedSDKs", "build-settings": {
                    "SDKROOT[sdk=appletvos*]": "appletvos",
                    "SDKROOT[sdk=watchos*]": "watchos",
                }},
            ],
        }"#;
        let mut layout = Layout::default();
        layout.add_xcode_at("Apps", text, Some(&manifest)).unwrap();
        std::fs::remove_dir_all(root).unwrap();

        assert_eq!(layout.targets()[0].swift_versions, ["5.1", "5.2"]);
        assert_eq!(layout.targets()[0].swift_version.as_deref(), Some("5.2"));
        assert_eq!(layout.targets()[0].isolation.as_deref(), Some("MainActor"));
        assert_eq!(
            minimums(&layout.targets()[0].deployment),
            [
                (Family::MacOs, Some(Version::new(14, 1)), false),
                (Family::Ios, Some(Version::new(16, 1).with_patch(2)), false),
                (Family::WatchOs, Some(Version::new(10, 0)), false),
                (Family::VisionOs, None, true),
                (Family::Catalyst, None, true),
            ]
        );
        assert_eq!(layout.targets()[1].swift_versions, ["6.0", "5.1"]);
        assert_eq!(
            layout.modes().collect::<Vec<_>>(),
            [Some(LanguageMode::Swift5BareSlashRegex), Some(LanguageMode::Unknown), Some(LanguageMode::Swift5),]
        );
        assert_eq!(families(layout.platforms()), Family::ALL);
    }

    #[test]
    fn addXcodeAt_WithMalformedXcproj_ReportsAnErrorWithoutAddingTargets() {
        let file = Path::new("App.xcodeproj/project.xcproj");
        let mut layout = Layout::default();
        for malformed in [
            r#"{"targets": [{"name":"A"} {"name":"B"}]}"#,
            r#"{"targets": [{"name":"\ud800"}]}"#,
            r#"{"targets": [{"name":"A"}, {}]}"#,
            r#"{"files": []} /* unterminated"#,
            r#"{"files": [], "extra": 03}"#,
        ] {
            assert!(layout.add_xcode_at("", malformed, Some(file)).is_err(), "{malformed}");
            assert!(layout.targets().is_empty());
        }
    }

    #[test]
    fn read_WithAPackage_NamesEachTargetWithItsSettings() {
        let package = Package::read(&SourceFile::parse("Package.swift", PACKAGE.to_string()));

        let described: Vec<String> = package
            .targets
            .iter()
            .map(|target| {
                format!(
                    "{} {:?} {:?} {:?}",
                    target.target.name, target.path, target.target.isolation, target.target.swift_version
                )
            })
            .collect();
        assert_eq!(
            described,
            [
                "Core None Some(\"MainActor\") Some(\"6\")",
                "Custom Some(\"Lib/Custom\") Some(\"nonisolated\") Some(\"6\")",
                "CoreTests None None Some(\"5\")",
            ]
        );
    }

    #[test]
    fn fileTargets_WithAPackage_PutsEachFileInItsTarget() {
        let mut layout = Layout::default();
        layout.add_package("Kit", Package::read(&SourceFile::parse("Kit/Package.swift", PACKAGE.to_string())));

        let paths = [
            "Kit/Sources/Core/A.swift",
            "Kit/Lib/Custom/B.swift",
            "Kit/Tests/CoreTests/C.swift",
            "Kit/Sources/Generated/D.swift",
            "Kit/Package.swift",
            "Kit/Sources/Core/E.swift",
            "Kit/Sources/Generated/F.swift",
        ];
        let (modules, assigned) = layout.file_targets(&paths);

        assert_eq!(assigned.at(0), assigned.at(5));
        assert_eq!(assigned.at(3), assigned.at(6));
        assert_eq!(names(&modules, &assigned, 0), ["Core"]);
        assert_eq!(names(&modules, &assigned, 1), ["Custom"]);
        assert_eq!(names(&modules, &assigned, 2), ["CoreTests"]);
        assert_eq!(names(&modules, &assigned, 3), ["Generated"]);
        assert_eq!(assigned.at(4), [0]);
    }

    #[test]
    fn fileTargets_WithAClassicProject_KeepsTargetsThatShareAFileSeparate() {
        let mut layout = Layout::default();
        layout.add_xcode("ios", CLASSIC).unwrap();

        let paths = ["ios/App/App.swift", "ios/Shared/Shared.swift", "ios/Widget/Widget.swift", "ios/Other.swift"];
        let (modules, assigned) = layout.file_targets(&paths);

        let app = assigned.at(0)[0];
        let widget = assigned.at(2)[0];
        assert_ne!(app, widget);
        assert_eq!(assigned.at(1), [app, widget]);
        assert_eq!(assigned.at(3), [0]);
        assert_eq!(
            modules[app as usize],
            Target {
                name: "App".to_string(),
                isolation: Some("MainActor".to_string()),
                isolation_unsettled: false,
                swift_version: Some("6.0".to_string()),
                swift_versions: vec!["6.0".to_string()],
                uses: Vec::new(),
                exports: Vec::new(),
                ..Target::default()
            }
        );
        let widget = &modules[widget as usize];
        assert_eq!(widget.name, "Widget Extension");
        assert_eq!(widget.swift_version.as_deref(), Some("6.0"));
        assert_eq!(widget.swift_versions, ["6.0"]);
    }

    #[test]
    fn fileTargets_WithOverlappingMembershipRules_ListsEachTargetOnce() {
        let path = "Tool/main.swift";
        let mut layout = Layout::default();
        layout.add_xcode("", SYNCHRONIZED).unwrap();
        layout.files.insert(path.to_string(), vec![0, 0]);

        let (modules, assigned) = layout.file_targets(&[path]);

        assert_eq!(names(&modules, &assigned, 0), ["Tool"]);
    }

    #[test]
    fn addXcode_WithConfigurationsThatDiffer_KeepsEveryVersion() {
        let mut layout = Layout::default();
        let text = r#"{
	objects = {
		C1 = {isa = XCBuildConfiguration; buildSettings = {SWIFT_VERSION = 5.0; }; name = Debug; };
		C2 = {isa = XCBuildConfiguration; buildSettings = {}; name = Release; };
		C3 = {isa = XCBuildConfiguration; buildSettings = {SWIFT_VERSION = 4.2; }; name = Debug; };
		C4 = {isa = XCBuildConfiguration; buildSettings = {SWIFT_VERSION = 6.0; }; name = Release; };
		L1 = {isa = XCConfigurationList; buildConfigurations = (C1, C2, ); defaultConfigurationName = Debug; };
		L2 = {isa = XCConfigurationList; buildConfigurations = (C3, C4, ); defaultConfigurationName = Debug; };
		T1 = {isa = PBXNativeTarget; buildConfigurationList = L1; name = App; };
		P0 = {isa = PBXProject; buildConfigurationList = L2; targets = (T1, ); };
	};
	rootObject = P0;
}"#;

        layout.add_xcode("", text).unwrap();

        assert_eq!(layout.targets()[0].swift_version.as_deref(), Some("5.0"));
        assert_eq!(layout.targets()[0].swift_versions, ["5.0", "6.0"]);
    }

    #[test]
    fn addXcode_WithAnOtherSwiftFlagsList_EnablesBareSlashRegex() {
        let text = r#"{
	objects = {
		C = {isa = XCBuildConfiguration; buildSettings = {
			SWIFT_VERSION = 5.0;
			SWIFT_ENABLE_BARE_SLASH_REGEX = NO;
			OTHER_SWIFT_FLAGS = ("$(inherited)", "-enable-upcoming-feature", BareSlashRegexLiterals, );
		}; };
		L = {isa = XCConfigurationList; buildConfigurations = (C, ); };
		T = {isa = PBXNativeTarget; buildConfigurationList = L; name = App; };
		P = {isa = PBXProject; targets = (T, ); };
	};
	rootObject = P;
}"#;
        let mut layout = Layout::default();

        layout.add_xcode("", text).unwrap();

        assert_eq!(layout.modes, [Some(LanguageMode::Swift5BareSlashRegex)]);
    }

    #[test]
    fn addXcodeAt_WithConfigConditions_ResolvesEachTargetsSwiftSettingsByConfiguration() {
        let root = std::env::temp_dir().join(format!("regula-config-filter-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("Target.xcconfig"),
            "SWIFT_VERSION = 4.0\n\
             SWIFT_VERSION[config=Debug] = 5.0\n\
             SWIFT_VERSION[config=Deb*] = 4.2\n\
             SWIFT_VERSION[config=Release] = 5.1\n\
             SWIFT_ENABLE_BARE_SLASH_REGEX = NO\n\
             SWIFT_ENABLE_BARE_SLASH_REGEX[config=Debug] = YES\n\
             SWIFT_ENABLE_BARE_SLASH_REGEX[config=Release] = YES\n\
             SWIFT_DEFAULT_ACTOR_ISOLATION[config=Debug] = MainActor\n\
             SWIFT_DEFAULT_ACTOR_ISOLATION[config=Release] = nonisolated\n",
        )
        .unwrap();
        let text = r#"{
	objects = {
		X = {isa = PBXFileReference; path = Target.xcconfig; sourceTree = SOURCE_ROOT; };
		D = {isa = XCBuildConfiguration; baseConfigurationReference = X; name = Debug; };
		R = {isa = XCBuildConfiguration; baseConfigurationReference = X; name = Release; };
		L = {isa = XCConfigurationList; buildConfigurations = (D, R, ); defaultConfigurationName = Debug; };
		T = {isa = PBXNativeTarget; buildConfigurationList = L; name = App; };
		P = {isa = PBXProject; targets = (T, ); };
	};
	rootObject = P;
}"#;
        let mut layout = Layout::default();

        layout.add_xcode_at("", text, Some(&root.join("App.xcodeproj/project.pbxproj"))).unwrap();
        let _ = std::fs::remove_dir_all(root);

        let target = &layout.targets()[0];
        assert_eq!(target.swift_version.as_deref(), Some("5.0"));
        assert_eq!(target.swift_versions, ["5.0", "5.1"]);
        assert_eq!(target.isolation.as_deref(), Some("MainActor"));
        assert!(!target.isolation_unsettled);
        assert_eq!(layout.modes, [Some(LanguageMode::Swift5BareSlashRegex)]);
    }

    #[test]
    fn addXcode_WithDifferentProjectAndTargetDefaults_InheritsIsolationFromTheMatchingConfiguration() {
        let text = r#"{
	objects = {
		PD = {isa = XCBuildConfiguration; buildSettings = {SWIFT_DEFAULT_ACTOR_ISOLATION = nonisolated; }; name = Debug; };
		PR = {isa = XCBuildConfiguration; buildSettings = {SWIFT_DEFAULT_ACTOR_ISOLATION = MainActor; }; name = Release; };
		TR = {isa = XCBuildConfiguration; name = Release; };
		PL = {isa = XCConfigurationList; buildConfigurations = (PD, PR, ); defaultConfigurationName = Debug; };
		TL = {isa = XCConfigurationList; buildConfigurations = (TR, ); defaultConfigurationName = Release; };
		T = {isa = PBXNativeTarget; buildConfigurationList = TL; name = App; };
		F = {isa = PBXNativeTarget; name = Fallback; };
		P = {isa = PBXProject; buildConfigurationList = PL; targets = (T, F, ); };
	};
	rootObject = P;
}"#;
        let mut layout = Layout::default();

        layout.add_xcode("", text).unwrap();

        assert_eq!(layout.targets()[0].isolation.as_deref(), Some("MainActor"));
        assert_eq!(layout.targets()[1].isolation.as_deref(), Some("nonisolated"));
    }

    fn families(platforms: Platforms) -> Vec<Family> {
        Family::ALL.into_iter().filter(|&family| platforms.contains(family)).collect()
    }

    fn minimums(deployment: &Deployment) -> Vec<(Family, Option<Version>, bool)> {
        deployment.platforms().map(|(family, target)| (family, target.minimum, target.unresolved)).collect()
    }

    #[test]
    fn read_WithDeploymentVersions_RecordsEveryPackagePlatform() {
        let text = r#"let package = Package(
            name: "App",
            platforms: [.iOS("16.4.1"), .macOS(.v10_15), .tvOS(.v16), .watchOS(.v9), .visionOS(.v1), .macCatalyst("15.2"),],
            targets: [.target(name: "App"), .testTarget(name: "AppTests")]
        )"#;
        let mut layout = Layout::default();
        let manifest = SourceFile::parse("Package.swift", text.to_string());
        layout.add_package("", Package::read(&manifest));
        let (modules, assigned) = layout.file_targets(&["Sources/App/View.swift", "Tests/AppTests/ViewTests.swift"]);
        let expected = [
            (Family::MacOs, Some(Version::new(10, 15)), false),
            (Family::Ios, Some(Version::new(16, 4).with_patch(1)), false),
            (Family::TvOs, Some(Version::new(16, 0)), false),
            (Family::WatchOs, Some(Version::new(9, 0)), false),
            (Family::VisionOs, Some(Version::new(1, 0)), false),
            (Family::Catalyst, Some(Version::new(15, 2)), false),
        ];
        for slot in 0..2 {
            assert_eq!(minimums(&modules[assigned.at(slot)[0] as usize].deployment), expected);
        }
    }

    #[test]
    fn read_WithConditionalDependencies_UsesOnlyThePackageDeployment() {
        let text = r#"let package = Package(name: "App", platforms: [.iOS(.v17)], targets: [
            .target(name: "App", dependencies: [.product(name: "Kit", package: "Kit", condition: .when(platforms: [.tvOS]))]),
        ])"#;
        let manifest = SourceFile::parse("Package.swift", text.to_string());
        let package = Package::read(&manifest);

        assert_eq!(families(package.platforms), [Family::Ios, Family::TvOs]);
        assert_eq!(minimums(&package.deployment), [(Family::Ios, Some(Version::new(17, 0)), false)]);
    }

    #[test]
    fn read_WithDynamicOrMissingDeployment_DoesNotAssumeAVersion() {
        let introduced =
            Introduced::new(Version::new(13, 0), Version::new(16, 0), Version::new(16, 0), Version::new(9, 0));
        for text in [
            r#"let package = Package(name: "App")"#,
            r#"let package = Package(name: "App", platforms: required)"#,
            r#"let package = Package(name: "App", platforms: [.iOS(required)])"#,
            r#"let package = Package(name: "App", platforms: [.iOS(.v16)] + extra)"#,
            r#"let package = Package(name: "App", platforms: [.iOS(.v16.other)])"#,
            r#"let package = Package(name: "App", platforms: [.iOS("16.4.invalid")])"#,
            r#"let package = Package(name: "App", platforms: [.iOS("\(major).0")])"#,
            r#"let package = Package(name: "App", platforms: [.iOS(.v16), .driverKit(.v22)])"#,
        ] {
            let manifest = SourceFile::parse("Package.swift", text.to_string());
            assert_eq!(introduced.judge(&Package::read(&manifest).deployment), None, "{text}");
        }
    }

    #[test]
    fn judge_WithExplicitCatalystAndVisionThresholds_UsesTheirOwnVersions() {
        let introduced =
            Introduced::new(Version::new(13, 0), Version::new(16, 0), Version::new(16, 0), Version::new(9, 0));
        let mut deployment = Deployments::default();
        deployment.note(Family::VisionOs, Some(Version::new(1, 0)));
        deployment.note(Family::Catalyst, Some(Version::new(16, 4).with_patch(1)));
        let deployment = deployment.finish();
        let catalyst = introduced.with_platform(Family::Catalyst, Version::new(16, 4).with_patch(1));

        assert_eq!(introduced.judge(&deployment), None);
        assert_eq!(catalyst.judge(&deployment), Some(true));
        assert_eq!(catalyst.with_platform(Family::VisionOs, Version::new(2, 0)).judge(&deployment), Some(false));
        assert_eq!(
            introduced.with_platform(Family::Catalyst, Version::new(16, 4).with_patch(2)).judge(&deployment),
            Some(false)
        );
    }

    #[test]
    fn fileTargets_WithPbxprojDeployment_KeepsSettingsOfSharedTargetsSeparate() {
        let text = CLASSIC.replace(
            "SWIFT_DEFAULT_ACTOR_ISOLATION = MainActor;",
            "SDKROOT = iphoneos; SUPPORTED_PLATFORMS = (iphoneos, iphonesimulator, macosx, appletvos, watchos, xros); \
             IPHONEOS_DEPLOYMENT_TARGET = 17.2; MACOSX_DEPLOYMENT_TARGET = 14; TVOS_DEPLOYMENT_TARGET = 17; \
             WATCHOS_DEPLOYMENT_TARGET = 10; XROS_DEPLOYMENT_TARGET = 1.0.1; SUPPORTS_MACCATALYST = YES;",
        ).replace("SWIFT_VERSION = 6.0;", "SDKROOT = iphoneos; IPHONEOS_DEPLOYMENT_TARGET = 16.4;");
        let mut layout = Layout::default();
        layout.add_xcode("ios", &text).unwrap();
        let (modules, assigned) = layout.file_targets(&["ios/Shared/Shared.swift", "ios/Other.swift"]);
        let [app, widget] = assigned.at(0) else { panic!("expected two source targets") };

        assert_eq!(
            minimums(&modules[*app as usize].deployment),
            [
                (Family::MacOs, Some(Version::new(14, 0)), false),
                (Family::Ios, Some(Version::new(17, 2)), false),
                (Family::TvOs, Some(Version::new(17, 0)), false),
                (Family::WatchOs, Some(Version::new(10, 0)), false),
                (Family::VisionOs, Some(Version::new(1, 0).with_patch(1)), false),
                (Family::Catalyst, None, true),
            ]
        );
        assert_eq!(minimums(&modules[*widget as usize].deployment), [(Family::Ios, Some(Version::new(16, 4)), false)]);
        assert!(minimums(&modules[assigned.at(1)[0] as usize].deployment).is_empty());
    }

    #[test]
    fn ofXcode_WithSdkRootAndSupportedPlatforms_CollectsTheirFamiliesWithoutParsing() {
        let text =
            "buildSettings = {SDKROOT = iphoneos; SUPPORTED_PLATFORMS = \"watchos watchsimulator\"; SDKROOT = auto; };";

        assert_eq!(families(Platforms::of_xcode(text)), [Family::Ios, Family::WatchOs]);
    }

    #[test]
    fn addXcode_WithSdkRootAndSupportedPlatforms_CollectsTheirFamilies() {
        let mut layout = Layout::default();
        let text = r#"{
	objects = {
		C1 = {isa = XCBuildConfiguration; buildSettings = {SDKROOT = iphoneos; }; name = Debug; };
		C2 = {isa = XCBuildConfiguration; buildSettings = {SUPPORTED_PLATFORMS = "watchos watchsimulator"; }; name = Debug; };
		C3 = {isa = XCBuildConfiguration; buildSettings = {SDKROOT = auto; }; name = Debug; };
		L1 = {isa = XCConfigurationList; buildConfigurations = (C1, ); defaultConfigurationName = Debug; };
		L2 = {isa = XCConfigurationList; buildConfigurations = (C2, ); defaultConfigurationName = Debug; };
		L3 = {isa = XCConfigurationList; buildConfigurations = (C3, ); defaultConfigurationName = Debug; };
		T1 = {isa = PBXNativeTarget; buildConfigurationList = L1; name = App; };
		T2 = {isa = PBXNativeTarget; buildConfigurationList = L2; name = Watch; };
		P0 = {isa = PBXProject; buildConfigurationList = L3; targets = (T1, T2, ); };
	};
	rootObject = P0;
}"#;

        layout.add_xcode("", text).unwrap();

        assert_eq!(families(layout.platforms), [Family::Ios, Family::WatchOs]);
    }

    #[test]
    fn addXcodeAt_WithLayeredXcconfigs_ResolvesSwiftVersionsAndPlatforms() {
        let root = std::env::temp_dir().join(format!("regula-xcconfig-platforms-{}", std::process::id()));
        std::fs::create_dir_all(root.join("App.xcodeproj")).unwrap();
        for (name, settings) in [
            ("Debug", "SWIFT_VERSION = $(DEBUG_SWIFT)\nSDKROOT = iphoneos\nIPHONEOS_DEPLOYMENT_TARGET = 16.3\n"),
            (
                "Release",
                "SWIFT_VERSION = 6.0\nROOT_SDK = iphoneos\nPLATFORMS = watchos watchsimulator\nIPHONEOS_DEPLOYMENT_TARGET = 17.4\n",
            ),
            (
                "Target",
                "#include \"Versions.xcconfig\"\nSDKROOT = $(ROOT_SDK)\nSUPPORTED_PLATFORMS = $(PLATFORMS)\nIPHONEOS_DEPLOYMENT_TARGET = $(inherited)\n",
            ),
            ("Versions", "#include? \"Local.xcconfig\"\nWATCHOS_DEPLOYMENT_TARGET[config=Release] = 10.2\n"),
        ] {
            std::fs::write(root.join(format!("{name}.xcconfig")), settings).unwrap();
        }
        let text = r#"{
	objects = {
		XD = {isa = PBXFileReference; path = Debug.xcconfig; sourceTree = SOURCE_ROOT; };
		XR = {isa = PBXFileReference; path = Release.xcconfig; sourceTree = SOURCE_ROOT; };
		XT = {isa = PBXFileSystemSynchronizedRootGroup; path = ""; sourceTree = SOURCE_ROOT; };
		PD = {isa = XCBuildConfiguration; baseConfigurationReference = XD; buildSettings = {DEBUG_SWIFT = 5.0; }; name = Debug; };
		PR = {isa = XCBuildConfiguration; baseConfigurationReference = XR; name = Release; };
		TD = {isa = XCBuildConfiguration; buildSettings = {DEBUG_SWIFT = 5.1; }; name = Debug; };
		TR = {isa = XCBuildConfiguration; baseConfigurationReferenceAnchor = XT; baseConfigurationReferenceRelativePath = Target.xcconfig; name = Release; buildSettings = {IPHONEOS_DEPLOYMENT_TARGET = "$(inherited)"; }; };
		LP = {isa = XCConfigurationList; buildConfigurations = (PD, PR, ); defaultConfigurationName = Debug; };
		LT = {isa = XCConfigurationList; buildConfigurations = (TD, TR, ); defaultConfigurationName = Release; };
		T1 = {isa = PBXNativeTarget; buildConfigurationList = LT; name = App; };
		T2 = {isa = PBXNativeTarget; name = Inherited; };
		P0 = {isa = PBXProject; buildConfigurationList = LP; targets = (T1, T2, ); };
	};
	rootObject = P0;
}"#;
        let mut layout = Layout::default();
        layout.add_xcode_at("", text, Some(&root.join("App.xcodeproj/project.pbxproj"))).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(layout.targets()[0].swift_version.as_deref(), Some("6.0"));
        assert_eq!(layout.targets()[0].swift_versions, ["5.1", "6.0"]);
        assert_eq!(layout.targets()[1].swift_version.as_deref(), Some("5.0"));
        assert_eq!(layout.targets()[1].swift_versions, ["5.0", "6.0"]);
        assert_eq!(families(layout.platforms), [Family::Ios, Family::WatchOs]);
        assert_eq!(
            minimums(&layout.targets()[0].deployment),
            [(Family::Ios, Some(Version::new(16, 3)), false), (Family::WatchOs, Some(Version::new(10, 2)), false),]
        );
    }

    #[test]
    fn addXcodeAt_WithAnUnresolvedConfiguration_RetainsTheOtherConfigurationsMinimum() {
        let root = std::env::temp_dir().join(format!("regula-deployment-unresolved-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Release.xcconfig"), "#include \"Missing.xcconfig\"\n").unwrap();
        let text = r#"{
    objects = {
        X = {isa = PBXFileReference; path = Release.xcconfig; sourceTree = SOURCE_ROOT; };
        CD = {isa = XCBuildConfiguration; name = Debug; buildSettings = {SDKROOT = iphoneos; IPHONEOS_DEPLOYMENT_TARGET = 16; }; };
        CR = {isa = XCBuildConfiguration; name = Release; baseConfigurationReference = X;
            buildSettings = {SDKROOT = iphoneos; SUPPORTED_PLATFORMS = iphoneos; SUPPORTS_MACCATALYST = NO; }; };
        C = {isa = XCBuildConfiguration; name = Release; buildSettings = {IPHONEOS_DEPLOYMENT_TARGET = 17; }; };
        L = {isa = XCConfigurationList; buildConfigurations = (CD, CR); defaultConfigurationName = Release; };
        P = {isa = XCConfigurationList; buildConfigurations = (C); defaultConfigurationName = Release; };
        T = {isa = PBXNativeTarget; name = App; buildConfigurationList = L; };
        R = {isa = PBXProject; targets = (T); buildConfigurationList = P; };
    };
    rootObject = R;
}"#;
        let manifest = root.join("App.xcodeproj/project.pbxproj");
        let mut layout = Layout::default();
        layout.add_xcode_at("", text, Some(&manifest)).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        let deployment = &layout.targets()[0].deployment;
        let introduced =
            Introduced::new(Version::new(13, 0), Version::new(16, 0), Version::new(16, 0), Version::new(9, 0));

        assert_eq!(minimums(deployment), [(Family::Ios, Some(Version::new(16, 0)), true)]);
        assert_eq!(introduced.judge(deployment), None);
        assert_eq!(introduced.with_platform(Family::Ios, Version::new(16, 1)).judge(deployment), Some(false));
    }

    #[test]
    fn readXcconfig_WithUrlsAndQuotedSlashes_PreservesTheFlags() {
        let file = std::env::temp_dir().join(format!("regula-xcconfig-urls-{}.xcconfig", std::process::id()));
        let flags = r#"-DWEB=https://example.test -DLOCAL=file:///tmp/a -DQUOTED="a\"//b" -DSINGLE='//c'"#;
        std::fs::write(&file, format!("// comment\nOTHER_SWIFT_FLAGS = {flags} // trailing comment\n")).unwrap();
        let configs = Xcconfigs::default();
        let layer = configs.layer(Some(file.clone()));
        let (assignments, complete) = layer.assignments(&configs).unwrap();
        let _ = std::fs::remove_file(file);

        assert!(*complete);
        assert_eq!(assignments.as_slice(), [("OTHER_SWIFT_FLAGS".to_string(), None, flags.to_string())]);
    }

    #[test]
    fn addXcode_WithCyclicGroups_SkipsTheAffectedFiles() {
        let text = CLASSIC.replace("children = (F1, F2, );", "children = (G0, F1, F2, );");
        let mut layout = Layout::default();
        layout.add_xcode("ios", &text).unwrap();

        let (modules, assigned) =
            layout.file_targets(&["ios/App/App.swift", "ios/Shared/Shared.swift", "ios/Widget/Widget.swift"]);

        assert_eq!(assigned.at(0), [0]);
        assert_eq!(assigned.at(1), [0]);
        assert_eq!(names(&modules, &assigned, 2), ["Widget Extension"]);
    }

    macro_rules! package_platforms {
        ($($test:ident: $manifest:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let package = Package::read(&SourceFile::parse("Package.swift", $manifest.to_string()));
                    assert_eq!(families(package.platforms), $expected);
                }
            )*
        };
    }

    package_platforms! {
        read_WithPlatforms_CollectsEachFamily:
            "let p = Package(name: \"A\", platforms: [.iOS(.v15), .macOS(\"12.0\"), .visionOS(.v1)])\n"
            => [Family::MacOs, Family::Ios, Family::VisionOs],
        read_WithoutPlatforms_CollectsNone: "let p = Package(name: \"A\", targets: [.target(name: \"A\")])\n" => [],
        read_WithCatalystAndDriverKit_CountsOnlyCatalyst:
            "let p = Package(name: \"A\", platforms: [.macCatalyst(.v13), .driverKit(.v22)])\n"
            => [Family::Catalyst],
        read_WithAConditionalPlatform_CollectsIt:
            "let p = Package(name: \"A\", targets: [.target(name: \"A\", dependencies: [.product(name: \"B\", package: \"B\", condition: .when(platforms: [.tvOS]))])])\n"
            => [Family::TvOs],
    }

    macro_rules! manifest_modes {
        ($($test:ident: $path:expr, $text:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    assert_eq!(manifest_mode($path, $text), $expected);
                }
            )*
        };
    }

    manifest_modes! {
        manifestMode_WithToolsVersion5_IsSwift5: "Package.swift", "// swift-tools-version:5.9\n" => Some(LanguageMode::Swift5),
        manifestMode_WithToolsVersion4Dot2_IsSwift5: "Package.swift", "// swift-tools-version:4.2\n" => Some(LanguageMode::Swift5),
        manifestMode_WithToolsVersion6_IsSwift6: "Package.swift", "// swift-tools-version: 6.0\n" => Some(LanguageMode::Swift6),
        manifestMode_WithAByteOrderMark_ReadsTheToolsVersion: "Kit/Package.swift", "\u{feff}//swift-tools-version:6.1\n" => Some(LanguageMode::Swift6),
        manifestMode_WithNoToolsVersion_IsNone: "Package.swift", "let p = 1\n" => None,
        manifestMode_WithAFileThatIsNotAManifest_IsNone: "Sources/A.swift", "// swift-tools-version:6.0\n" => None,
    }

    macro_rules! package_versions {
        ($($test:ident: $manifest:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let package = Package::read(&SourceFile::parse("Package.swift", $manifest.to_string()));

                    assert_eq!(package.swift_version.as_deref(), $expected);
                }
            )*
        };
    }

    package_versions! {
        read_WithLanguageModesV5AndV6_TakesTheNewest: "// swift-tools-version:6.0\nlet p = Package(swiftLanguageModes: [.v5, .v6])\n" => Some("6"),
        read_WithLanguageModesV6AndV5_TakesTheNewest: "// swift-tools-version:6.0\nlet p = Package(swiftLanguageModes: [.v6, .v5])\n" => Some("6"),
        read_WithLanguageVersionsV4Dot2AndV5_TakesTheNewest: "// swift-tools-version:5.9\nlet p = Package(swiftLanguageVersions: [.v4_2, .v5])\n" => Some("5"),
        read_WithNoLanguageModes_TakesTheToolsVersion: "// swift-tools-version:5.10\nlet p = Package(name: \"A\")\n" => Some("5"),
        read_WithNoToolsVersion_HasNoVersion: "let p = Package(name: \"A\")\n" => None,
    }

    #[test]
    fn fileTargets_WithAPackageManifest_KeepsLocalizationResourcesAndKindsPerTarget() {
        let manifest = SourceFile::parse(
            "Package.swift",
            r#"let package = Package(
                name: "Kit", defaultLocalization: "en",
                targets: [
                    .target(name: "Core", resources: [.process("Resources", localization: .base)]),
                    .executableTarget(name: "Tool", path: "Tools/Tool", resources: [.copy("Data")]),
                    .testTarget(name: "CoreTests", resources: []),
                    .target(name: "Utility", swiftSettings: settings(resources: [.process("Other")])),
                    .target(name: "Computed", resources: [.copy("Data")] + extraResources),
                    .target(name: "Nil", resources: nil),
                ]
            )"#
            .to_string(),
        );
        let package = Package::read(&manifest);
        let borrowed = Layout::of_package("Kit", &package);
        let mut built = Layout::default();
        built.add_package("Kit", package);
        let paths = [
            "Kit/Sources/Core/Views.swift",
            "Kit/Tools/Tool/main.swift",
            "Kit/Tests/CoreTests/Tests.swift",
            "Kit/Sources/Utility/Utility.swift",
            "Kit/Sources/Computed/Computed.swift",
            "Kit/Sources/Nil/Nil.swift",
            "Kit/Sources/Implicit/Other.swift",
        ];
        let library = TargetKind::Library;
        for layout in [borrowed, built] {
            let (targets, assigned) = layout.file_targets(&paths);
            let found: Vec<_> = (0..paths.len())
                .map(|slot| {
                    let target = &targets[assigned.at(slot)[0] as usize];
                    (target.kind, target.package_default_localization.as_deref(), target.has_package_resources)
                })
                .collect();
            assert_eq!(
                found,
                [
                    (library, Some("en"), true),
                    (TargetKind::Executable, Some("en"), true),
                    (TargetKind::Test, Some("en"), false),
                    (library, Some("en"), false),
                    (library, Some("en"), false),
                    (library, Some("en"), false),
                    (TargetKind::Unknown, None, false),
                ]
            );
        }
    }

    #[test]
    fn read_WithoutALiteralPackageDefaultLocalization_OnlyRecordsResources() {
        for name_and_localization in [
            r#"name: "Kit""#,
            r#"name: "Kit", defaultLocalization: nil"#,
            r#"name: "Kit", defaultLocalization: locale"#,
            r#"name: "Kit", defaultLocalization: "en" + region"#,
            r#"name: "Kit", defaultLocalization: """#,
            r#"name: displayName(defaultLocalization: "en")"#,
        ] {
            let text = format!(
                "let p = Package({name_and_localization}, targets: [.target(name: \"Core\", resources: [.process(\"Resources\")])])"
            );
            let package = Package::read(&SourceFile::parse("Package.swift", text));
            let target = package.targets().next().unwrap();
            assert_eq!(target.package_default_localization, None, "{name_and_localization}");
            assert!(target.has_package_resources);
        }
    }

    #[test]
    fn membership_WithXcodeApplicationsAndTools_RecordsTheirExecutableKind() {
        let text = CLASSIC
            .replace("name = App; }", "name = App; productType = com.apple.product-type.application; }")
            .replace("name = \"Widget Extension\"; }", "name = Widget; productType = com.apple.product-type.tool; }");
        let mut layout = Layout::default();
        layout.add_xcode("ios", &text).unwrap();
        assert_eq!(layout.targets().len(), 2);
        for target in layout.targets() {
            assert_eq!(target.kind, TargetKind::Executable);
            assert_eq!(target.package_default_localization, None);
            assert!(!target.has_package_resources);
        }
    }

    #[test]
    fn membership_WithATestTargetOfAProject_TellsTestFilesFromOthersAndLeavesTheRestUnknown() {
        let mut layout = Layout::default();
        let text = SYNCHRONIZED
            .replace("name = Tests; }", "name = Tests; productType = \"com.apple.product-type.bundle.unit-test\"; }");
        layout.add_xcode("", &text).unwrap();

        assert_eq!(layout.membership("Tool/main.swift"), Some(false));
        assert_eq!(layout.membership("Tool/Command.swift"), Some(true));
        assert_eq!(layout.membership("Tests/CommandTests.swift"), Some(true));
        assert_eq!(layout.membership("Elsewhere/A.swift"), None);
        assert!(layout.outside_tests("Tool/main.swift"));
        assert!(!layout.outside_tests("Elsewhere/A.swift"));
    }

    #[test]
    fn membership_OfAPackageReadByReference_MatchesTheLayoutTheIndexBuilds() {
        let package = Package::read(&SourceFile::parse("Kit/Package.swift", PACKAGE.to_string()));
        let borrowed = Layout::of_package("Kit", &package);
        let mut built = Layout::default();
        built.add_package("Kit", package);
        let paths = [
            "Kit/Sources/Core/A.swift",
            "Kit/Lib/Custom/B.swift",
            "Kit/Tests/CoreTests/C.swift",
            "Kit/Sources/Generated/D.swift",
            "Kit/Tests/Other/E.swift",
            "Kit/Package.swift",
            "Elsewhere/F.swift",
        ];

        let found: Vec<Option<bool>> = paths.iter().map(|path| borrowed.membership(path)).collect();

        assert_eq!(found, [Some(false), Some(false), Some(true), Some(false), Some(true), None, None]);
        assert!(paths.iter().all(|path| built.membership(path) == borrowed.membership(path)));
    }

    #[test]
    fn fileTargets_WithSynchronizedFolders_AppliesTheExceptions() {
        let mut layout = Layout::default();
        layout.add_xcode("", SYNCHRONIZED).unwrap();

        let paths = ["Tool/main.swift", "Tool/Command.swift", "Tests/CommandTests.swift", "Kit Sources/Extra.swift"];
        let (modules, assigned) = layout.file_targets(&paths);

        assert_eq!(names(&modules, &assigned, 0), ["Tool"]);
        assert_eq!(names(&modules, &assigned, 1), ["Tool", "Tests"]);
        assert_eq!(names(&modules, &assigned, 2), ["Tests"]);
        assert_eq!(names(&modules, &assigned, 3), ["Kit", "Other"]);
    }

    #[test]
    fn fileTargets_WithOverlappingFolders_KeepsExactThenManifestOrder() {
        let mut layout = Layout { targets: vec![Target::default(); 3], ..Layout::default() };
        let path = "Sources/Nested/File.swift";
        layout.folders.push("Sources/Nested/".to_string(), 1, Vec::new());
        layout.folders.push("Sources/".to_string(), 0, Vec::new());
        layout.folders.push("Sources/".to_string(), 2, Vec::new());
        layout.files.insert(path.to_string(), vec![2]);

        let (_, assigned) = layout.file_targets(&[path]);

        assert_eq!(assigned.at(0), [3, 2, 1]);
    }

    #[test]
    fn append_WithTwoXcodeLayouts_MatchesAddingTheProjectsToOneLayout() {
        let paths = [
            "ios/App/App.swift",
            "ios/Shared/Shared.swift",
            "Tool/main.swift",
            "Tests/T.swift",
            "Kit Sources/K.swift",
            "Kit Sources/Extra.swift",
        ];
        let mut together = Layout::default();
        together.add_package("Kit", Package::read(&SourceFile::parse("Kit/Package.swift", PACKAGE.to_string())));
        together.add_xcode("ios", CLASSIC).unwrap();
        together.add_xcode("", SYNCHRONIZED).unwrap();
        let mut apart = Layout::default();
        apart.add_package("Kit", Package::read(&SourceFile::parse("Kit/Package.swift", PACKAGE.to_string())));
        apart.add_xcode("ios", CLASSIC).unwrap();
        let mut second = Layout::default();
        second.add_xcode("", SYNCHRONIZED).unwrap();
        apart.append(second);

        assert_eq!(apart.file_targets(&paths), together.file_targets(&paths));
    }

    #[test]
    fn addXcodeAt_WithAnXcconfig_ReadsTheIsolationItSetsThroughIncludes() {
        let root = std::env::temp_dir().join(format!("regula-xcconfig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("App.xcodeproj")).unwrap();
        std::fs::create_dir_all(root.join("Config/Shared")).unwrap();
        std::fs::write(root.join("Config/Target.xcconfig"), "#include \"Shared/Base.xcconfig\"\nOTHER = 1\n").unwrap();
        std::fs::write(
            root.join("Config/Shared/Base.xcconfig"),
            "// defaults\nSWIFT_DEFAULT_ACTOR_ISOLATION = nonisolated\nSWIFT_DEFAULT_ACTOR_ISOLATION = MainActor // main\n",
        )
        .unwrap();
        std::fs::write(root.join("Config/Project.xcconfig"), "SWIFT_DEFAULT_ACTOR_ISOLATION = $(MODE)\n").unwrap();
        let text = r#"{
	objects = {
		X1 = {isa = PBXFileReference; path = Config/Target.xcconfig; sourceTree = SOURCE_ROOT; };
		X2 = {isa = PBXFileReference; path = Config/Project.xcconfig; sourceTree = SOURCE_ROOT; };
		C1 = {isa = XCBuildConfiguration; baseConfigurationReference = X1; buildSettings = {}; name = Debug; };
		C2 = {isa = XCBuildConfiguration; baseConfigurationReference = X2; buildSettings = {}; name = Debug; };
		C3 = {isa = XCBuildConfiguration; buildSettings = {SWIFT_DEFAULT_ACTOR_ISOLATION = nonisolated; }; name = Debug; };
		L1 = {isa = XCConfigurationList; buildConfigurations = (C1, ); defaultConfigurationName = Debug; };
		L2 = {isa = XCConfigurationList; buildConfigurations = (C2, ); defaultConfigurationName = Debug; };
		L3 = {isa = XCConfigurationList; buildConfigurations = (C3, ); defaultConfigurationName = Debug; };
		T1 = {isa = PBXNativeTarget; buildConfigurationList = L1; name = FromXcconfig; };
		T2 = {isa = PBXNativeTarget; name = FromProject; };
		T3 = {isa = PBXNativeTarget; buildConfigurationList = L3; name = Own; };
		P0 = {isa = PBXProject; buildConfigurationList = L2; targets = (T1, T2, T3, ); };
	};
	rootObject = P0;
}
"#;
        let mut layout = Layout::default();

        layout.add_xcode_at("", text, Some(&root.join("App.xcodeproj/project.pbxproj"))).unwrap();
        let isolation: Vec<Option<&str>> = layout.targets().iter().map(|target| target.isolation.as_deref()).collect();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(isolation, [Some("MainActor"), None, Some("nonisolated")]);
    }

    #[test]
    fn xcconfig_WithRepeatedCyclicIncludes_SkipsOnlyTheActiveFiles() {
        let root = std::env::temp_dir().join(format!("regula-xcconfig-cycle-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Sub")).unwrap();
        let parent = root.join("Parent.xcconfig");
        std::fs::write(&parent, "#include \"Child.xcconfig\"\n#include \"Child.xcconfig\"\nVALUE = parent\n").unwrap();
        std::fs::write(
            root.join("Child.xcconfig"),
            "#include \"Sub/../Parent.xcconfig\"\n#include? \"Parent.xcconfig\"\nVALUE = child\n",
        )
        .unwrap();
        let configs = Xcconfigs::default();
        let layer = configs.layer(Some(parent));

        let (assignments, complete) = layer.assignments(&configs).unwrap();
        let _ = std::fs::remove_dir_all(root);

        assert!(!complete);
        let values: Vec<_> = assignments.iter().map(|(_, _, value)| value.as_str()).collect();
        assert_eq!(values, ["child", "child", "parent"]);
    }

    #[test]
    fn addXcodeAt_WithVariablesAndConditions_SettlesWhatTheChainDefines() {
        let root = std::env::temp_dir().join(format!("regula-xcconfig-vars-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("App.xcodeproj")).unwrap();
        std::fs::create_dir_all(root.join("Config")).unwrap();
        let files = [
            ("a", "SWIFT_DEFAULT_ACTOR_ISOLATION = $(MODE)\n"),
            ("b", "OTHER = 1\n"),
            (
                "c",
                "SWIFT_DEFAULT_ACTOR_ISOLATION[sdk=iphone*] = MainActor\nSWIFT_DEFAULT_ACTOR_ISOLATION[sdk=mac*] = MainActor\n",
            ),
            (
                "d",
                "SWIFT_DEFAULT_ACTOR_ISOLATION[sdk=iphone*] = MainActor\nSWIFT_DEFAULT_ACTOR_ISOLATION[sdk=mac*] = nonisolated\n",
            ),
            ("e", "SWIFT_DEFAULT_ACTOR_ISOLATION = ${UNDEFINED}\n"),
            ("f", "SWIFT_DEFAULT_ACTOR_ISOLATION = $(inherited)\nMODE = nonisolated\n"),
            ("g", "VALUE = Main\nSWIFT_DEFAULT_ACTOR_ISOLATION = $(VALUE)Actor\n"),
        ];
        for (name, text) in files {
            std::fs::write(root.join(format!("Config/{name}.xcconfig")), text).unwrap();
        }
        let mut objects = String::from(
            "\t\tPX = {isa = PBXFileReference; path = Config/b.xcconfig; sourceTree = SOURCE_ROOT; };\n\t\tPC = {isa = XCBuildConfiguration; baseConfigurationReference = PX; buildSettings = {MODE = MainActor; SWIFT_DEFAULT_ACTOR_ISOLATION = nonisolated; }; name = Debug; };\n\t\tPL = {isa = XCConfigurationList; buildConfigurations = (PC, ); defaultConfigurationName = Debug; };\n",
        );
        let mut targets = String::new();
        for (name, _) in files {
            std::fmt::Write::write_fmt(&mut objects, format_args!("\t\tX{name} = {{isa = PBXFileReference; path = Config/{name}.xcconfig; sourceTree = SOURCE_ROOT; }};\n\t\tC{name} = {{isa = XCBuildConfiguration; baseConfigurationReference = X{name}; buildSettings = {{}}; name = Debug; }};\n\t\tL{name} = {{isa = XCConfigurationList; buildConfigurations = (C{name}, ); defaultConfigurationName = Debug; }};\n\t\tT{name} = {{isa = PBXNativeTarget; buildConfigurationList = L{name}; name = {name}; }};\n")).unwrap();
            std::fmt::Write::write_fmt(&mut targets, format_args!("T{name}, ")).unwrap();
        }
        objects.push_str(
            "\t\tCS = {isa = XCBuildConfiguration; buildSettings = {\"SWIFT_DEFAULT_ACTOR_ISOLATION[sdk=*]\" = MainActor; }; name = Debug; };\n\t\tLS = {isa = XCConfigurationList; buildConfigurations = (CS, ); defaultConfigurationName = Debug; };\n\t\tTS = {isa = PBXNativeTarget; buildConfigurationList = LS; name = s; };\n\t\tCI = {isa = XCBuildConfiguration; buildSettings = {SWIFT_DEFAULT_ACTOR_ISOLATION = \"$(inherited)\"; }; name = Debug; };\n\t\tLI = {isa = XCConfigurationList; buildConfigurations = (CI, ); defaultConfigurationName = Debug; };\n\t\tTI = {isa = PBXNativeTarget; buildConfigurationList = LI; name = i; };\n",
        );
        let text = format!(
            "{{\n\tobjects = {{\n{objects}\t\tP0 = {{isa = PBXProject; buildConfigurationList = PL; targets = ({targets}TS, TI, ); }};\n\t}};\n\trootObject = P0;\n}}\n"
        );
        let mut layout = Layout::default();

        layout.add_xcode_at("", &text, Some(&root.join("App.xcodeproj/project.pbxproj"))).unwrap();
        let isolation: Vec<Option<&str>> = layout.targets().iter().map(|target| target.isolation.as_deref()).collect();
        let unsettled: Vec<bool> = layout.targets().iter().map(|target| target.isolation_unsettled).collect();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(
            isolation,
            [
                Some("MainActor"),
                Some("nonisolated"),
                Some("MainActor"),
                None,
                None,
                Some("nonisolated"),
                Some("MainActor"),
                Some("MainActor"),
                Some("nonisolated"),
            ]
        );
        assert_eq!(unsettled, [false, false, false, true, true, false, false, false, false]);
    }

    #[test]
    fn addXcode_WithABrokenFile_SaysWhere() {
        let mut layout = Layout::default();

        let error = layout.add_xcode("", "{ objects = { A = { isa = PBXGroup; ; }; }; }").unwrap_err();

        assert!(error.starts_with("expected a value at byte"), "{error}");
    }

    #[test]
    fn addXcode_WithDeeplyNestedDictionariesOrLists_ReturnsANestingError() {
        let mut layout = Layout::default();

        for (open, close) in [("{ key = ", "; }"), ("(", ")")] {
            let text = format!("{}leaf{}", open.repeat(256), close.repeat(256));
            let error = layout.add_xcode("", &text).unwrap_err();
            assert_eq!(error, "property list nesting exceeds 128 levels");
        }
    }
}
