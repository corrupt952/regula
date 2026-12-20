use std::collections::BTreeMap;

pub(crate) const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    Dict(BTreeMap<String, Value>),
    Array(Vec<Value>),
    String(String),
    Integer(i64),
    Real(f64),
    Boolean(bool),
    Date(String),
    Data(Vec<u8>),
}

#[allow(dead_code, reason = "helper accessors are provided for plist-reading norms")]
impl Value {
    pub(crate) fn as_dict(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Self::Dict(map) => Some(map),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn as_integer(&self) -> Option<i64> {
        match self {
            Self::Integer(number) => Some(*number),
            _ => None,
        }
    }

    pub(crate) fn as_real(&self) -> Option<f64> {
        match self {
            Self::Real(number) => Some(*number),
            _ => None,
        }
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Boolean(flag) => Some(*flag),
            _ => None,
        }
    }

    pub(crate) fn as_date(&self) -> Option<&str> {
        match self {
            Self::Date(date) => Some(date),
            _ => None,
        }
    }

    pub(crate) fn as_data(&self) -> Option<&[u8]> {
        match self {
            Self::Data(bytes) => Some(bytes),
            _ => None,
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Value> {
        self.as_dict()?.get(key)
    }
}

pub(crate) fn parse_bytes(bytes: &[u8]) -> Result<Value, String> {
    if bytes.starts_with(b"bplist") {
        return Err(
            "binary property lists (bplist) are not supported; convert to XML with `plutil -convert xml1`".to_string()
        );
    }
    let text = std::str::from_utf8(bytes).map_err(|error| format!("property list is not valid UTF-8: {error}"))?;
    parse(text)
}

pub(crate) fn parse(text: &str) -> Result<Value, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let trimmed = text.trim_start_matches(is_xml_space);
    if trimmed.is_empty() {
        return Err("property list is empty".to_string());
    }
    if trimmed.starts_with('<') {
        XmlParser::new(text).parse_document()
    } else if trimmed.starts_with('{')
        || trimmed.starts_with('(')
        || trimmed.starts_with("//")
        || trimmed.starts_with("/*")
    {
        OpenStepParser::new(text).parse_document()
    } else {
        Err("expected an XML (<plist>) or OpenStep ({...} / (...)) property list".to_string())
    }
}

fn is_xml_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn is_xml_space_byte(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

fn is_xml_name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.')
}

struct XmlParser<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> XmlParser<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.pos..]
    }

    fn bytes(&self) -> &'a [u8] {
        self.text.as_bytes()
    }

    fn line(&self) -> usize {
        1 + self.text.as_bytes()[..self.pos].iter().filter(|&&b| b == b'\n').count()
    }

    fn err(&self, message: impl std::fmt::Display) -> String {
        format!("invalid XML plist at line {}: {message}", self.line())
    }

    fn skip_whitespace(&mut self) {
        let bytes = self.bytes();
        while let Some(&b) = bytes.get(self.pos) {
            if is_xml_space_byte(b) {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn skip_comment(&mut self) -> Result<(), String> {
        let start_line = self.line();
        self.pos += 4; // skip "<!--"
        let Some(end) = self.rest().find("-->") else {
            return Err(format!("invalid XML plist at line {start_line}: unterminated comment"));
        };
        self.pos += end + 3;
        Ok(())
    }

    fn skip_processing_instruction(&mut self) -> Result<(), String> {
        let start_line = self.line();
        self.pos += 2; // skip "<?"
        let Some(end) = self.rest().find("?>") else {
            return Err(format!("invalid XML plist at line {start_line}: unterminated processing instruction"));
        };
        self.pos += end + 2;
        Ok(())
    }

    fn skip_doctype(&mut self) -> Result<(), String> {
        let start_line = self.line();
        self.pos += "<!DOCTYPE".len();
        let bytes = self.bytes();
        let mut quote: Option<u8> = None;
        let mut brackets = 0usize;
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            if let Some(q) = quote {
                self.pos += 1;
                if b == q {
                    quote = None;
                }
                continue;
            }
            if brackets > 0 && self.rest().starts_with("<!--") {
                self.skip_comment()?;
                continue;
            }
            match b {
                b'"' | b'\'' => {
                    quote = Some(b);
                    self.pos += 1;
                }
                b'[' => {
                    brackets += 1;
                    self.pos += 1;
                }
                b']' => {
                    if brackets == 0 {
                        return Err(self.err("unexpected `]` in DOCTYPE declaration"));
                    }
                    brackets -= 1;
                    self.pos += 1;
                }
                b'>' if brackets == 0 => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => self.pos += 1,
            }
        }
        Err(format!("invalid XML plist at line {start_line}: unterminated DOCTYPE declaration"))
    }

    fn skip_ws_and_comments(&mut self) -> Result<(), String> {
        loop {
            self.skip_whitespace();
            if self.rest().starts_with("<!--") {
                self.skip_comment()?;
            } else {
                return Ok(());
            }
        }
    }

    fn skip_prolog(&mut self) -> Result<(), String> {
        let mut saw_doctype = false;
        loop {
            self.skip_whitespace();
            let rest = self.rest();
            if rest.starts_with("<?") {
                self.skip_processing_instruction()?;
            } else if rest.starts_with("<!--") {
                self.skip_comment()?;
            } else if rest.starts_with("<!DOCTYPE") {
                if saw_doctype {
                    return Err(self.err("duplicate DOCTYPE declaration"));
                }
                saw_doctype = true;
                self.skip_doctype()?;
            } else {
                return Ok(());
            }
        }
    }

    fn skip_epilog(&mut self) -> Result<(), String> {
        loop {
            self.skip_whitespace();
            let rest = self.rest();
            if rest.starts_with("<!--") {
                self.skip_comment()?;
            } else if rest.starts_with("<?") {
                self.skip_processing_instruction()?;
            } else if rest.is_empty() {
                return Ok(());
            } else {
                return Err(self.err("unexpected trailing content after </plist>"));
            }
        }
    }

    fn read_name(&mut self) -> Result<&'a str, String> {
        let start = self.pos;
        let bytes = self.bytes();
        while let Some(&b) = bytes.get(self.pos) {
            if is_xml_name_char(b) {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.err("expected an XML name"));
        }
        Ok(&self.text[start..self.pos])
    }

    fn read_start_tag(&mut self) -> Result<(&'a str, bool), String> {
        if !self.rest().starts_with('<') {
            return Err(self.err("expected `<`"));
        }
        if self.rest().starts_with("</") || self.rest().starts_with("<!") || self.rest().starts_with("<?") {
            return Err(self.err("expected a start tag"));
        }
        self.pos += 1;
        let name = self.read_name()?;
        loop {
            let before_ws = self.pos;
            self.skip_whitespace();
            let had_ws = self.pos > before_ws;
            let rest = self.rest();
            if rest.starts_with("/>") {
                self.pos += 2;
                return Ok((name, true));
            }
            if rest.starts_with('>') {
                self.pos += 1;
                return Ok((name, false));
            }
            if rest.is_empty() {
                return Err(self.err(format!("unterminated start tag <{name}>")));
            }
            if !had_ws {
                return Err(self.err(format!("expected whitespace before attribute in <{name}>")));
            }
            let _attr = self.read_name()?;
            self.skip_whitespace();
            if !self.rest().starts_with('=') {
                return Err(self.err(format!("expected `=` after attribute in <{name}>")));
            }
            self.pos += 1;
            self.skip_whitespace();
            let quote = match self.bytes().get(self.pos) {
                Some(&q @ (b'"' | b'\'')) => {
                    self.pos += 1;
                    q
                }
                _ => return Err(self.err(format!("expected quoted attribute value in <{name}>"))),
            };
            let bytes = self.bytes();
            let mut closed = false;
            while let Some(&b) = bytes.get(self.pos) {
                self.pos += 1;
                if b == quote {
                    closed = true;
                    break;
                }
            }
            if !closed {
                return Err(self.err(format!("unterminated attribute value in <{name}>")));
            }
        }
    }

    fn expect_end_tag(&mut self, expected: &str) -> Result<(), String> {
        if !self.rest().starts_with("</") {
            return Err(self.err(format!("expected </{expected}>")));
        }
        self.pos += 2;
        let name = self.read_name()?;
        self.skip_whitespace();
        if !self.rest().starts_with('>') {
            return Err(self.err(format!("unterminated end tag </{name}>")));
        }
        self.pos += 1;
        if name != expected {
            return Err(self.err(format!("expected </{expected}>, found </{name}>")));
        }
        Ok(())
    }

    fn decode_entity(&mut self) -> Result<char, String> {
        let start = self.pos;
        self.pos += 1; // skip '&'
        let Some(semi) = self.rest().find(';') else {
            self.pos = start;
            return Err(self.err("unterminated XML entity reference"));
        };
        let body = &self.rest()[..semi];
        self.pos += semi + 1;
        match body {
            "amp" => Ok('&'),
            "lt" => Ok('<'),
            "gt" => Ok('>'),
            "quot" => Ok('"'),
            "apos" => Ok('\''),
            _ if body.starts_with('#') => {
                let digits = &body[1..];
                let code = if let Some(hex) = digits.strip_prefix('x').or_else(|| digits.strip_prefix('X')) {
                    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(self.err(format!("invalid hexadecimal character reference `&#{digits};`")));
                    }
                    u32::from_str_radix(hex, 16)
                } else {
                    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(self.err(format!("invalid numeric character reference `&#{digits};`")));
                    }
                    digits.parse::<u32>()
                }
                .map_err(|_| self.err(format!("character reference `&#{digits};` out of range")))?;
                if code == 0 {
                    return Err(self.err("NUL character reference `&#0;` is not allowed in XML 1.0"));
                }
                char::from_u32(code)
                    .ok_or_else(|| self.err(format!("character reference `&#{digits};` is not a Unicode scalar")))
            }
            _ => Err(self.err(format!("unknown XML entity `&{body};`"))),
        }
    }

    fn read_text_content(&mut self, tag: &str) -> Result<String, String> {
        let mut out = String::new();
        loop {
            let rest = self.rest();
            if rest.is_empty() {
                return Err(self.err(format!("unterminated <{tag}> element")));
            }
            if rest.starts_with("</") {
                self.expect_end_tag(tag)?;
                return Ok(out);
            }
            if rest.starts_with("<![CDATA[") {
                let cdata_line = self.line();
                self.pos += "<![CDATA[".len();
                let Some(end) = self.rest().find("]]>") else {
                    return Err(format!("invalid XML plist at line {cdata_line}: unterminated CDATA section"));
                };
                push_normalized(&mut out, &self.rest()[..end]);
                self.pos += end + 3;
                continue;
            }
            if rest.starts_with("<!--") {
                self.skip_comment()?;
                continue;
            }
            if rest.starts_with('<') {
                return Err(self.err(format!("unexpected nested element inside <{tag}>")));
            }
            if rest.starts_with('&') {
                out.push(self.decode_entity()?);
                continue;
            }
            let bytes = rest.as_bytes();
            let plain_len = bytes.iter().position(|&b| matches!(b, b'<' | b'&' | b'\r')).unwrap_or(bytes.len());
            if plain_len > 0 {
                out.push_str(&rest[..plain_len]);
                self.pos += plain_len;
            } else if bytes.first() == Some(&b'\r') {
                self.pos += 1;
                if self.bytes().get(self.pos) == Some(&b'\n') {
                    self.pos += 1;
                }
                out.push('\n');
            }
        }
    }

    fn parse_document(&mut self) -> Result<Value, String> {
        self.skip_prolog()?;
        let (root_tag, self_closing) = self.read_start_tag()?;
        if root_tag != "plist" {
            return Err(self.err(format!("expected root <plist> element, found <{root_tag}>")));
        }
        if self_closing {
            return Err(self.err("empty <plist/> element has no root value"));
        }
        self.skip_ws_and_comments()?;
        if self.rest().starts_with("</") {
            return Err(self.err("empty <plist> element has no root value"));
        }
        let value = self.parse_value(0)?;
        self.skip_ws_and_comments()?;
        self.expect_end_tag("plist")?;
        self.skip_epilog()?;
        Ok(value)
    }

    fn parse_value(&mut self, depth: usize) -> Result<Value, String> {
        if depth >= MAX_DEPTH {
            return Err(self.err(format!("property list nesting exceeds {MAX_DEPTH} levels")));
        }
        self.skip_ws_and_comments()?;
        let (tag, self_closing) = self.read_start_tag()?;
        match tag {
            "dict" => {
                let mut map = BTreeMap::new();
                if !self_closing {
                    loop {
                        self.skip_ws_and_comments()?;
                        if self.rest().starts_with("</") {
                            self.expect_end_tag("dict")?;
                            break;
                        }
                        let (key_tag, key_self_closing) = self.read_start_tag()?;
                        if key_tag != "key" {
                            return Err(self.err(format!("expected <key> in <dict>, found <{key_tag}>")));
                        }
                        let key = if key_self_closing { String::new() } else { self.read_text_content("key")? };
                        self.skip_ws_and_comments()?;
                        if self.rest().starts_with("</") {
                            return Err(self.err(format!("missing value for <key>{key}</key> in <dict>")));
                        }
                        let value = self.parse_value(depth + 1)?;
                        map.insert(key, value);
                    }
                }
                Ok(Value::Dict(map))
            }
            "array" => {
                let mut items = Vec::new();
                if !self_closing {
                    loop {
                        self.skip_ws_and_comments()?;
                        if self.rest().starts_with("</") {
                            self.expect_end_tag("array")?;
                            break;
                        }
                        items.push(self.parse_value(depth + 1)?);
                    }
                }
                Ok(Value::Array(items))
            }
            "string" => {
                let text = if self_closing { String::new() } else { self.read_text_content("string")? };
                Ok(Value::String(text))
            }
            "integer" => {
                if self_closing {
                    return Err(self.err("empty <integer/> element"));
                }
                let raw = self.read_text_content("integer")?;
                parse_plist_integer(raw.trim()).map(Value::Integer).map_err(|msg| self.err(msg))
            }
            "real" => {
                if self_closing {
                    return Err(self.err("empty <real/> element"));
                }
                let raw = self.read_text_content("real")?;
                parse_plist_real(raw.trim()).map(Value::Real).map_err(|msg| self.err(msg))
            }
            "true" => {
                if !self_closing {
                    let body = self.read_text_content("true")?;
                    if !body.trim().is_empty() {
                        return Err(self.err("<true> must be empty"));
                    }
                }
                Ok(Value::Boolean(true))
            }
            "false" => {
                if !self_closing {
                    let body = self.read_text_content("false")?;
                    if !body.trim().is_empty() {
                        return Err(self.err("<false> must be empty"));
                    }
                }
                Ok(Value::Boolean(false))
            }
            "date" => {
                if self_closing {
                    return Err(self.err("empty <date/> element"));
                }
                let raw = self.read_text_content("date")?;
                let date = raw.trim();
                if !is_valid_plist_date(date) {
                    return Err(self.err(format!("invalid <date> value {date:?}")));
                }
                Ok(Value::Date(date.to_string()))
            }
            "data" => {
                if self_closing {
                    return Ok(Value::Data(Vec::new()));
                }
                let raw = self.read_text_content("data")?;
                decode_base64(&raw).map(Value::Data).map_err(|msg| self.err(msg))
            }
            other => Err(self.err(format!("unexpected plist element <{other}>"))),
        }
    }
}

fn push_normalized(out: &mut String, text: &str) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let next_cr = bytes[index..].iter().position(|&b| b == b'\r');
        match next_cr {
            None => {
                out.push_str(&text[index..]);
                break;
            }
            Some(offset) => {
                out.push_str(&text[index..index + offset]);
                out.push('\n');
                index += offset + 1;
                if bytes.get(index) == Some(&b'\n') {
                    index += 1;
                }
            }
        }
    }
}

fn parse_plist_integer(text: &str) -> Result<i64, String> {
    if text.is_empty() {
        return Err("empty <integer> element".to_string());
    }
    let (negative, unsigned) = if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = text.strip_prefix('+') {
        (false, rest)
    } else {
        (false, text)
    };
    if let Some(hex) = unsigned.strip_prefix("0x").or_else(|| unsigned.strip_prefix("0X")) {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("invalid hexadecimal <integer> {text:?}"));
        }
        let magnitude = u64::from_str_radix(hex, 16).map_err(|_| format!("<integer> {text:?} out of range"))?;
        if negative {
            if magnitude == (i64::MAX as u64) + 1 {
                return Ok(i64::MIN);
            }
            i64::try_from(magnitude).map(|v| -v).map_err(|_| format!("<integer> {text:?} out of range"))
        } else {
            i64::try_from(magnitude).map_err(|_| format!("<integer> {text:?} out of range"))
        }
    } else {
        if unsigned.is_empty() || !unsigned.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("invalid <integer> {text:?}"));
        }
        text.parse::<i64>().map_err(|_| format!("<integer> {text:?} out of range"))
    }
}

fn parse_plist_real(text: &str) -> Result<f64, String> {
    if text.is_empty() {
        return Err("empty <real> element".to_string());
    }
    if text.eq_ignore_ascii_case("nan") {
        return Ok(f64::NAN);
    }
    if text.eq_ignore_ascii_case("inf")
        || text.eq_ignore_ascii_case("+inf")
        || text.eq_ignore_ascii_case("infinity")
        || text.eq_ignore_ascii_case("+infinity")
    {
        return Ok(f64::INFINITY);
    }
    if text.eq_ignore_ascii_case("-inf") || text.eq_ignore_ascii_case("-infinity") {
        return Ok(f64::NEG_INFINITY);
    }
    text.parse::<f64>().map_err(|_| format!("invalid <real> {text:?}"))
}

fn is_valid_plist_date(text: &str) -> bool {
    // ISO 8601 date-time such as YYYY-MM-DDTHH:MM:SSZ (optional fractional seconds or offset).
    let bytes = text.as_bytes();
    if bytes.len() < 20 {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    if !(digits(0..4)
        && bytes[4] == b'-'
        && digits(5..7)
        && bytes[7] == b'-'
        && digits(8..10)
        && bytes[10] == b'T'
        && digits(11..13)
        && bytes[13] == b':'
        && digits(14..16)
        && bytes[16] == b':'
        && digits(17..19))
    {
        return false;
    }
    let mut rest = &bytes[19..];
    if let Some(after_dot) = rest.strip_prefix(b".") {
        let frac_len = after_dot.iter().take_while(|b| b.is_ascii_digit()).count();
        if frac_len == 0 {
            return false;
        }
        rest = &after_dot[frac_len..];
    }
    match rest {
        b"Z" => true,
        [b'+' | b'-', h1, h2, b':', m1, m2] => {
            h1.is_ascii_digit() && h2.is_ascii_digit() && m1.is_ascii_digit() && m2.is_ascii_digit()
        }
        _ => false,
    }
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn decode_base64(text: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = text.bytes().filter(|&b| !is_xml_space_byte(b)).collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if !clean.len().is_multiple_of(4) {
        return Err("invalid base64 length in <data>".to_string());
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    let last_chunk = clean.len() / 4 - 1;
    for (index, chunk) in clean.as_chunks::<4>().0.iter().enumerate() {
        let is_last = index == last_chunk;
        let a = base64_value(chunk[0]).ok_or_else(|| "invalid base64 character in <data>".to_string())?;
        let b = base64_value(chunk[1]).ok_or_else(|| "invalid base64 character in <data>".to_string())?;
        match (chunk[2], chunk[3]) {
            (b'=', b'=') if is_last => {
                out.push((a << 2) | (b >> 4));
            }
            (c_byte, b'=') if is_last => {
                let c = base64_value(c_byte).ok_or_else(|| "invalid base64 character in <data>".to_string())?;
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
            }
            (c_byte, d_byte) => {
                let c = base64_value(c_byte).ok_or_else(|| "invalid base64 character in <data>".to_string())?;
                let d = base64_value(d_byte).ok_or_else(|| "invalid base64 character in <data>".to_string())?;
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
}

struct OpenStepParser<'a> {
    text: &'a str,
    pos: usize,
}

const OPENSTEP_WORD: [bool; 256] = {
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

impl<'a> OpenStepParser<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, pos: 0 }
    }

    fn bytes(&self) -> &'a [u8] {
        self.text.as_bytes()
    }

    fn err(&self, message: impl std::fmt::Display) -> String {
        format!("invalid OpenStep plist at byte {}: {message}", self.pos)
    }

    fn skip(&mut self) -> Result<(), String> {
        let bytes = self.bytes();
        loop {
            while let Some(&b) = bytes.get(self.pos) {
                if is_xml_space_byte(b) {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            match bytes.get(self.pos..self.pos + 2) {
                Some(b"//") => {
                    while let Some(&b) = bytes.get(self.pos) {
                        self.pos += 1;
                        if b == b'\n' {
                            break;
                        }
                    }
                }
                Some(b"/*") => {
                    let start = self.pos;
                    self.pos += 2;
                    let mut closed = false;
                    while self.pos + 1 < bytes.len() {
                        if bytes[self.pos] == b'*' && bytes[self.pos + 1] == b'/' {
                            self.pos += 2;
                            closed = true;
                            break;
                        }
                        self.pos += 1;
                    }
                    if !closed {
                        return Err(format!("invalid OpenStep plist at byte {start}: unterminated block comment"));
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn peek(&mut self) -> Result<Option<u8>, String> {
        self.skip()?;
        Ok(self.bytes().get(self.pos).copied())
    }

    fn expect(&mut self, ch: u8) -> Result<(), String> {
        self.skip()?;
        if self.bytes().get(self.pos) == Some(&ch) {
            self.pos += 1;
            return Ok(());
        }
        Err(self.err(format!("expected `{}`", char::from(ch))))
    }

    fn parse_document(&mut self) -> Result<Value, String> {
        let value = match self.peek()? {
            Some(b'{' | b'(') => self.parse_value(0)?,
            _ => return Err(self.err("expected `{` or `(` at root of OpenStep property list")),
        };
        if self.peek()?.is_some() {
            return Err(self.err("unexpected trailing content"));
        }
        Ok(value)
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.skip()?;
        let bytes = self.bytes();
        if bytes.get(self.pos) == Some(&b'"') {
            let start = self.pos;
            self.pos += 1;
            let mut out = String::new();
            while let Some(&b) = bytes.get(self.pos) {
                if b == b'"' {
                    self.pos += 1;
                    return Ok(out);
                }
                if b == b'\\' {
                    self.pos += 1;
                    let Some(&esc) = bytes.get(self.pos) else {
                        return Err(format!("invalid OpenStep plist at byte {start}: unterminated string"));
                    };
                    self.pos += 1;
                    match esc {
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'a' => out.push('\u{7}'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'v' => out.push('\u{b}'),
                        b'"' | b'\\' => out.push(char::from(esc)),
                        b'U' | b'u' => {
                            let hex = self
                                .text
                                .get(self.pos..self.pos + 4)
                                .ok_or_else(|| self.err("truncated \\U escape"))?;
                            let code = u32::from_str_radix(hex, 16).map_err(|_| self.err("invalid \\U escape"))?;
                            let ch = char::from_u32(code).ok_or_else(|| self.err("invalid Unicode scalar"))?;
                            out.push(ch);
                            self.pos += 4;
                        }
                        b'0'..=b'7' => {
                            let mut val = u32::from(esc - b'0');
                            for _ in 0..2 {
                                if let Some(&next) = bytes.get(self.pos)
                                    && matches!(next, b'0'..=b'7')
                                {
                                    val = val * 8 + u32::from(next - b'0');
                                    self.pos += 1;
                                } else {
                                    break;
                                }
                            }
                            if let Some(ch) = char::from_u32(val) {
                                out.push(ch);
                            }
                        }
                        other => out.push(char::from(other)),
                    }
                } else {
                    let ch = self.text[self.pos..].chars().next().ok_or_else(|| self.err("unexpected EOF"))?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
            return Err(format!("invalid OpenStep plist at byte {start}: unterminated string"));
        }
        let start = self.pos;
        while let Some(&b) = bytes.get(self.pos) {
            if OPENSTEP_WORD[usize::from(b)] {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.err("expected a string"));
        }
        Ok(self.text[start..self.pos].to_string())
    }

    fn parse_data(&mut self) -> Result<Vec<u8>, String> {
        self.expect(b'<')?;
        let mut nibbles: Vec<u8> = Vec::new();
        let bytes = self.bytes();
        while let Some(&b) = bytes.get(self.pos) {
            self.pos += 1;
            if b == b'>' {
                if !nibbles.len().is_multiple_of(2) {
                    return Err(self.err("odd number of hex digits in OpenStep <data>"));
                }
                let mut out = Vec::with_capacity(nibbles.len() / 2);
                for pair in nibbles.as_chunks::<2>().0 {
                    out.push((pair[0] << 4) | pair[1]);
                }
                return Ok(out);
            }
            if is_xml_space_byte(b) {
                continue;
            }
            let digit = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return Err(self.err("invalid hex digit in OpenStep <data>")),
            };
            nibbles.push(digit);
        }
        Err(self.err("unterminated OpenStep <data>"))
    }

    fn parse_value(&mut self, depth: usize) -> Result<Value, String> {
        if depth >= MAX_DEPTH {
            return Err(self.err(format!("property list nesting exceeds {MAX_DEPTH} levels")));
        }
        match self.peek()? {
            Some(b'{') => {
                self.pos += 1;
                let mut map = BTreeMap::new();
                while self.peek()? != Some(b'}') {
                    let key = self.parse_string()?;
                    self.expect(b'=')?;
                    let value = self.parse_value(depth + 1)?;
                    self.expect(b';')?;
                    map.insert(key, value);
                }
                self.expect(b'}')?;
                Ok(Value::Dict(map))
            }
            Some(b'(') => {
                self.pos += 1;
                let mut items = Vec::new();
                while self.peek()? != Some(b')') {
                    items.push(self.parse_value(depth + 1)?);
                    if self.peek()? == Some(b',') {
                        self.pos += 1;
                    } else if self.peek()? != Some(b')') {
                        return Err(self.err("expected `,` or `)` in array"));
                    }
                }
                self.expect(b')')?;
                Ok(Value::Array(items))
            }
            Some(b'<') => Ok(Value::Data(self.parse_data()?)),
            Some(_) => Ok(Value::String(self.parse_string()?)),
            None => Err(self.err("unexpected end of input")),
        }
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn parse_WithFullXmlPlist10_ParsesEveryTypeAndEntity() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- top-level comment -->
<plist version="1.0">
<dict>
  <!-- inside dict -->
  <key>CFBundleIdentifier</key>
  <string>com.example.App</string>
  <key>Entities</key>
  <string>a &amp; b &lt; c &gt; &quot;d&quot; &apos;e&apos; &#65;&#x42;&#x1F600;</string>
  <key>CData</key>
  <string>before<![CDATA[<raw & text>]]>after</string>
  <key>EmptyString</key>
  <string/>
  <key>EmptyDict</key>
  <dict/>
  <key>EmptyArray</key>
  <array/>
  <key>EmptyData</key>
  <data></data>
  <key>IntDec</key>
  <integer>-42</integer>
  <key>IntHex</key>
  <integer>0x1a</integer>
  <key>RealStd</key>
  <real>3.5</real>
  <key>RealInf</key>
  <real>-inf</real>
  <key>RealNaN</key>
  <real>nan</real>
  <key>FlagTrue</key>
  <true/>
  <key>FlagFalse</key>
  <false/>
  <key>Stamp</key>
  <date>2026-12-20T06:00:00Z</date>
  <key>Blob</key>
  <data>
    3q2+
    7wEC
  </data>
  <key>List</key>
  <array>
    <string>one</string>
    <integer>2</integer>
  </array>
</dict>
</plist>
"#;
        let value = parse(xml).unwrap();
        assert_eq!(value.get("CFBundleIdentifier").and_then(Value::as_str), Some("com.example.App"));
        assert_eq!(value.get("Entities").and_then(Value::as_str), Some("a & b < c > \"d\" 'e' AB\u{1f600}"));
        assert_eq!(value.get("CData").and_then(Value::as_str), Some("before<raw & text>after"));
        assert_eq!(value.get("EmptyString").and_then(Value::as_str), Some(""));
        assert_eq!(value.get("EmptyDict").and_then(Value::as_dict).map(BTreeMap::len), Some(0));
        assert_eq!(value.get("EmptyArray").and_then(Value::as_array).map(<[Value]>::len), Some(0));
        assert_eq!(value.get("EmptyData").and_then(Value::as_data), Some(&[][..]));
        assert_eq!(value.get("IntDec").and_then(Value::as_integer), Some(-42));
        assert_eq!(value.get("IntHex").and_then(Value::as_integer), Some(26));
        assert_eq!(value.get("RealStd").and_then(Value::as_real), Some(3.5));
        assert_eq!(value.get("RealInf").and_then(Value::as_real), Some(f64::NEG_INFINITY));
        assert!(value.get("RealNaN").and_then(Value::as_real).is_some_and(f64::is_nan));
        assert_eq!(value.get("FlagTrue").and_then(Value::as_bool), Some(true));
        assert_eq!(value.get("FlagFalse").and_then(Value::as_bool), Some(false));
        assert_eq!(value.get("Stamp").and_then(Value::as_date), Some("2026-12-20T06:00:00Z"));
        assert_eq!(value.get("Blob").and_then(Value::as_data), Some(&[0xde, 0xad, 0xbe, 0xef, 0x01, 0x02][..]));
        let list = value.get("List").and_then(Value::as_array).unwrap();
        assert_eq!(list, &[Value::String("one".to_string()), Value::Integer(2)]);
    }

    #[test]
    fn parse_WithDoctypeInternalSubsetAndBomAndCrLf_Succeeds() {
        let xml = "\u{feff}<?xml version='1.0' encoding='UTF-8'?>\r\n<!DOCTYPE plist [\r\n  <!-- comment -->\r\n  <!ELEMENT plist ANY>\r\n]>\r\n<plist version='1.0'><string>line1\r\nline2\rline3</string></plist>\r\n";
        let value = parse(xml).unwrap();
        assert_eq!(value, Value::String("line1\nline2\nline3".to_string()));
    }

    #[test]
    fn parse_WithOpenStepAsciiPlist_ParsesDictArrayStringAndData() {
        let openstep = r#"
// OpenStep Info.plist
{
  CFBundleIdentifier = "com.example.OpenStep";
  /* block comment */
  UTExportedTypeDeclarations = (
    {
      UTTypeIdentifier = "com.example.doc";
      UTTypeConformsTo = ( "public.data", "public.content", );
    },
  );
  RawBytes = <dead beef 0102>;
  Escaped = "hello\n\t\"world\" \U0041";
}
"#;
        let value = parse(openstep).unwrap();
        assert_eq!(value.get("CFBundleIdentifier").and_then(Value::as_str), Some("com.example.OpenStep"));
        assert_eq!(value.get("RawBytes").and_then(Value::as_data), Some(&[0xde, 0xad, 0xbe, 0xef, 0x01, 0x02][..]));
        assert_eq!(value.get("Escaped").and_then(Value::as_str), Some("hello\n\t\"world\" A"));
        let exported = value.get("UTExportedTypeDeclarations").and_then(Value::as_array).unwrap();
        assert_eq!(exported.len(), 1);
        assert_eq!(exported[0].get("UTTypeIdentifier").and_then(Value::as_str), Some("com.example.doc"));
    }

    #[test]
    fn parseBytes_WithBinaryPlistHeader_ReturnsClearError() {
        let err = parse_bytes(b"bplist00\xd1\x01\x02").unwrap_err();
        assert!(err.contains("bplist") && err.contains("plutil"), "{err}");
    }

    #[test]
    fn parse_WithMalformedInputs_ReturnsErrors() {
        let cases = [
            "",
            "not a plist",
            "<plist version=\"1.0\"/>",
            "<plist version=\"1.0\"></plist>",
            "<plist version=\"1.0\"><dict><key>orphan</key></dict></plist>",
            "<plist version=\"1.0\"><dict><string>no-key</string></dict></plist>",
            "<plist version=\"1.0\"><string>unclosed</plist>",
            "<plist version=\"1.0\"><string>&unknown;</string></plist>",
            "<plist version=\"1.0\"><string>&#0;</string></plist>",
            "<plist version=\"1.0\"><integer>abc</integer></plist>",
            "<plist version=\"1.0\"><real>nope</real></plist>",
            "<plist version=\"1.0\"><date>yesterday</date></plist>",
            "<plist version=\"1.0\"><data>!!!</data></plist>",
            "<plist version=\"1.0\"><data>abc</data></plist>",
            "<plist version=\"1.0\"><unknown/></plist>",
            "<plist version=\"1.0\"><string>ok</string></plist> trailing",
            "{ key = \"unterminated }",
        ];
        for case in cases {
            assert!(parse(case).is_err(), "expected error for {case:?}");
        }
    }

    #[test]
    fn parse_WithExcessiveNesting_ReturnsError() {
        let mut xml = String::from("<plist version=\"1.0\">");
        for _ in 0..=MAX_DEPTH {
            xml.push_str("<array>");
        }
        for _ in 0..=MAX_DEPTH {
            xml.push_str("</array>");
        }
        xml.push_str("</plist>");
        let err = parse(&xml).unwrap_err();
        assert!(err.contains("nesting exceeds"), "{err}");
    }
}
