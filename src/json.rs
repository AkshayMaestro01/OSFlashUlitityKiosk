//! Small bounded JSON reader for command output and versioned manifests.
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Value>),
    Object(BTreeMap<String, Value>),
}

impl Value {
    pub fn get(&self, key: &str) -> &Self {
        match self {
            Self::Object(map) => map.get(key).unwrap_or(&Self::Null),
            _ => &Self::Null,
        }
    }
    pub fn str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn u64(&self) -> Option<u64> {
        match self {
            Self::Number(s) | Self::String(s) => s.parse().ok(),
            _ => None,
        }
    }
    pub fn bool(&self) -> Option<bool> {
        if let Self::Bool(b) = self {
            Some(*b)
        } else {
            None
        }
    }
    pub fn array(&self) -> Option<&[Self]> {
        if let Self::Array(a) = self {
            Some(a)
        } else {
            None
        }
    }
}

pub fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn parse(s: &str) -> Result<Value, String> {
    fn valid_number(s: &str) -> bool {
        let b = s.as_bytes();
        let mut i = 0;
        if b.get(i) == Some(&b'-') {
            i += 1;
        }
        match b.get(i) {
            Some(b'0') => i += 1,
            Some(b'1'..=b'9') => {
                i += 1;
                while b.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
            }
            _ => return false,
        }
        if b.get(i) == Some(&b'.') {
            i += 1;
            let start = i;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i == start {
                return false;
            }
        }
        if matches!(b.get(i), Some(b'e' | b'E')) {
            i += 1;
            if matches!(b.get(i), Some(b'+' | b'-')) {
                i += 1;
            }
            let start = i;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i == start {
                return false;
            }
        }
        i == b.len()
    }
    struct Parser<'a> {
        b: &'a [u8],
        i: usize,
    }
    impl Parser<'_> {
        fn ws(&mut self) {
            while self.b.get(self.i).is_some_and(u8::is_ascii_whitespace) {
                self.i += 1;
            }
        }
        fn take(&mut self, c: u8) -> bool {
            self.ws();
            if self.b.get(self.i) == Some(&c) {
                self.i += 1;
                true
            } else {
                false
            }
        }
        fn string(&mut self) -> Result<String, String> {
            if !self.take(b'"') {
                return Err("expected string".into());
            }
            let mut out = Vec::new();
            loop {
                let c = *self.b.get(self.i).ok_or("unterminated string")?;
                self.i += 1;
                match c {
                    b'"' => return String::from_utf8(out).map_err(|_| "invalid UTF-8".into()),
                    b'\\' => {
                        let esc = *self.b.get(self.i).ok_or("invalid escape")?;
                        self.i += 1;
                        match esc {
                            b'"' | b'\\' | b'/' => out.push(esc),
                            b'n' => out.push(b'\n'),
                            b'r' => out.push(b'\r'),
                            b't' => out.push(b'\t'),
                            b'b' => out.push(8),
                            b'f' => out.push(12),
                            b'u' => {
                                let hex =
                                    self.b.get(self.i..self.i + 4).ok_or("invalid unicode")?;
                                let n = u16::from_str_radix(
                                    std::str::from_utf8(hex).map_err(|_| "invalid unicode")?,
                                    16,
                                )
                                .map_err(|_| "invalid unicode")?;
                                self.i += 4;
                                let scalar = if (0xd800..=0xdbff).contains(&n) {
                                    if self.b.get(self.i..self.i + 2) != Some(b"\\u") {
                                        return Err("invalid surrogate".into());
                                    }
                                    self.i += 2;
                                    let hex = self
                                        .b
                                        .get(self.i..self.i + 4)
                                        .ok_or("invalid surrogate")?;
                                    let low = u16::from_str_radix(
                                        std::str::from_utf8(hex)
                                            .map_err(|_| "invalid surrogate")?,
                                        16,
                                    )
                                    .map_err(|_| "invalid surrogate")?;
                                    self.i += 4;
                                    if !(0xdc00..=0xdfff).contains(&low) {
                                        return Err("invalid surrogate".into());
                                    }
                                    0x10000 + ((n as u32 - 0xd800) << 10) + low as u32 - 0xdc00
                                } else {
                                    n as u32
                                };
                                let ch = char::from_u32(scalar).ok_or("invalid unicode")?;
                                out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                            }
                            _ => return Err("invalid escape".into()),
                        }
                    }
                    0..=31 => return Err("control character in string".into()),
                    _ => out.push(c),
                }
            }
        }
        fn value(&mut self, depth: usize) -> Result<Value, String> {
            if depth > 64 {
                return Err("JSON nesting limit".into());
            }
            self.ws();
            match self.b.get(self.i).copied().ok_or("unexpected end")? {
                b'"' => self.string().map(Value::String),
                b'{' => {
                    self.i += 1;
                    let mut map = BTreeMap::new();
                    if self.take(b'}') {
                        return Ok(Value::Object(map));
                    }
                    loop {
                        let key = self.string()?;
                        if !self.take(b':') {
                            return Err("expected colon".into());
                        }
                        if map.insert(key, self.value(depth + 1)?).is_some() {
                            return Err("duplicate key".into());
                        }
                        if self.take(b'}') {
                            break;
                        }
                        if !self.take(b',') {
                            return Err("expected comma".into());
                        }
                    }
                    Ok(Value::Object(map))
                }
                b'[' => {
                    self.i += 1;
                    let mut a = Vec::new();
                    if self.take(b']') {
                        return Ok(Value::Array(a));
                    }
                    loop {
                        a.push(self.value(depth + 1)?);
                        if self.take(b']') {
                            break;
                        }
                        if !self.take(b',') {
                            return Err("expected comma".into());
                        }
                    }
                    Ok(Value::Array(a))
                }
                _ => {
                    let start = self.i;
                    while self
                        .b
                        .get(self.i)
                        .is_some_and(|c| !c.is_ascii_whitespace() && !b",]}".contains(c))
                    {
                        self.i += 1;
                    }
                    let token =
                        std::str::from_utf8(&self.b[start..self.i]).map_err(|_| "invalid token")?;
                    match token {
                        "null" => Ok(Value::Null),
                        "true" => Ok(Value::Bool(true)),
                        "false" => Ok(Value::Bool(false)),
                        n if valid_number(n) => Ok(Value::Number(n.into())),
                        _ => Err("invalid JSON token".into()),
                    }
                }
            }
        }
    }
    if s.len() > 16 * 1024 * 1024 {
        return Err("JSON size limit".into());
    }
    let mut p = Parser {
        b: s.as_bytes(),
        i: 0,
    };
    let v = p.value(0)?;
    p.ws();
    if p.i != p.b.len() {
        return Err("trailing JSON".into());
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip() {
        let s = "a\n\"\\雪";
        assert_eq!(parse(&quote(s)).unwrap().str(), Some(s));
    }
    #[test]
    fn rejects_duplicate() {
        assert!(parse(r#"{"a":1,"a":2}"#).is_err());
    }
    #[test]
    fn rejects_trailing() {
        assert!(parse("{} x").is_err());
    }
}
