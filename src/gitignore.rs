use std::borrow::Cow;
use std::cell::OnceCell;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Wild {
    Match,
    NoMatch,
    AbortAll,
    AbortToStarStar,
}

fn byte(text: &[u8], at: usize) -> u8 {
    text.get(at).copied().unwrap_or(0)
}

fn fold(c: u8, casefold: bool) -> u8 {
    if casefold { c.to_ascii_lowercase() } else { c }
}

fn glob_special(c: u8) -> bool {
    matches!(c, b'*' | b'?' | b'[' | b'\\')
}

pub(crate) fn wildmatch(pattern: &[u8], text: &[u8], pathname: bool, casefold: bool) -> bool {
    dowild(pattern, text, pathname, casefold) == Wild::Match
}

fn dowild(pattern: &[u8], text: &[u8], pathname: bool, casefold: bool) -> Wild {
    let (mut p, mut t) = (0, 0);
    while p < pattern.len() {
        if t >= text.len() && pattern[p] != b'*' {
            return Wild::AbortAll;
        }
        let t_ch = fold(byte(text, t), casefold);
        match fold(pattern[p], casefold) {
            b'?' => {
                if pathname && t_ch == b'/' {
                    return Wild::NoMatch;
                }
            }
            b'*' => match star(pattern, p, text, t, pathname, casefold) {
                Ok(at) => (p, t) = at,
                Err(result) => return result,
            },
            b'[' => match class(pattern, p, t_ch, pathname, casefold) {
                Ok(at) => p = at,
                Err(result) => return result,
            },
            b'\\' => {
                p += 1;
                if t_ch != fold(byte(pattern, p), casefold) {
                    return Wild::NoMatch;
                }
            }
            p_ch => {
                if t_ch != p_ch {
                    return Wild::NoMatch;
                }
            }
        }
        p += 1;
        t += 1;
    }
    if t < text.len() { Wild::NoMatch } else { Wild::Match }
}

fn star(
    pattern: &[u8],
    at: usize,
    text: &[u8],
    mut t: usize,
    pathname: bool,
    casefold: bool,
) -> Result<(usize, usize), Wild> {
    let mut p = at + 1;
    let match_slash = if byte(pattern, p) == b'*' {
        let second = p;
        while byte(pattern, p) == b'*' {
            p += 1;
        }
        if !pathname {
            true
        } else if (second < 2 || pattern[second - 2] == b'/')
            && (p == pattern.len() || pattern[p] == b'/' || (pattern[p] == b'\\' && byte(pattern, p + 1) == b'/'))
        {
            if byte(pattern, p) == b'/' && dowild(&pattern[p + 1..], &text[t..], pathname, casefold) == Wild::Match {
                return Err(Wild::Match);
            }
            true
        } else {
            false
        }
    } else {
        !pathname
    };
    if p == pattern.len() {
        if !match_slash && text[t..].contains(&b'/') {
            return Err(Wild::AbortToStarStar);
        }
        return Err(Wild::Match);
    }
    if !match_slash && pattern[p] == b'/' {
        return match text[t..].iter().position(|&c| c == b'/') {
            Some(slash) => Ok((p, t + slash)),
            None => Err(Wild::AbortAll),
        };
    }
    let mut t_ch = fold(byte(text, t), casefold);
    while t < text.len() {
        if !glob_special(pattern[p]) {
            let p_ch = fold(pattern[p], casefold);
            loop {
                let c = byte(text, t);
                if c == 0 || (!match_slash && c == b'/') {
                    t_ch = c;
                    break;
                }
                t_ch = fold(c, casefold);
                if t_ch == p_ch {
                    break;
                }
                t += 1;
            }
            if t_ch != p_ch {
                return Err(if match_slash { Wild::AbortAll } else { Wild::AbortToStarStar });
            }
        }
        let matched = dowild(&pattern[p..], &text[t..], pathname, casefold);
        if matched != Wild::NoMatch {
            if !match_slash || matched != Wild::AbortToStarStar {
                return Err(matched);
            }
        } else if !match_slash && t_ch == b'/' {
            return Err(Wild::AbortToStarStar);
        }
        t += 1;
        t_ch = fold(byte(text, t), casefold);
    }
    Err(Wild::AbortAll)
}

fn class(pattern: &[u8], at: usize, t_ch: u8, pathname: bool, casefold: bool) -> Result<usize, Wild> {
    let mut p = at + 1;
    let mut p_ch = byte(pattern, p);
    if p_ch == b'^' {
        p_ch = b'!';
    }
    let negated = p_ch == b'!';
    if negated {
        p += 1;
        p_ch = byte(pattern, p);
    }
    let mut prev_ch = 0;
    let mut matched = false;
    loop {
        if p_ch == 0 {
            return Err(Wild::AbortAll);
        }
        if p_ch == b'\\' {
            p += 1;
            p_ch = byte(pattern, p);
            if p_ch == 0 {
                return Err(Wild::AbortAll);
            }
            matched |= t_ch == fold(p_ch, casefold);
        } else if p_ch == b'-' && prev_ch != 0 && byte(pattern, p + 1) != 0 && byte(pattern, p + 1) != b']' {
            p += 1;
            p_ch = byte(pattern, p);
            if p_ch == b'\\' {
                p += 1;
                p_ch = byte(pattern, p);
                if p_ch == 0 {
                    return Err(Wild::AbortAll);
                }
            }
            if (prev_ch..=p_ch).contains(&t_ch) {
                matched = true;
            } else if casefold && t_ch.is_ascii_lowercase() {
                matched |= (prev_ch..=p_ch).contains(&t_ch.to_ascii_uppercase());
            }
            p_ch = 0;
        } else if p_ch == b'[' && byte(pattern, p + 1) == b':' {
            p += 2;
            let start = p;
            while byte(pattern, p) != 0 && byte(pattern, p) != b']' {
                p += 1;
            }
            if byte(pattern, p) == 0 {
                return Err(Wild::AbortAll);
            }
            if p == start || pattern[p - 1] != b':' {
                p = start - 2;
                p_ch = b'[';
                matched |= t_ch == p_ch;
            } else {
                let hit = match &pattern[start..p - 1] {
                    b"alnum" => t_ch.is_ascii_alphanumeric(),
                    b"alpha" => t_ch.is_ascii_alphabetic(),
                    b"blank" => matches!(t_ch, b' ' | b'\t'),
                    b"cntrl" => t_ch.is_ascii_control(),
                    b"digit" => t_ch.is_ascii_digit(),
                    b"graph" => t_ch.is_ascii_graphic(),
                    b"lower" => t_ch.is_ascii_lowercase(),
                    b"print" => t_ch.is_ascii_graphic() || t_ch == b' ',
                    b"punct" => t_ch.is_ascii_punctuation(),
                    b"space" => matches!(t_ch, b' ' | b'\t' | b'\n' | b'\r'),
                    b"upper" => t_ch.is_ascii_uppercase() || (casefold && t_ch.is_ascii_lowercase()),
                    b"xdigit" => t_ch.is_ascii_hexdigit(),
                    _ => return Err(Wild::AbortAll),
                };
                matched |= hit;
                p_ch = 0;
            }
        } else {
            matched |= t_ch == fold(p_ch, casefold);
        }
        prev_ch = p_ch;
        p += 1;
        p_ch = byte(pattern, p);
        if p_ch == b']' {
            break;
        }
    }
    if matched == negated || (pathname && t_ch == b'/') {
        return Err(Wild::NoMatch);
    }
    Ok(p)
}

struct Pattern {
    text: Box<[u8]>,
    negative: bool,
    directory: bool,
    basename: bool,
    literal: usize,
    ends_with: bool,
    head: Option<u8>,
    tail: Option<u8>,
}

fn literal_length(text: &[u8]) -> usize {
    text.iter().position(|&c| glob_special(c)).unwrap_or(text.len())
}

fn same(left: &[u8], right: &[u8], casefold: bool) -> bool {
    if casefold { left.eq_ignore_ascii_case(right) } else { left == right }
}

impl Pattern {
    fn parse(mut line: &[u8]) -> Option<Self> {
        let negative = line.first() == Some(&b'!');
        if negative {
            line = &line[1..];
        }
        let directory = line.last() == Some(&b'/');
        if directory {
            line = &line[..line.len() - 1];
        }
        if line.is_empty() {
            return None;
        }
        let basename = !line.contains(&b'/');
        let ends_with = line[0] == b'*' && literal_length(&line[1..]) == line.len() - 1;
        let head = (!glob_special(line[0])).then_some(line[0]);
        let last = line.len() - 1;
        let tail = (!glob_special(line[last]) && line[last] != b']' && (last == 0 || line[last - 1] != b'\\'))
            .then_some(line[last]);
        let literal = literal_length(line);
        Some(Self { literal, text: line.into(), negative, directory, basename, ends_with, head, tail })
    }

    fn matches(&self, path: &[u8], name: &[u8], base: &[u8], casefold: bool) -> bool {
        let pattern = &self.text[..];
        if self.basename {
            let differs = |wanted: Option<u8>, found: Option<&u8>| {
                wanted.is_some_and(|wanted| found.is_none_or(|&found| fold(found, casefold) != fold(wanted, casefold)))
            };
            if differs(self.head, name.first()) || differs(self.tail, name.last()) {
                return false;
            }
            if self.literal == pattern.len() {
                return same(pattern, name, casefold);
            }
            if self.ends_with {
                let suffix = &pattern[1..];
                return suffix.len() <= name.len() && same(suffix, &name[name.len() - suffix.len()..], casefold);
            }
            return wildmatch(pattern, name, false, casefold);
        }
        let (pattern, literal) = match pattern.strip_prefix(b"/") {
            Some(rest) => (rest, self.literal.saturating_sub(1)),
            None => (pattern, self.literal),
        };
        let rest = if base.is_empty() {
            path
        } else {
            match path.get(..base.len()) {
                Some(head) if same(head, base, casefold) && path.get(base.len()) == Some(&b'/') => {
                    &path[base.len() + 1..]
                }
                _ => return false,
            }
        };
        if literal > 0 && (literal > rest.len() || !same(&pattern[..literal], &rest[..literal], casefold)) {
            return false;
        }
        wildmatch(pattern, rest, true, casefold)
    }
}

pub(crate) struct Patterns {
    base: Box<str>,
    list: Vec<Pattern>,
    by_tail: Vec<Vec<u32>>,
    untailed: Vec<u32>,
}

fn trim_trailing_spaces(line: &[u8]) -> &[u8] {
    let mut last_space = None;
    let mut at = 0;
    while at < line.len() {
        match line[at] {
            b' ' => {
                last_space.get_or_insert(at);
            }
            b'\\' => {
                at += 1;
                if at >= line.len() {
                    return line;
                }
                last_space = None;
            }
            _ => last_space = None,
        }
        at += 1;
    }
    &line[..last_space.unwrap_or(line.len())]
}

impl Patterns {
    pub(crate) fn parse(text: &[u8], base: &str) -> Self {
        let text = text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(text);
        let list: Vec<Pattern> = text
            .split(|&c| c == b'\n')
            .filter(|line| !line.is_empty() && line[0] != b'#')
            .filter_map(|line| Pattern::parse(trim_trailing_spaces(line.strip_suffix(b"\r").unwrap_or(line))))
            .collect();
        let mut by_tail: Vec<Vec<u32>> = vec![Vec::new(); 256];
        let mut untailed = Vec::new();
        for (at, pattern) in (0u32..).zip(&list) {
            match pattern.tail {
                Some(tail) => by_tail[usize::from(tail.to_ascii_lowercase())].push(at),
                None => untailed.push(at),
            }
        }
        Self { base: base.into(), list, by_tail, untailed }
    }

    pub(crate) fn read(path: &Path, base: &str) -> Option<Self> {
        std::fs::read(path).ok().map(|text| Self::parse(&text, base))
    }

    fn decide(&self, path: &str, directory: bool, casefold: bool) -> Option<bool> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let tailed: &[u32] =
            name.as_bytes().last().map_or(&[], |&last| &self.by_tail[usize::from(last.to_ascii_lowercase())]);
        let (mut left, mut right) = (tailed.len(), self.untailed.len());
        while left > 0 || right > 0 {
            let at = if right == 0 || (left > 0 && tailed[left - 1] > self.untailed[right - 1]) {
                left -= 1;
                tailed[left]
            } else {
                right -= 1;
                self.untailed[right]
            };
            let pattern = &self.list[at as usize];
            if (directory || !pattern.directory)
                && pattern.matches(path.as_bytes(), name.as_bytes(), self.base.as_bytes(), casefold)
            {
                return Some(!pattern.negative);
            }
        }
        None
    }
}

pub(crate) struct Rules<'a> {
    pub patterns: Vec<Patterns>,
    pub parent: Option<&'a Rules<'a>>,
}

#[derive(Clone, Copy)]
pub(crate) struct Place<'a> {
    pub repo: &'a Repo,
    pub rules: Option<&'a Rules<'a>>,
    pub dir: &'a str,
}

impl Place<'_> {
    pub(crate) fn ignored(&self, path: &str, directory: bool) -> bool {
        let casefold = self.repo.casefold;
        let mut rules = self.rules;
        while let Some(level) = rules {
            if let Some(found) = level.patterns.iter().rev().find_map(|list| list.decide(path, directory, casefold)) {
                return found;
            }
            rules = level.parent;
        }
        self.repo.excludes.iter().find_map(|list| list.decide(path, directory, casefold)).unwrap_or(false)
    }
}

pub(crate) struct Repo {
    casefold: bool,
    excludes: Vec<Patterns>,
    gitdir: Option<PathBuf>,
    hash: usize,
    tracked: OnceCell<Vec<Box<str>>>,
}

impl Repo {
    pub(crate) fn open(top: &Path, checked_git: Option<std::fs::FileType>) -> Self {
        let Some((gitdir, common)) = gitdirs(top, checked_git) else {
            return Self { casefold: false, excludes: Vec::new(), gitdir: None, hash: 20, tracked: OnceCell::new() };
        };
        let values = Settings::read(top, &gitdir, &common);
        let excludes_file = match values.last("core.excludesfile") {
            Some(Some(path)) => interpolate(path).map(|path| top.join(path)),
            Some(None) => None,
            None => xdg_config("ignore"),
        };
        let excludes = [Some(common.join("info").join("exclude")), excludes_file]
            .into_iter()
            .flatten()
            .filter_map(|path| Patterns::read(&path, ""))
            .collect();
        let casefold = values.boolean("core.ignorecase").unwrap_or(false);
        let hash = match values.last("extensions.objectformat") {
            Some(Some(format)) if format.eq_ignore_ascii_case("sha256") => 32,
            _ => 20,
        };
        Self { casefold, excludes, gitdir: Some(gitdir), hash, tracked: OnceCell::new() }
    }

    fn key<'a>(&self, path: &'a str) -> Cow<'a, str> {
        if self.casefold { Cow::Owned(path.to_ascii_lowercase()) } else { Cow::Borrowed(path) }
    }

    fn tracked(&self) -> &[Box<str>] {
        self.tracked.get_or_init(|| {
            let Some(gitdir) = &self.gitdir else { return Vec::new() };
            let mut names = index_names(gitdir, self.hash);
            if self.casefold {
                for name in &mut names {
                    *name = name.to_ascii_lowercase().into();
                }
            }
            names.sort_unstable();
            names.dedup();
            names
        })
    }

    pub(crate) fn tracks(&self, path: &str) -> bool {
        let key = self.key(path);
        self.tracked().binary_search_by(|name| name.as_ref().cmp(&key)).is_ok()
    }

    pub(crate) fn holds(&self, dir: &str) -> bool {
        let key = self.key(dir);
        let dir = key.as_bytes();
        let tracked = self.tracked();
        let at = tracked.partition_point(|name| {
            let name = name.as_bytes();
            match name.split_at_checked(dir.len()) {
                Some((prefix, tail)) => prefix.cmp(dir).then_with(|| tail.cmp(b"/")).is_lt(),
                None => name < dir,
            }
        });
        tracked
            .get(at)
            .and_then(|name| name.as_bytes().strip_prefix(dir))
            .is_some_and(|tail| tail.first() == Some(&b'/'))
    }
}

fn gitdirs(top: &Path, checked_git: Option<std::fs::FileType>) -> Option<(PathBuf, PathBuf)> {
    let dot = top.join(".git");
    let kind = match checked_git {
        Some(kind) if !kind.is_symlink() => kind,
        _ => std::fs::metadata(&dot).ok()?.file_type(),
    };
    let gitdir = if kind.is_dir() {
        dot
    } else {
        let text = std::fs::read_to_string(&dot).ok()?;
        let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
        top.join(target)
    };
    let common = match std::fs::read_to_string(gitdir.join("commondir")) {
        Ok(text) => gitdir.join(text.trim_end_matches(['\n', '\r'])),
        Err(_) => gitdir.clone(),
    };
    Some((gitdir, common))
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from)
}

fn xdg_config(name: &str) -> Option<PathBuf> {
    match std::env::var_os("XDG_CONFIG_HOME").filter(|xdg| !xdg.is_empty()) {
        Some(xdg) => Some(PathBuf::from(xdg).join("git").join(name)),
        None => home().map(|home| home.join(".config").join("git").join(name)),
    }
}

fn interpolate(path: &str) -> Option<PathBuf> {
    if path.strip_prefix("%(prefix)/").is_some() {
        return git_path(path);
    }
    let Some(rest) = path.strip_prefix('~') else { return Some(PathBuf::from(path)) };
    let (user, rest) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let home = if user.is_empty() { home()? } else { user_home(user)? };
    let mut expanded = home.into_os_string();
    expanded.push(rest);
    Some(PathBuf::from(expanded))
}

fn git_path(path: &str) -> Option<PathBuf> {
    let output = std::process::Command::new("git")
        .arg("-c")
        .arg(format!("regula.path={path}"))
        .args(["config", "--type=path", "--get", "regula.path"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let expanded = text.strip_suffix('\n')?;
    (output.status.success() && !expanded.is_empty()).then(|| PathBuf::from(expanded))
}

#[expect(
    unsafe_code,
    reason = "the user database is only reachable through getpwnam_r, as git's interpolate_path reads it"
)]
fn user_home(user: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(user).ok()?;
    let mut size = 1024;
    loop {
        let mut buffer = vec![0 as libc::c_char; size];
        // SAFETY: an all-zero passwd is a valid value of this plain C struct, and getpwnam_r fills it in.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: name is a NUL-terminated string, buffer is writable for its whole length, and entry and found
        // live until the call returns; the strings it stores in entry point into buffer, which outlives them here.
        let status =
            unsafe { libc::getpwnam_r(name.as_ptr(), &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut found) };
        if status == libc::ERANGE && size < 1 << 20 {
            size *= 4;
            continue;
        }
        if status != 0 || found.is_null() || entry.pw_dir.is_null() {
            return None;
        }
        // SAFETY: pw_dir is a NUL-terminated string that getpwnam_r wrote into buffer, which is still alive.
        let directory = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
        return Some(PathBuf::from(std::ffi::OsStr::from_bytes(directory.to_bytes())));
    }
}

fn parse_bool(value: Option<&str>) -> Option<bool> {
    let Some(value) = value else { return Some(true) };
    match value.to_ascii_lowercase().as_str() {
        "" | "false" | "no" | "off" => Some(false),
        "true" | "yes" | "on" => Some(true),
        number => number.parse::<i64>().ok().map(|number| number != 0),
    }
}

struct Settings {
    values: Vec<(String, Option<String>)>,
}

impl Settings {
    fn last(&self, key: &str) -> Option<Option<&str>> {
        self.values.iter().rev().find(|(name, _)| name == key).map(|(_, value)| value.as_deref())
    }

    fn boolean(&self, key: &str) -> Option<bool> {
        parse_bool(self.last(key)?)
    }

    fn read(top: &Path, gitdir: &Path, common: &Path) -> Self {
        let context = Context { top, gitdir, common, unconditional: false, urls: OnceCell::new() };
        let mut values = Vec::new();
        context.sequence(&mut values);
        Self { values }
    }
}

struct Context<'a> {
    top: &'a Path,
    gitdir: &'a Path,
    common: &'a Path,
    unconditional: bool,
    urls: OnceCell<Vec<String>>,
}

impl Context<'_> {
    fn sequence(&self, values: &mut Vec<(String, Option<String>)>) {
        if !std::env::var("GIT_CONFIG_NOSYSTEM").is_ok_and(|value| parse_bool(Some(&value)) == Some(true)) {
            let system =
                std::env::var_os("GIT_CONFIG_SYSTEM").map_or_else(|| PathBuf::from("/etc/gitconfig"), PathBuf::from);
            self.file(&system, 0, values);
        }
        match std::env::var_os("GIT_CONFIG_GLOBAL") {
            Some(global) => self.file(Path::new(&global), 0, values),
            None => {
                if let Some(xdg) = xdg_config("config") {
                    self.file(&xdg, 0, values);
                }
                if let Some(home) = home() {
                    self.file(&home.join(".gitconfig"), 0, values);
                }
            }
        }
        let local = values.len();
        self.file(&self.common.join("config"), 0, values);
        let worktree = values[local..]
            .iter()
            .rev()
            .find(|(name, _)| name == "extensions.worktreeconfig")
            .and_then(|(_, value)| parse_bool(value.as_deref()));
        if worktree == Some(true) {
            self.file(&self.gitdir.join("config.worktree"), 0, values);
        }
        for (key, value) in environment_settings() {
            self.entry(None, key, value, 0, values);
        }
    }

    fn file(&self, path: &Path, depth: usize, values: &mut Vec<(String, Option<String>)>) {
        let Ok(text) = std::fs::read(path) else { return };
        let mut entries = Vec::new();
        parse_config(&text, &mut |key, value| entries.push((key, value)));
        for (key, value) in entries {
            self.entry(Some(path), key, value, depth, values);
        }
    }

    fn entry(
        &self,
        from: Option<&Path>,
        key: String,
        value: Option<String>,
        depth: usize,
        values: &mut Vec<(String, Option<String>)>,
    ) {
        let include = if key == "include.path" {
            true
        } else if let Some(condition) = key.strip_prefix("includeif.").and_then(|rest| rest.strip_suffix(".path")) {
            self.holds(from, condition)
        } else {
            false
        };
        let path = value.clone();
        values.push((key, value));
        if !include || depth >= 10 {
            return;
        }
        let Some(path) = path.as_deref().and_then(interpolate) else { return };
        let path = match (path.is_absolute(), from) {
            (true, _) => path,
            (false, Some(from)) => from.parent().unwrap_or(Path::new("")).join(path),
            (false, None) => return,
        };
        self.file(&path, depth + 1, values);
    }

    fn holds(&self, from: Option<&Path>, condition: &str) -> bool {
        if let Some(pattern) = condition.strip_prefix("gitdir:") {
            let spelled = spelled_gitdir(self.top, self.gitdir);
            return included_by_path(from, self.gitdir, spelled.as_deref(), pattern, false);
        }
        if let Some(pattern) = condition.strip_prefix("gitdir/i:") {
            let spelled = spelled_gitdir(self.top, self.gitdir);
            return included_by_path(from, self.gitdir, spelled.as_deref(), pattern, true);
        }
        if let Some(pattern) = condition.strip_prefix("worktree:") {
            return included_by_path(from, self.top, None, pattern, false);
        }
        if let Some(pattern) = condition.strip_prefix("worktree/i:") {
            return included_by_path(from, self.top, None, pattern, true);
        }
        if let Some(pattern) = condition.strip_prefix("onbranch:") {
            let Some(branch) = branch(self.gitdir) else { return false };
            let mut pattern = pattern.to_string();
            if pattern.ends_with('/') {
                pattern.push_str("**");
            }
            return wildmatch(pattern.as_bytes(), branch.as_bytes(), true, false);
        }
        if let Some(pattern) = condition.strip_prefix("hasconfig:remote.*.url:") {
            if self.unconditional {
                return true;
            }
            return self.urls().iter().any(|url| wildmatch(pattern.as_bytes(), url.as_bytes(), true, false));
        }
        false
    }

    fn urls(&self) -> &[String] {
        self.urls.get_or_init(|| {
            let context = Context { unconditional: true, urls: OnceCell::new(), ..*self };
            let mut values = Vec::new();
            context.sequence(&mut values);
            values
                .into_iter()
                .filter(|(key, _)| {
                    key.starts_with("remote.") && key.ends_with(".url") && key.len() > "remote..url".len()
                })
                .filter_map(|(_, value)| value)
                .collect()
        })
    }
}

fn branch(gitdir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(gitdir.join("HEAD")).ok()?;
    let name = head.strip_prefix("ref:")?.trim().strip_prefix("refs/heads/")?;
    Some(name.to_string())
}

fn spelled_gitdir(top: &Path, gitdir: &Path) -> Option<PathBuf> {
    if gitdir != top.join(".git") || std::env::current_dir().ok()? != top {
        return None;
    }
    let pwd = PathBuf::from(std::env::var_os("PWD")?);
    (pwd != top && std::fs::canonicalize(&pwd).ok()? == top).then(|| pwd.join(".git"))
}

fn included_by_path(from: Option<&Path>, path: &Path, spelled: Option<&Path>, condition: &str, casefold: bool) -> bool {
    let mut pattern = match interpolate(condition) {
        Some(expanded) => expanded.to_string_lossy().into_owned(),
        None => condition.to_string(),
    };
    let mut prefix = 0;
    if let Some(rest) = pattern.strip_prefix("./") {
        let Some(from) = from.and_then(|from| std::fs::canonicalize(from).ok()) else { return false };
        let directory = from.parent().unwrap_or(Path::new("/")).to_string_lossy().into_owned();
        prefix = directory.len() + 1;
        pattern = format!("{directory}/{rest}");
    } else if !pattern.starts_with('/') {
        pattern.insert_str(0, "**/");
    }
    if pattern.ends_with('/') {
        pattern.push_str("**");
    }
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    [real.as_path(), spelled.unwrap_or(path)].iter().any(|text| {
        let text = text.to_string_lossy();
        let (text, pattern) = (text.as_bytes(), pattern.as_bytes());
        if prefix > 0 && (text.len() < prefix || !same(&pattern[..prefix], &text[..prefix], casefold)) {
            return false;
        }
        wildmatch(&pattern[prefix..], &text[prefix..], true, casefold)
    })
}

fn environment_settings() -> Vec<(String, Option<String>)> {
    let mut settings = Vec::new();
    if let Ok(parameters) = std::env::var("GIT_CONFIG_PARAMETERS") {
        settings.extend(command_line_settings(&parameters));
    }
    let count = std::env::var("GIT_CONFIG_COUNT").ok().and_then(|count| count.parse::<usize>().ok()).unwrap_or(0);
    for index in 0..count {
        let (Ok(key), Ok(value)) =
            (std::env::var(format!("GIT_CONFIG_KEY_{index}")), std::env::var(format!("GIT_CONFIG_VALUE_{index}")))
        else {
            break;
        };
        if let Some(key) = canonical_key(&key) {
            settings.push((key, Some(value)));
        }
    }
    settings
}

fn canonical_key(key: &str) -> Option<String> {
    let first = key.find('.')?;
    let last = key.rfind('.')?;
    if last == key.len() - 1 || first == 0 {
        return None;
    }
    Some(format!("{}{}{}", key[..first].to_ascii_lowercase(), &key[first..last], key[last..].to_ascii_lowercase()))
}

fn command_line_settings(parameters: &str) -> Vec<(String, Option<String>)> {
    let mut words: Vec<(String, bool)> = Vec::new();
    let mut chars = parameters.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let mut word = String::new();
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => return Vec::new(),
                    }
                }
                if let Some((last, joined)) = words.last_mut()
                    && *joined
                {
                    last.push_str(&word);
                    *joined = false;
                } else {
                    words.push((word, false));
                }
            }
            '\\' => {
                if let (Some(escaped), Some((last, _))) = (chars.next(), words.last_mut()) {
                    last.push(escaped);
                    if let Some((_, joined)) = words.last_mut() {
                        *joined = true;
                    }
                }
            }
            '=' => {
                if let Some((last, joined)) = words.last_mut() {
                    last.push('\u{0}');
                    *joined = true;
                }
            }
            _ => {}
        }
    }
    words
        .into_iter()
        .filter_map(|(word, _)| {
            let (key, value) = match word.split_once('\u{0}') {
                Some((key, value)) => (key.to_string(), Some(value.to_string())),
                None => match word.split_once('=') {
                    Some((key, value)) => (key.to_string(), Some(value.to_string())),
                    None => (word, None),
                },
            };
            Some((canonical_key(&key)?, value))
        })
        .collect()
}

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
    eof: bool,
}

impl Reader<'_> {
    fn next(&mut self) -> u8 {
        let Some(&c) = self.text.get(self.at) else {
            self.eof = true;
            return b'\n';
        };
        self.at += 1;
        if c == b'\r' && self.text.get(self.at) == Some(&b'\n') {
            self.at += 1;
            return b'\n';
        }
        c
    }
}

fn config_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r')
}

fn key_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-'
}

fn parse_config(text: &[u8], emit: &mut dyn FnMut(String, Option<String>)) {
    let text = text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(text);
    let mut reader = Reader { text, at: 0, eof: false };
    let mut name = Vec::new();
    let mut base = 0;
    let mut comment = false;
    loop {
        let c = reader.next();
        if c == b'\n' {
            if reader.eof {
                return;
            }
            comment = false;
            continue;
        }
        if comment || config_space(c) {
            continue;
        }
        if c == b'#' || c == b';' {
            comment = true;
            continue;
        }
        if c == b'[' {
            name.clear();
            if !section(&mut reader, &mut name) || name.is_empty() {
                return;
            }
            name.push(b'.');
            base = name.len();
            continue;
        }
        if !c.is_ascii_alphabetic() {
            return;
        }
        name.truncate(base);
        name.push(c.to_ascii_lowercase());
        let mut c;
        loop {
            c = reader.next();
            if reader.eof || !key_char(c) {
                break;
            }
            name.push(c.to_ascii_lowercase());
        }
        while c == b' ' || c == b'\t' {
            c = reader.next();
        }
        let value = if c == b'\n' {
            None
        } else if c == b'=' {
            match value(&mut reader) {
                Some(value) => Some(String::from_utf8_lossy(&value).into_owned()),
                None => return,
            }
        } else {
            return;
        };
        emit(String::from_utf8_lossy(&name).into_owned(), value);
    }
}

fn section(reader: &mut Reader<'_>, name: &mut Vec<u8>) -> bool {
    loop {
        let c = reader.next();
        if reader.eof {
            return false;
        }
        if c == b']' {
            return true;
        }
        if config_space(c) {
            return subsection(reader, name, c);
        }
        if !key_char(c) && c != b'.' {
            return false;
        }
        name.push(c.to_ascii_lowercase());
    }
}

fn subsection(reader: &mut Reader<'_>, name: &mut Vec<u8>, mut c: u8) -> bool {
    loop {
        if c == b'\n' {
            return false;
        }
        c = reader.next();
        if !config_space(c) {
            break;
        }
    }
    if c != b'"' {
        return false;
    }
    name.push(b'.');
    loop {
        let mut c = reader.next();
        if c == b'\n' {
            return false;
        }
        if c == b'"' {
            break;
        }
        if c == b'\\' {
            c = reader.next();
            if c == b'\n' {
                return false;
            }
        }
        name.push(c);
    }
    reader.next() == b']'
}

fn value(reader: &mut Reader<'_>) -> Option<Vec<u8>> {
    let (mut quote, mut comment) = (false, false);
    let mut trim = 0;
    let mut value = Vec::new();
    loop {
        let c = reader.next();
        if c == b'\n' {
            if quote {
                return None;
            }
            if trim > 0 {
                value.truncate(trim);
            }
            return Some(value);
        }
        if comment {
            continue;
        }
        if config_space(c) && !quote {
            if trim == 0 {
                trim = value.len();
            }
            if !value.is_empty() {
                value.push(c);
            }
            continue;
        }
        if !quote && (c == b';' || c == b'#') {
            comment = true;
            continue;
        }
        trim = 0;
        if c == b'\\' {
            let escaped = match reader.next() {
                b'\n' => continue,
                b't' => b'\t',
                b'b' => 8,
                b'n' => b'\n',
                c @ (b'\\' | b'"') => c,
                _ => return None,
            };
            value.push(escaped);
            continue;
        }
        if c == b'"' {
            quote = !quote;
            continue;
        }
        value.push(c);
    }
}

fn be32(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn be16(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn varint(bytes: &[u8], at: &mut usize) -> Option<usize> {
    let mut c = *bytes.get(*at)?;
    *at = (*at).checked_add(1)?;
    let mut value = usize::from(c & 127);
    while c & 128 != 0 {
        value = value.checked_add(1)?;
        c = *bytes.get(*at)?;
        *at = (*at).checked_add(1)?;
        if value > usize::MAX >> 7 {
            return None;
        }
        value = value.checked_shl(7)?.checked_add(usize::from(c & 127))?;
    }
    Some(value)
}

struct Index {
    names: Vec<Box<str>>,
    shared: Option<(String, Vec<usize>)>,
}

fn parse_index(bytes: &[u8], hash: usize) -> Option<Index> {
    if bytes.get(..4)? != b"DIRC" {
        return None;
    }
    let version = be32(bytes, 4)?;
    if !(2..=4).contains(&version) {
        return None;
    }
    let count = be32(bytes, 8)?;
    if count > bytes.len().saturating_sub(12 + hash) / (42 + hash) {
        return None;
    }
    let mut at = 12;
    let mut names: Vec<Box<str>> = Vec::with_capacity(count.min(bytes.len() / (42 + hash)));
    let mut previous: Vec<u8> = Vec::new();
    for _ in 0..count {
        let flags = be16(bytes, at + 40 + hash)?;
        let extended = version >= 3 && flags & 0x4000 != 0;
        let mut name_at = at + 40 + hash + if extended { 4 } else { 2 };
        let length = flags & 0x0fff;
        let name = if version == 4 {
            let strip = varint(bytes, &mut name_at)?;
            let suffix = bytes.get(name_at..)?.iter().position(|&c| c == 0)?;
            previous.truncate(previous.len().checked_sub(strip)?);
            previous.extend_from_slice(&bytes[name_at..name_at + suffix]);
            at = name_at + suffix + 1;
            previous.clone()
        } else {
            let length = if length == 0x0fff { bytes.get(name_at..)?.iter().position(|&c| c == 0)? } else { length };
            let name = bytes.get(name_at..name_at + length)?.to_vec();
            at += (40 + hash + if extended { 4 } else { 2 } + length + 8) & !7;
            name
        };
        names.push(String::from_utf8_lossy(&name).into());
    }
    let end = bytes.len().checked_sub(hash)?;
    let mut shared = None;
    while at + 8 <= end {
        let signature = bytes.get(at..at + 4)?;
        let size = be32(bytes, at + 4)?;
        let data = bytes.get(at + 8..at + 8 + size)?;
        if signature == b"link" && data.len() >= hash {
            let base: String = data[..hash].iter().map(|c| format!("{c:02x}")).collect();
            let deleted = if data.len() > hash { ewah_bits(&data[hash..])? } else { Vec::new() };
            shared = Some((base, deleted));
        }
        at += 8 + size;
    }
    Some(Index { names, shared })
}

fn ewah_bits(data: &[u8]) -> Option<Vec<usize>> {
    let bit_size = be32(data, 0)?;
    let words = be32(data, 4)?;
    let word = |index: usize| -> Option<u64> {
        let at = 8usize.checked_add(index.checked_mul(8)?)?;
        Some(u64::from_be_bytes(data.get(at..at + 8)?.try_into().ok()?))
    };
    if words > data.len().saturating_sub(12) / 8 {
        return None;
    }
    let max_bits = bit_size.min(data.len().checked_mul(64)?);
    let mut bits = Vec::new();
    let (mut index, mut position): (usize, usize) = (0, 0);
    while index < words {
        let marker = word(index)?;
        index = index.checked_add(1)?;
        let running = usize::try_from((marker >> 1) & 0xffff_ffff).ok()?.checked_mul(64)?;
        let run_end = position.checked_add(running)?;
        if run_end > max_bits {
            return None;
        }
        if marker & 1 == 1 {
            bits.extend(position..run_end);
        }
        position = run_end;
        for _ in 0..(marker >> 33) {
            let literal = word(index)?;
            index = index.checked_add(1)?;
            let literal_end = position.checked_add(64)?;
            if literal_end > max_bits {
                return None;
            }
            bits.extend((0..64).filter(|bit| literal >> bit & 1 == 1).map(|bit| position + bit));
            position = literal_end;
        }
    }
    Some(bits)
}

fn index_names(gitdir: &Path, hash: usize) -> Vec<Box<str>> {
    let Some(index) = std::fs::read(gitdir.join("index")).ok().and_then(|bytes| parse_index(&bytes, hash)) else {
        return Vec::new();
    };
    let Some((base, deleted)) = index.shared else { return index.names };
    let shared_path = gitdir.join(format!("sharedindex.{base}"));
    let mut names: Vec<Box<str>> = index.names.into_iter().filter(|name| !name.is_empty()).collect();
    if shared_path.is_file()
        && let Some(shared) = std::fs::read(shared_path).ok().and_then(|bytes| parse_index(&bytes, hash))
    {
        let deleted: std::collections::HashSet<usize> = deleted.into_iter().collect();
        names
            .extend(shared.names.into_iter().enumerate().filter(|(at, _)| !deleted.contains(at)).map(|(_, name)| name));
    }
    names
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    macro_rules! wildmatch_cases {
        ($($name:ident: $pattern:expr, $text:expr, $pathname:expr, $casefold:expr => $expected:expr;)*) => {
            $(
                #[test]
                fn $name() {
                    assert_eq!(wildmatch($pattern.as_bytes(), $text.as_bytes(), $pathname, $casefold), $expected);
                }
            )*
        };
    }

    wildmatch_cases! {
        wildmatch_WithALiteral_MatchesOnlyItself: "foo", "foo", true, false => true;
        wildmatch_WithALiteral_DoesNotMatchALongerText: "foo", "foobar", true, false => false;
        wildmatch_WithAStar_StopsAtASlash: "foo*", "foo/bar", true, false => false;
        wildmatch_WithAStarWithoutPathname_CrossesASlash: "foo*", "foo/bar", false, false => true;
        wildmatch_WithLeadingStarStarSlash_MatchesAtTheTop: "**/foo", "foo", true, false => true;
        wildmatch_WithLeadingStarStarSlash_MatchesAnyDepth: "**/foo", "a/b/foo", true, false => true;
        wildmatch_WithMiddleStarStar_MatchesZeroDirectories: "a/**/b", "a/b", true, false => true;
        wildmatch_WithMiddleStarStar_MatchesSeveralDirectories: "a/**/b", "a/x/y/b", true, false => true;
        wildmatch_WithTrailingStarStar_MatchesEverythingInside: "abc/**", "abc/x/y", true, false => true;
        wildmatch_WithTrailingStarStar_LeavesTheDirectoryItself: "abc/**", "abc", true, false => false;
        wildmatch_WithStarStarInsideAName_ActsAsOneStar: "foo**bar", "foo/bar", true, false => false;
        wildmatch_WithAClassRange_MatchesInside: "[a-c]x", "bx", true, false => true;
        wildmatch_WithANegatedClass_RejectsInside: "[!a-c]x", "bx", true, false => false;
        wildmatch_WithACaretNegatedClass_AcceptsOutside: "[^a-c]x", "dx", true, false => true;
        wildmatch_WithANamedClass_MatchesADigit: "[[:digit:]]", "7", true, false => true;
        wildmatch_WithAClassAndPathname_RejectsASlash: "a[!b]c", "a/c", true, false => false;
        wildmatch_WithAnEscapedStar_MatchesAStar: "\\*", "*", true, false => true;
        wildmatch_WithAQuestionMark_RejectsASlash: "a?b", "a/b", true, false => false;
        wildmatch_WithCasefold_IgnoresCase: "Vendor", "vendor", true, true => true;
        wildmatch_WithoutCasefold_KeepsCase: "Vendor", "vendor", true, false => false;
        wildmatch_WithCasefoldAndAnUpperRange_MatchesALowerLetter: "[A-Z]", "q", true, true => true;
        wildmatch_WithCasefoldAndAnUpperClassMember_MatchesAnUpperLetter: "[A]", "A", true, true => true;
        wildmatch_WithCasefoldAndAnUpperClassMember_MatchesALowerLetter: "[A]", "a", true, true => true;
        wildmatch_WithCasefoldAndSeveralUpperClassMembers_MatchesALowerLetter: "[AB]", "b", true, true => true;
        wildmatch_WithCasefoldAndANegatedUpperClass_RejectsALowerLetter: "[!AB]", "a", true, true => false;
        wildmatch_WithCasefoldAndAnEscapedUpperClassMember_MatchesALowerLetter: "[\\A]", "a", true, true => true;
        wildmatch_WithCasefoldAndAnEscapedUpperLiteral_MatchesALowerLetter: "\\A", "a", true, true => true;
        wildmatch_WithoutCasefold_AnEscapedUpperLiteralKeepsCase: "\\A", "a", true, false => false;
        wildmatch_WithAnUnclosedClass_DoesNotMatch: "[ab", "a", true, false => false;
        wildmatch_WithStarSlash_MatchesOneDirectory: "*/b", "a/b", true, false => true;
        wildmatch_WithStarSlash_LeavesTwoDirectories: "*/b", "a/x/b", true, false => false;
    }

    fn ignored(text: &str, path: &str, directory: bool) -> bool {
        let repo = Repo { casefold: false, excludes: Vec::new(), gitdir: None, hash: 20, tracked: OnceCell::new() };
        let rules = Rules { patterns: vec![Patterns::parse(text.as_bytes(), "")], parent: None };
        Place { repo: &repo, rules: Some(&rules), dir: "" }.ignored(path, directory)
    }

    #[test]
    fn ignored_WithANameWithoutASlash_MatchesItAtAnyDepth() {
        assert!(ignored("build\n", "a/b/build", true));
        assert!(ignored("*.o\n", "a/x.o", false));
    }

    #[test]
    fn ignored_WithATrailingSlash_MatchesOnlyADirectory() {
        assert!(ignored("tmp/\n", "a/tmp", true));
        assert!(!ignored("tmp/\n", "a/tmp", false));
    }

    #[test]
    fn ignored_WithASlashInTheMiddle_IsAnchoredToTheFile() {
        assert!(ignored("doc/frotz\n", "doc/frotz", true));
        assert!(!ignored("doc/frotz\n", "a/doc/frotz", true));
        assert!(ignored("/top\n", "top", false));
        assert!(!ignored("/top\n", "a/top", false));
    }

    #[test]
    fn ignored_WithALaterNegation_ReincludesThePath() {
        assert!(!ignored("*.swift\n!Keep.swift\n", "Keep.swift", false));
        assert!(ignored("!Keep.swift\n*.swift\n", "Keep.swift", false));
    }

    #[test]
    fn ignored_WithCommentsBlanksAndTrailingSpaces_ReadsOnlyThePatterns() {
        assert!(!ignored("# build\n\n", "build", true));
        assert!(ignored("\\#build\n", "#build", true));
        assert!(ignored("build   \n", "build", true));
        assert!(ignored("name\\ \n", "name ", false));
        assert!(ignored("crlf\r\n", "crlf", false));
    }

    #[test]
    fn ignored_WithADeeperFile_WinsOverAShallowerOne() {
        let repo = Repo { casefold: false, excludes: Vec::new(), gitdir: None, hash: 20, tracked: OnceCell::new() };
        let top = Rules { patterns: vec![Patterns::parse(b"*.swift\n", "")], parent: None };
        let deeper = Rules { patterns: vec![Patterns::parse(b"!Kept.swift\n", "Sources")], parent: Some(&top) };
        let place = Place { repo: &repo, rules: Some(&deeper), dir: "Sources" };
        assert!(!place.ignored("Sources/Kept.swift", false));
        assert!(place.ignored("Sources/Other.swift", false));
    }

    #[test]
    fn ignored_WithAnAnchoredPatternInASubdirectory_IsRelativeToThatDirectory() {
        let repo = Repo { casefold: false, excludes: Vec::new(), gitdir: None, hash: 20, tracked: OnceCell::new() };
        let rules = Rules { patterns: vec![Patterns::parse(b"/Generated\n", "Sources")], parent: None };
        let place = Place { repo: &repo, rules: Some(&rules), dir: "Sources" };
        assert!(place.ignored("Sources/Generated", true));
        assert!(!place.ignored("Generated", true));
    }

    #[test]
    fn ignored_WithInfoExcludeAndAGlobalFile_ChecksTheRepositoryFileFirst() {
        let repo = Repo {
            casefold: false,
            excludes: vec![Patterns::parse(b"!Kept\n", ""), Patterns::parse(b"Kept\n", "")],
            gitdir: None,
            hash: 20,
            tracked: OnceCell::new(),
        };
        assert!(!Place { repo: &repo, rules: None, dir: "" }.ignored("Kept", true));
    }

    #[cfg(unix)]
    #[test]
    fn gitdirs_WithACheckedGitLink_UsesTheWorktreesCommonDirectory() {
        let root = std::env::temp_dir().join(format!("regula-gitdirs-{}", std::process::id()));
        let common = root.join("common");
        let worktree = common.join("worktrees/linked");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(worktree.join("commondir"), "../..\n").unwrap();
        let gitfile = root.join("gitfile");
        std::fs::write(&gitfile, "gitdir: common/worktrees/linked\n").unwrap();
        std::os::unix::fs::symlink(&gitfile, root.join(".git")).unwrap();
        let checked = std::fs::symlink_metadata(root.join(".git")).unwrap().file_type();

        let result = gitdirs(&root, Some(checked));

        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(result, Some((worktree.clone(), worktree.join("../.."))));
    }

    #[test]
    fn settings_WithRemoteUrlConditions_UsesTheWorktreesCommonConfig() {
        let root = std::env::temp_dir().join(format!("regula-git-url-config-{}", std::process::id()));
        let common = root.join("common");
        let worktree = common.join("worktrees/linked");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            common.join("config"),
            "[includeIf \"hasconfig:remote.*.url:https://example.invalid/**\"]\npath = matched\n\
             [remote \"origin\"]\nurl = https://example.invalid/repo\n",
        )
        .unwrap();
        std::fs::write(common.join("matched"), "[regula]\nmatched = yes\n").unwrap();

        let values = Settings::read(&root, &worktree, &common);

        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(values.boolean("regula.matched"), Some(true));
    }

    fn settings(text: &str) -> Vec<(String, Option<String>)> {
        let mut values = Vec::new();
        parse_config(text.as_bytes(), &mut |key, value| values.push((key, value)));
        values
    }

    #[test]
    fn parse_config_WithSectionsSubsectionsAndValues_ReadsWhatGitReads() {
        let values = settings(
            "[core]\n\texcludesFile = \"~/my ignore\" # note\n\tignoreCase\n[remote \"Origin\"]\n\turl = a\\\nb\n[Core.Sub]\nKey=1\n",
        );
        assert_eq!(
            values,
            vec![
                ("core.excludesfile".to_string(), Some("~/my ignore".to_string())),
                ("core.ignorecase".to_string(), None),
                ("remote.Origin.url".to_string(), Some("ab".to_string())),
                ("core.sub.key".to_string(), Some("1".to_string())),
            ]
        );
    }

    #[test]
    fn parse_config_WithTrailingSpacesAndAComment_TrimsThem() {
        assert_eq!(settings("[a]\nb = x y  ; c\n"), vec![("a.b".to_string(), Some("x y".to_string()))]);
    }

    #[test]
    fn command_line_settings_WithQuotedPairs_ReadsEachSetting() {
        assert_eq!(
            command_line_settings("'core.excludesFile'='/x/it'\\''s' 'core.ignoreCase'"),
            vec![("core.excludesfile".to_string(), Some("/x/it's".to_string())), ("core.ignorecase".to_string(), None),]
        );
    }

    fn entry(name: &str, strip: u8, extended: bool, version: u32) -> Vec<u8> {
        let mut bytes = vec![0; 40 + 20];
        let flags = name.len() as u16 | if extended { 0x4000 } else { 0 };
        bytes.extend_from_slice(&flags.to_be_bytes());
        if extended {
            bytes.extend_from_slice(&[0, 0]);
        }
        if version == 4 {
            bytes.push(strip);
        }
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(0);
        if version != 4 {
            while !bytes.len().is_multiple_of(8) {
                bytes.push(0);
            }
        }
        bytes
    }

    fn index(version: u32, names: &[(u8, &str)]) -> Vec<u8> {
        let mut bytes = b"DIRC".to_vec();
        bytes.extend_from_slice(&version.to_be_bytes());
        bytes.extend_from_slice(&(names.len() as u32).to_be_bytes());
        for (at, (strip, name)) in names.iter().enumerate() {
            bytes.extend(entry(name, *strip, version == 3 && at == 0, version));
        }
        bytes.extend_from_slice(&[0; 20]);
        bytes
    }

    #[test]
    fn parse_index_WithVersionTwoAndThree_ReadsEveryName() {
        for version in [2, 3] {
            let parsed = parse_index(&index(version, &[(0, "A.swift"), (0, "Sources/B.swift")]), 20).unwrap();
            assert_eq!(parsed.names, vec!["A.swift".into(), "Sources/B.swift".into()]);
        }
    }

    #[test]
    fn parse_index_WithVersionFour_ReadsEachNameWhole() {
        let parsed = parse_index(&index(4, &[(0, "Sources/A.swift"), (7, "B.swift")]), 20).unwrap();
        assert_eq!(parsed.names, vec!["Sources/A.swift".into(), "Sources/B.swift".into()]);
    }

    #[test]
    fn parse_index_WithAnExcessiveEntryCount_ReturnsNone() {
        let mut bytes = b"DIRC".to_vec();
        bytes.extend_from_slice(&2u32.to_be_bytes());
        bytes.extend_from_slice(&u32::MAX.to_be_bytes());

        assert!(parse_index(&bytes, 20).is_none());
    }

    #[test]
    fn parse_index_WithAnExcessiveEwahRun_ReturnsNone() {
        let mut ewah = Vec::new();
        ewah.extend_from_slice(&u32::MAX.to_be_bytes());
        ewah.extend_from_slice(&1u32.to_be_bytes());
        ewah.extend_from_slice(&((u64::from(u32::MAX) << 1) | 1).to_be_bytes());
        ewah.extend_from_slice(&0u32.to_be_bytes());

        let mut extension = vec![0; 20];
        extension.extend_from_slice(&ewah);
        let mut bytes = b"DIRC".to_vec();
        bytes.extend_from_slice(&2u32.to_be_bytes());
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes.extend_from_slice(b"link");
        bytes.extend_from_slice(&(extension.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&extension);
        bytes.extend_from_slice(&[0; 20]);

        assert!(ewah_bits(&ewah).is_none());
        assert!(parse_index(&bytes, 20).is_none());
    }

    #[test]
    fn varint_WithAnOverflowingPrefix_ReturnsNone() {
        let bytes = [0x80; 12];
        let mut at = 0;

        assert_eq!(varint(&bytes, &mut at), None);
    }

    #[test]
    fn index_names_WithAMissingSharedIndex_KeepsTheLocalEntries() {
        let gitdir = std::env::temp_dir().join(format!("regula-git-split-index-{}", std::process::id()));
        std::fs::create_dir_all(&gitdir).unwrap();
        let shared = gitdir.join(format!("sharedindex.{}", "01".repeat(20)));
        let mut split = index(2, &[(0, "Local.swift")]);
        split.truncate(split.len() - 20);
        split.extend_from_slice(b"link");
        split.extend_from_slice(&20u32.to_be_bytes());
        split.extend_from_slice(&[1; 20]);
        split.extend_from_slice(&[0; 20]);
        std::fs::write(gitdir.join("index"), split).unwrap();

        let local = index_names(&gitdir, 20);
        std::fs::write(shared, index(2, &[(0, "Shared.swift")])).unwrap();
        let combined = index_names(&gitdir, 20);

        std::fs::remove_dir_all(gitdir).unwrap();
        assert_eq!(local, [Box::<str>::from("Local.swift")]);
        assert_eq!(combined, [Box::<str>::from("Local.swift"), Box::<str>::from("Shared.swift")]);
    }

    #[test]
    fn ewah_bits_WithARunAndALiteral_ListsTheSetBits() {
        let mut data = Vec::new();
        data.extend_from_slice(&200u32.to_be_bytes());
        data.extend_from_slice(&2u32.to_be_bytes());
        let marker: u64 = 1 | (1 << 1) | (1 << 33);
        data.extend_from_slice(&marker.to_be_bytes());
        data.extend_from_slice(&0b101u64.to_be_bytes());
        data.extend_from_slice(&0u32.to_be_bytes());
        let bits = ewah_bits(&data).unwrap();
        assert_eq!(bits.len(), 66);
        assert_eq!(&bits[64..], &[64, 66]);
    }
}
