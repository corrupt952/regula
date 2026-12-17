use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Truth {
    Yes,
    No,
    Unknown,
}

impl Truth {
    fn of(value: bool) -> Self {
        if value { Self::Yes } else { Self::No }
    }

    fn not(self) -> Self {
        match self {
            Self::Yes => Self::No,
            Self::No => Self::Yes,
            Self::Unknown => Self::Unknown,
        }
    }

    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::No, _) | (_, Self::No) => Self::No,
            (Self::Yes, Self::Yes) => Self::Yes,
            _ => Self::Unknown,
        }
    }

    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::Yes, _) | (_, Self::Yes) => Self::Yes,
            (Self::No, Self::No) => Self::No,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy)]
struct Frame {
    current: Truth,
    taken: Truth,
}

#[derive(Default)]
pub(crate) struct Branches {
    frames: Vec<Frame>,
    excluded: usize,
    unsure: usize,
}

impl Branches {
    fn count(&mut self, truth: Truth, by: isize) {
        let add = |count: &mut usize| *count = count.wrapping_add_signed(by);
        match truth {
            Truth::No => add(&mut self.excluded),
            Truth::Unknown => add(&mut self.unsure),
            Truth::Yes => {}
        }
    }

    fn set(&mut self, current: Truth, taken: Truth) {
        if let Some(frame) = self.frames.last().copied() {
            self.count(frame.current, -1);
            self.count(current, 1);
            if let Some(last) = self.frames.last_mut() {
                *last = Frame { current, taken };
            }
        }
    }

    pub(crate) fn state(&self) -> Truth {
        if self.excluded > 0 {
            Truth::No
        } else if self.unsure > 0 {
            Truth::Unknown
        } else {
            Truth::Yes
        }
    }

    fn open(&mut self, condition: Truth) {
        self.frames.push(Frame { current: condition, taken: condition });
        self.count(condition, 1);
    }

    fn alternative(&mut self, condition: Option<Truth>) {
        let Some(frame) = self.frames.last().copied() else { return };
        let condition = condition.unwrap_or(Truth::Yes);
        let current = frame.taken.not().and(condition);
        self.set(current, frame.taken.or(condition));
    }

    fn close(&mut self) {
        if let Some(frame) = self.frames.pop() {
            self.count(frame.current, -1);
        }
    }

    pub(crate) fn directive(&mut self, keyword: &[u8], rest: &[u8], context: &Context<'_>) -> bool {
        match keyword {
            b"if" => self.open(evaluate(rest, context)),
            b"ifdef" => self.open(context.defined(first_word(rest))),
            b"ifndef" => self.open(context.defined(first_word(rest)).not()),
            b"elif" => self.alternative(Some(evaluate(rest, context))),
            b"elifdef" => self.alternative(Some(context.defined(first_word(rest)))),
            b"elifndef" => self.alternative(Some(context.defined(first_word(rest)).not())),
            b"else" => self.alternative(None),
            b"endif" => self.close(),
            _ => return false,
        }
        true
    }
}

fn first_word(text: &[u8]) -> &[u8] {
    let text = &text[text.iter().position(|byte| !byte.is_ascii_whitespace()).unwrap_or(text.len())..];
    &text[..text.iter().position(|&byte| !is_identifier(byte)).unwrap_or(text.len())]
}

fn is_identifier(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

pub(crate) struct Triple<'a> {
    arch: &'a str,
    vendor: &'a str,
    os: &'a str,
    environment: &'a str,
}

impl<'a> Triple<'a> {
    pub(crate) fn of(triple: &'a str) -> Self {
        let mut parts = triple.split('-');
        let arch = parts.next().unwrap_or("");
        let vendor = parts.next().unwrap_or("");
        let os = parts.next().unwrap_or("").trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        let environment = parts.next().unwrap_or("");
        Self { arch, vendor, os, environment }
    }

    fn arch_is(&self, name: &str) -> bool {
        self.arch == name || (name == "arm64" && self.arch == "arm64e")
    }

    fn defines_arch_macro(&self, name: &[u8]) -> bool {
        match name {
            b"__arm64__" => matches!(self.arch, "arm64" | "arm64e" | "arm64_32"),
            b"__aarch64__" => matches!(self.arch, "arm64" | "arm64e"),
            b"__x86_64__" => self.arch == "x86_64",
            b"__i386__" => self.arch == "i386",
            b"__arm__" => matches!(self.arch, "armv7" | "armv7k" | "armv7s"),
            _ => false,
        }
    }
}

pub(crate) struct Context<'a> {
    pub(crate) macros: &'a HashMap<Vec<u8>, i64>,
    pub(crate) target: Option<&'a Triple<'a>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    Number(i64),
    Unknown,
}

impl Value {
    fn truth(self) -> Truth {
        match self {
            Self::Number(number) => Truth::of(number != 0),
            Self::Unknown => Truth::Unknown,
        }
    }

    fn of(truth: Truth) -> Self {
        match truth {
            Truth::Yes => Self::Number(1),
            Truth::No => Self::Number(0),
            Truth::Unknown => Self::Unknown,
        }
    }
}

const COMPILER: &[&[u8]] = &[
    b"__GNUC__",
    b"__APPLE_CC__",
    b"__clang__",
    b"__has_builtin",
    b"__has_extension",
    b"__has_feature",
    b"__has_include",
    b"__is_target_arch",
    b"__is_target_vendor",
    b"__is_target_os",
    b"__is_target_environment",
];

impl Context<'_> {
    fn known_target_macro(&self, name: &[u8]) -> bool {
        self.target.is_none() && !self.macros.is_empty() && name.starts_with(b"TARGET_OS_")
    }

    fn defined(&self, name: &[u8]) -> Truth {
        if self.macros.contains_key(name) {
            Truth::Yes
        } else if let Some(target) = self.target {
            Truth::of(COMPILER.contains(&name) || target.defines_arch_macro(name))
        } else if self.known_target_macro(name) {
            Truth::No
        } else {
            Truth::Unknown
        }
    }

    fn value(&self, name: &[u8]) -> Value {
        if let Some(&value) = self.macros.get(name) {
            return Value::Number(value);
        }
        match self.target {
            Some(target) => Value::Number(i64::from(target.defines_arch_macro(name))),
            None if self.known_target_macro(name) => Value::Number(0),
            None => Value::Unknown,
        }
    }

    fn call(&self, name: &[u8], argument: &[u8]) -> Value {
        let argument = std::str::from_utf8(argument).unwrap_or("").trim();
        let Some(target) = self.target else { return Value::Unknown };
        let truth = match name {
            b"__has_builtin" => Truth::Yes,
            b"__has_extension" | b"__has_feature" => Truth::No,
            b"__is_target_arch" => Truth::of(target.arch_is(argument)),
            b"__is_target_vendor" => Truth::of(target.vendor == argument),
            b"__is_target_os" => Truth::of(target.os == argument),
            b"__is_target_environment" => Truth::of(target.environment == argument),
            _ => Truth::Unknown,
        };
        Value::of(truth)
    }
}

struct Parser<'a, 'b> {
    text: &'a [u8],
    at: usize,
    context: &'a Context<'b>,
}

impl<'a> Parser<'a, '_> {
    fn blank(&mut self) {
        loop {
            while self.at < self.text.len() && self.text[self.at].is_ascii_whitespace() {
                self.at += 1;
            }
            let rest = &self.text[self.at..];
            if rest.starts_with(b"\\\n") {
                self.at += 2;
            } else if rest.starts_with(b"\\\r\n") {
                self.at += 3;
            } else if let Some(comment) = rest.strip_prefix(b"/*") {
                self.at =
                    comment.windows(2).position(|pair| pair == b"*/").map_or(self.text.len(), |end| self.at + end + 4);
            } else if rest.starts_with(b"//") {
                self.at = self.text.len();
            } else {
                return;
            }
        }
    }

    fn eat(&mut self, token: &[u8]) -> bool {
        self.blank();
        if self.text[self.at..].starts_with(token) {
            self.at += token.len();
            true
        } else {
            false
        }
    }

    fn word(&mut self) -> &'a [u8] {
        self.blank();
        let start = self.at;
        while self.at < self.text.len() && is_identifier(self.text[self.at]) {
            self.at += 1;
        }
        &self.text[start..self.at]
    }

    fn or(&mut self) -> Option<Value> {
        let mut value = self.and()?;
        while self.eat(b"||") {
            let right = self.and()?;
            value = Value::of(value.truth().or(right.truth()));
        }
        Some(value)
    }

    fn and(&mut self) -> Option<Value> {
        let mut value = self.comparison()?;
        while self.eat(b"&&") {
            let right = self.comparison()?;
            value = Value::of(value.truth().and(right.truth()));
        }
        Some(value)
    }

    fn comparison(&mut self) -> Option<Value> {
        let left = self.unary()?;
        for (token, compare) in [
            (&b"=="[..], i64::eq as fn(&i64, &i64) -> bool),
            (b"!=", i64::ne),
            (b">=", i64::ge),
            (b"<=", i64::le),
            (b">", i64::gt),
            (b"<", i64::lt),
        ] {
            if self.eat(token) {
                let right = self.unary()?;
                return Some(match (left, right) {
                    (Value::Number(left), Value::Number(right)) => Value::Number(i64::from(compare(&left, &right))),
                    _ => Value::Unknown,
                });
            }
        }
        Some(left)
    }

    fn unary(&mut self) -> Option<Value> {
        if self.eat(b"!") {
            return Some(Value::of(self.unary()?.truth().not()));
        }
        self.primary()
    }

    fn primary(&mut self) -> Option<Value> {
        if self.eat(b"(") {
            let value = self.or()?;
            return self.eat(b")").then_some(value);
        }
        self.blank();
        if self.text.get(self.at).is_some_and(u8::is_ascii_digit) {
            let start = self.at;
            while self.at < self.text.len() && self.text[self.at].is_ascii_alphanumeric() {
                self.at += 1;
            }
            let (digits, radix) = match &self.text[start..self.at] {
                [b'0', b'x' | b'X', digits @ ..] => (digits, 16),
                [b'0', b'b' | b'B', digits @ ..] => (digits, 2),
                [b'0', digits @ ..] if digits.first().is_some_and(u8::is_ascii_digit) => (digits, 8),
                digits => (digits, 10),
            };
            let digits = std::str::from_utf8(digits).ok()?.trim_end_matches(['u', 'U', 'l', 'L']);
            return i64::from_str_radix(digits, radix).ok().map(Value::Number);
        }
        let name = self.word();
        if name.is_empty() {
            return None;
        }
        if name == b"defined" {
            let parenthesised = self.eat(b"(");
            let macro_name = self.word();
            if parenthesised && !self.eat(b")") {
                return None;
            }
            return Some(Value::of(self.context.defined(macro_name)));
        }
        if self.eat(b"(") {
            let start = self.at;
            let mut depth = 1usize;
            while self.at < self.text.len() {
                match self.text[self.at] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                self.at += 1;
            }
            let argument = &self.text[start..self.at.min(self.text.len())];
            if !self.eat(b")") {
                return None;
            }
            return Some(self.context.call(name, argument));
        }
        Some(self.context.value(name))
    }
}

pub(crate) fn evaluate(text: &[u8], context: &Context<'_>) -> Truth {
    let mut parser = Parser { text, at: 0, context };
    match parser.or() {
        Some(value) => {
            parser.blank();
            if parser.at < text.len() { Truth::Unknown } else { value.truth() }
        }
        None => Truth::Unknown,
    }
}

pub(crate) fn directive_parts(line: &[u8]) -> (&[u8], &[u8]) {
    let line = &line[1..];
    let start = line.iter().position(|&byte| byte != b' ' && byte != b'\t').unwrap_or(line.len());
    let line = &line[start..];
    let end = line.iter().position(|&byte| !is_identifier(byte)).unwrap_or(line.len());
    (&line[..end], &line[end..])
}

pub(crate) fn continued_line(line: &[u8]) -> Option<&[u8]> {
    line.strip_suffix(b"\r").unwrap_or(line).strip_suffix(b"\\")
}

pub(crate) fn target_macros(text: &[u8], triple: &str) -> HashMap<Vec<u8>, i64> {
    let triple = Triple::of(triple);
    let mut macros: HashMap<Vec<u8>, i64> = HashMap::new();
    let mut branches = Branches::default();
    let mut lines = text.split(|&byte| byte == b'\n');
    while let Some(first) = lines.next() {
        let mut line = first.to_vec();
        while let Some(prefix) = continued_line(&line)
            && let Some(next) = lines.next()
        {
            line.truncate(prefix.len());
            line.extend_from_slice(next);
        }
        let trimmed = &line[line.iter().position(|byte| !byte.is_ascii_whitespace()).unwrap_or(line.len())..];
        if trimmed.first() != Some(&b'#') {
            continue;
        }
        let (keyword, rest) = directive_parts(trimmed);
        let context = Context { macros: &macros, target: Some(&triple) };
        if branches.directive(keyword, rest, &context) || branches.state() != Truth::Yes {
            continue;
        }
        let name = first_word(rest).to_vec();
        match keyword {
            b"define" if !name.is_empty() => {
                let after =
                    &rest[rest.windows(name.len()).position(|window| window == name).unwrap_or(0) + name.len()..];
                if after.first() == Some(&b'(') {
                    continue;
                }
                let context = Context { macros: &macros, target: Some(&triple) };
                let value = if first_word(after).is_empty() && after.iter().all(u8::is_ascii_whitespace) {
                    1
                } else {
                    let mut parser = Parser { text: after, at: 0, context: &context };
                    match parser.or() {
                        Some(Value::Number(number)) => number,
                        _ => continue,
                    }
                };
                macros.insert(name, value);
            }
            b"undef" => {
                macros.remove(&name);
            }
            _ => {}
        }
    }
    macros
}

#[cfg(test)]
mod tests {
    #![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]

    use super::*;

    const CONDITIONALS: &str = "#ifndef __TARGETCONDITIONALS__\n\
        #define __TARGETCONDITIONALS__\n\
        #if !defined(__has_extension) || !__has_extension(define_target_os_macros)\n\
        #if defined(__has_builtin)\n\
         #if __has_builtin(__is_target_os)\n\
            #if (__is_target_arch(x86_64) || __arm64__) && __is_target_vendor(apple) && __is_target_os(ios) && __is_target_environment(macabi)\n\
                #define TARGET_OS_MAC 1\n\
                #define TARGET_OS_IPHONE 1\n\
                #define TARGET_OS_MACCATALYST 1\n\
                #define DYNAMIC_TARGETS_ENABLED 1\n\
            #endif\n\
            #if __is_target_vendor(apple) && __is_target_os(xros)\n\
                #define TARGET_OS_IPHONE 1\n\
                #define TARGET_OS_VISION 1\n\
                #define DYNAMIC_TARGETS_ENABLED 1\n\
            #endif\n\
         #endif /* __has_builtin */\n\
        #endif\n\
        #ifndef DYNAMIC_TARGETS_ENABLED\n\
             #define DYNAMIC_TARGETS_ENABLED   0\n\
        #endif\n\
        #if defined(__GNUC__) && ( defined(__APPLE_CPP__) || defined(__APPLE_CC__) || defined(__MACOS_CLASSIC__) )\n\
            #if !DYNAMIC_TARGETS_ENABLED\n\
                #define TARGET_OS_MAC 1\n\
                #define TARGET_OS_OSX 1\n\
                #define TARGET_OS_IPHONE 0\n\
            #endif\n\
        #endif\n\
        #endif\n\
        #ifndef TARGET_OS_OSX\n\
            #define TARGET_OS_OSX 0\n\
        #endif\n\
        #ifndef TARGET_OS_MACCATALYST\n\
            #define TARGET_OS_MACCATALYST 0\n\
        #endif\n\
        #ifndef TARGET_OS_VISION\n\
            #define TARGET_OS_VISION 0\n\
        #endif\n\
        #endif\n";

    fn macros(triple: &str) -> Vec<(String, i64)> {
        let mut found: Vec<(String, i64)> = target_macros(CONDITIONALS.as_bytes(), triple)
            .into_iter()
            .filter(|(name, _)| name.starts_with(b"TARGET_OS_"))
            .map(|(name, value)| (String::from_utf8(name).unwrap(), value))
            .collect();
        found.sort();
        found
    }

    #[test]
    fn targetMacros_ForEachTarget_FollowTheHeadersOwnBranches() {
        let named =
            |pairs: &[(&str, i64)]| pairs.iter().map(|&(name, value)| (name.to_string(), value)).collect::<Vec<_>>();
        assert_eq!(
            macros("arm64e-apple-macos"),
            named(&[
                ("TARGET_OS_IPHONE", 0),
                ("TARGET_OS_MAC", 1),
                ("TARGET_OS_MACCATALYST", 0),
                ("TARGET_OS_OSX", 1),
                ("TARGET_OS_VISION", 0)
            ])
        );
        assert_eq!(
            macros("arm64e-apple-ios-macabi"),
            named(&[
                ("TARGET_OS_IPHONE", 1),
                ("TARGET_OS_MAC", 1),
                ("TARGET_OS_MACCATALYST", 1),
                ("TARGET_OS_OSX", 0),
                ("TARGET_OS_VISION", 0)
            ])
        );
        assert_eq!(
            macros("arm64e-apple-xros"),
            named(&[
                ("TARGET_OS_IPHONE", 1),
                ("TARGET_OS_MACCATALYST", 0),
                ("TARGET_OS_OSX", 0),
                ("TARGET_OS_VISION", 1)
            ])
        );
    }

    #[test]
    fn evaluate_WithUnknownNames_KeepsWhatItCannotDecide() {
        let macros: HashMap<Vec<u8>, i64> =
            [(b"TARGET_OS_OSX".to_vec(), 0), (b"TARGET_OS_IOS".to_vec(), 1)].into_iter().collect();
        let context = Context { macros: &macros, target: None };

        assert_eq!(evaluate(b" TARGET_OS_OSX || TARGET_OS_MACCATALYST", &context), Truth::No);
        assert_eq!(evaluate(b" TARGET_OS_IOS && !defined(TARGET_OS_TV)", &context), Truth::Yes);
        assert_eq!(evaluate(b" defined(USE_PUBLIC) && USE_PUBLIC", &context), Truth::Unknown);
        assert_eq!(evaluate(b" defined(USE_PUBLIC) || TARGET_OS_IOS /* note */", &context), Truth::Yes);
        assert_eq!(evaluate(b" __IPHONE_OS_VERSION_MIN_REQUIRED >= 170000", &context), Truth::Unknown);
        assert_eq!(evaluate(b" 0", &context), Truth::No);
        assert_eq!(evaluate(b" __has_include(<Kit/Kit.h>)", &context), Truth::Unknown);
    }

    #[test]
    fn evaluate_WithHexadecimalLiterals_UsesTheirNumericValues() {
        let context = Context { macros: &HashMap::new(), target: None };
        for (expression, expected) in [
            ("0x0", Truth::No),
            ("0x01", Truth::Yes),
            ("0x1000 == 4096", Truth::Yes),
            ("0XFFuL == 255", Truth::Yes),
            ("0x", Truth::Unknown),
        ] {
            assert_eq!(evaluate(expression.as_bytes(), &context), expected, "{expression}");
        }
    }

    #[test]
    fn evaluate_WithOctalAndBinaryLiterals_UsesTheirNumericValues() {
        let context = Context { macros: &HashMap::new(), target: None };
        for (expression, expected) in
            [("010 == 8", Truth::Yes), ("0b101 == 5", Truth::Yes), ("0 == 0", Truth::Yes), ("09", Truth::Unknown)]
        {
            assert_eq!(evaluate(expression.as_bytes(), &context), expected, "{expression}");
        }
    }

    #[test]
    fn evaluate_WithEachTargetArchitecture_DefinesItsOwnMacros() {
        let macros = HashMap::new();
        for (triple, defined, undefined) in [
            ("x86_64-apple-macos", "__x86_64__", "__arm64__"),
            ("arm64-apple-ios", "__aarch64__", "__x86_64__"),
            ("arm64_32-apple-watchos", "__arm64__", "__aarch64__"),
            ("armv7k-apple-watchos", "__arm__", "__arm64__"),
        ] {
            let target = Triple::of(triple);
            let context = Context { macros: &macros, target: Some(&target) };

            assert_eq!(evaluate(format!("defined({defined})").as_bytes(), &context), Truth::Yes, "{triple}");
            assert_eq!(evaluate(format!("defined({undefined})").as_bytes(), &context), Truth::No, "{triple}");
        }
    }

    #[test]
    fn evaluate_WithAnOverlappingCommentDelimiter_WaitsForTheRealCloser() {
        let context = Context { macros: &HashMap::new(), target: None };
        assert_eq!(evaluate(b"1 /*/ && 0", &context), Truth::Yes);
        assert_eq!(evaluate(b"1 /*/ && 0 */ && 1", &context), Truth::Yes);
        assert_eq!(evaluate(b"1 /**/ && 0", &context), Truth::No);
    }

    #[test]
    fn evaluate_WithACrlfContinuation_ContinuesTheExpression() {
        let context = Context { macros: &HashMap::new(), target: None };
        assert_eq!(evaluate(b"1 \\\r\n && 0", &context), Truth::No);
    }

    #[test]
    fn targetMacros_WithCrlfContinuations_JoinsDirectivesBeforeParsing() {
        let text = b"#if 0 \\\r\n || 1\r\n#define TARGET_OS_TEST \\\r\n0XFF\r\n#endif\r\n";
        let macros = target_macros(text, "arm64-apple-macos");

        assert_eq!(macros.get(&b"TARGET_OS_TEST"[..]), Some(&255));
    }

    #[test]
    fn branches_ElifAndElse_TakeTheFirstBranchThatHolds() {
        let macros: HashMap<Vec<u8>, i64> = [(b"TARGET_OS_IOS".to_vec(), 1)].into_iter().collect();
        let context = Context { macros: &macros, target: None };
        let mut branches = Branches::default();

        branches.directive(b"if", b" TARGET_OS_OSX", &context);
        assert_eq!(branches.state(), Truth::No);
        branches.directive(b"elif", b" TARGET_OS_IOS", &context);
        assert_eq!(branches.state(), Truth::Yes);
        branches.directive(b"else", b"", &context);
        assert_eq!(branches.state(), Truth::No);
        branches.directive(b"endif", b"", &context);
        branches.directive(b"if", b" UNKNOWN_FLAG", &context);
        assert_eq!(branches.state(), Truth::Unknown);
        branches.directive(b"else", b"", &context);
        assert_eq!(branches.state(), Truth::Unknown);
        branches.directive(b"endif", b"", &context);
        assert_eq!(branches.state(), Truth::Yes);
    }
}
