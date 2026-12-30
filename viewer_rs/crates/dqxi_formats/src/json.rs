//! JSON output that matches Python's `json.dumps(obj, indent=2)` byte for byte
//! (2-space indent, `": "`, ASCII-only with `\uXXXX` escapes), and an insertion-ordered map
//! for dicts whose key order is part of the output.

use crate::paths::Shown;
use serde::ser::{Serialize, SerializeMap, Serializer};

/// A dict that keeps insertion order when serialised.
#[derive(Clone, Debug)]
pub struct OrderedMap<V>(pub Vec<(String, V)>);

impl<V> Default for OrderedMap<V> {
    fn default() -> Self {
        OrderedMap(Vec::new())
    }
}

impl<V> OrderedMap<V> {
    pub fn push(&mut self, key: &str, value: V) {
        self.0.push((key.to_string(), value));
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        self.0.iter().map(|(k, v)| (k, v))
    }
}

impl OrderedMap<u64> {
    /// `collections.Counter` style increment (new keys go to the end).
    pub fn add(&mut self, key: &str, n: u64) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v += n,
            None => self.0.push((key.to_string(), n)),
        }
    }

    /// `Counter.most_common()` order: by count descending, ties keep insertion order.
    pub fn sort_by_count_desc(&mut self) {
        self.0.sort_by(|a, b| b.1.cmp(&a.1));
    }
}

impl<V: Serialize> Serialize for OrderedMap<V> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

/// Escapes every non-ASCII character as `\uXXXX` (UTF-16 surrogate pairs above U+FFFF), the
/// way Python's default `ensure_ascii=True` does. Only string contents can be non-ASCII in JSON,
/// so this is safe on a whole document.
pub fn ensure_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u16; 2];
            for unit in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_python_formatting() {
        let mut m = OrderedMap::default();
        m.push("b", serde_json::json!([1, 2]));
        m.push("a", serde_json::json!({}));
        m.push("t", serde_json::json!("やくそう😀"));
        // python: json.dumps({"b":[1,2],"a":{},"t":"やくそう😀"}, indent=2)
        let want = "{\n  \"b\": [\n    1,\n    2\n  ],\n  \"a\": {},\n  \"t\": \"\\u3084\\u304f\\u305d\\u3046\\ud83d\\ude00\"\n}";
        assert_eq!(dumps_indent2(&m), want);
    }
}

/// Python's `repr(float)`: shortest round-trip digits, scientific notation when the decimal
/// exponent is < -4 or >= 16 (`1e-05`, `1.5e+16`), `NaN` / `Infinity` for non-finite values.
pub fn py_float(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    let sci = format!("{:e}", x.abs()); // shortest digit count, e.g. "1.2345e-5"
    // Python picks, among the shortest round-tripping strings, the one correctly rounded from the
    // exact binary value (ties to even); Rust's last digit can differ on exact ties (float32 values
    // such as -29.4501495361328125 -> Python ...812, Rust ...813). Re-round to the same length.
    let n = sci.split_once('e').unwrap().0.chars().filter(|c| c.is_ascii_digit()).count();
    let even = format!("{:.*e}", n - 1, x.abs());
    // ...unless that string no longer reads back as x (at a power of two the gap below is half as
    // wide: repr(2**-24) is 5.960464477539063e-08, not ...062)
    let sci = if even.parse::<f64>() == Ok(x.abs()) { even } else { sci };
    let (mant, exp) = sci.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let sign = if x < 0.0 { "-" } else { "" };
    if (-4..16).contains(&exp) {
        let body = if exp >= 0 {
            let int_len = exp as usize + 1;
            if digits.len() <= int_len {
                format!("{}{}.0", digits, "0".repeat(int_len - digits.len()))
            } else {
                format!("{}.{}", &digits[..int_len], &digits[int_len..])
            }
        } else {
            format!("0.{}{}", "0".repeat((-exp - 1) as usize), digits)
        };
        format!("{sign}{body}")
    } else {
        let rest = if digits.len() > 1 { format!(".{}", &digits[1..]) } else { String::new() };
        let esign = if exp < 0 { '-' } else { '+' };
        format!("{sign}{}{rest}e{esign}{:02}", &digits[..1], exp.abs())
    }
}

/// Non-finite floats cannot pass through serde_json; they are written as these strings and
/// turned into Python's bare `NaN` / `Infinity` after serialisation. Use with
/// `#[serde(serialize_with = "crate::json::py_f64")]` or wrap values in [`PyF64`].
const NAN: &str = "\u{1}PyNaN\u{1}";
const INF: &str = "\u{1}PyInf\u{1}";
const NINF: &str = "\u{1}PyNInf\u{1}";

/// An f64 that serialises like Python (including NaN / Infinity).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PyF64(pub f64);

impl Serialize for PyF64 {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let x = self.0;
        if x.is_nan() {
            s.serialize_str(NAN)
        } else if x.is_infinite() {
            s.serialize_str(if x > 0.0 { INF } else { NINF })
        } else {
            s.serialize_f64(x)
        }
    }
}

/// One formatter for both of Python's layouts: `indent=2` (pretty) and the default compact form.
struct PyFormatter {
    pretty: bool,
    /// `separators=(",", ":")`
    tight: bool,
    step: &'static [u8],
    indent: usize,
    has_value: bool,
}

impl PyFormatter {
    fn newline<W: ?Sized + std::io::Write>(&self, w: &mut W) -> std::io::Result<()> {
        w.write_all(b"\n")?;
        for _ in 0..self.indent {
            w.write_all(self.step)?;
        }
        Ok(())
    }
    fn open<W: ?Sized + std::io::Write>(&mut self, w: &mut W, c: &[u8]) -> std::io::Result<()> {
        self.indent += 1;
        self.has_value = false;
        w.write_all(c)
    }
    fn close<W: ?Sized + std::io::Write>(&mut self, w: &mut W, c: &[u8]) -> std::io::Result<()> {
        self.indent -= 1;
        if self.pretty && self.has_value {
            self.newline(w)?;
        }
        w.write_all(c)
    }
    fn item<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> {
        if self.pretty {
            if !first {
                w.write_all(b",")?;
            }
            self.newline(w)
        } else if first {
            Ok(())
        } else if self.tight {
            w.write_all(b",")
        } else {
            w.write_all(b", ")
        }
    }
}

impl serde_json::ser::Formatter for PyFormatter {
    fn begin_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.open(w, b"[")
    }
    fn end_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.close(w, b"]")
    }
    fn begin_array_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> {
        self.item(w, first)
    }
    fn end_array_value<W: ?Sized + std::io::Write>(&mut self, _w: &mut W) -> std::io::Result<()> {
        self.has_value = true;
        Ok(())
    }
    fn begin_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.open(w, b"{")
    }
    fn end_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.close(w, b"}")
    }
    fn begin_object_key<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> {
        self.item(w, first)
    }
    fn begin_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        w.write_all(if self.tight { b":" } else { b": " })
    }
    fn end_object_value<W: ?Sized + std::io::Write>(&mut self, _w: &mut W) -> std::io::Result<()> {
        self.has_value = true;
        Ok(())
    }
    fn write_f64<W: ?Sized + std::io::Write>(&mut self, w: &mut W, x: f64) -> std::io::Result<()> {
        w.write_all(py_float(x).as_bytes())
    }
    fn write_f32<W: ?Sized + std::io::Write>(&mut self, w: &mut W, x: f32) -> std::io::Result<()> {
        w.write_all(py_float(x as f64).as_bytes())
    }
}

fn dumps<T: Serialize + ?Sized>(value: &T, pretty: bool, ascii: bool) -> String {
    dumps_with(value, pretty, b"  ", ascii)
}

/// `json.dumps(value, indent=n)` (ASCII-escaped), n = 0, 1 or 2.
pub fn dumps_with_indent<T: Serialize + ?Sized>(value: &T, n: usize) -> String {
    dumps_with(value, true, match n { 0 => b"", 1 => b" ", _ => b"  " }, true)
}

/// `json.dumps(value, indent=n, ensure_ascii=False)`, n = 0, 1 or 2.
pub fn dumps_utf8_with_indent<T: Serialize + ?Sized>(value: &T, n: usize) -> String {
    dumps_with(value, true, match n { 0 => b"", 1 => b" ", _ => b"  " }, false)
}

/// `json.dumps(value, indent=1)` (ASCII-escaped).
pub fn dumps_indent1<T: Serialize + ?Sized>(value: &T) -> String {
    dumps_with(value, true, b" ", true)
}

fn dumps_with<T: Serialize + ?Sized>(value: &T, pretty: bool, step: &'static [u8], ascii: bool) -> String {
    dumps_full(value, pretty, false, step, ascii)
}

/// `json.dumps(value, separators=(",", ":"), ensure_ascii=...)`.
pub fn dumps_tight<T: Serialize + ?Sized>(value: &T, ascii: bool) -> String {
    dumps_full(value, false, true, b"", ascii)
}

fn dumps_full<T: Serialize + ?Sized>(value: &T, pretty: bool, tight: bool, step: &'static [u8], ascii: bool) -> String {
    let mut buf = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, PyFormatter { pretty, tight, step, indent: 0, has_value: false });
    value.serialize(&mut ser).expect("JSON serialisation");
    let mut s = String::from_utf8(buf).expect("utf-8");
    if s.contains('\u{1}') || s.contains("\\u0001") {
        for (tok, bare) in [(NAN, "NaN"), (INF, "Infinity"), (NINF, "-Infinity")] {
            let esc = tok.replace('\u{1}', "\\u0001");
            s = s.replace(&format!("\"{esc}\""), bare);
        }
    }
    if ascii { ensure_ascii(&s) } else { s }
}

/// `json.dumps(value, indent=2)` (ASCII-escaped, Python's default).
pub fn dumps_indent2<T: Serialize + ?Sized>(value: &T) -> String {
    dumps(value, true, true)
}

/// `json.dumps(value, indent=2, ensure_ascii=False)`.
pub fn dumps_indent2_utf8<T: Serialize + ?Sized>(value: &T) -> String {
    dumps(value, true, false)
}

/// `json.dumps(value, ensure_ascii=...)` without indent.
pub fn dumps_compact<T: Serialize + ?Sized>(value: &T, ascii: bool) -> String {
    dumps(value, false, ascii)
}

#[cfg(test)]
mod compact_tests {
    #[test]
    fn python_compact_separators() {
        // python: json.dumps({"a": [1, 2], "b": {"c": "é"}}, ensure_ascii=False)
        let v = serde_json::json!({"a": [1, 2], "b": {"c": "é"}});
        assert_eq!(super::dumps_compact(&v, false), "{\"a\": [1, 2], \"b\": {\"c\": \"é\"}}");
    }
}

#[cfg(test)]
mod float_tests {
    use super::*;

    #[test]
    fn python_float_repr() {
        // python: [repr(x) for x in (1.0, 0.1, 123.456, 1e16, 1.5e16, 1e-05, 0.0001, -2.5, 1234567.0, 0.10000000149011612)]
        let cases = [
            (1.0, "1.0"), (0.1, "0.1"), (123.456, "123.456"), (1e16, "1e+16"), (1.5e16, "1.5e+16"),
            (1e-5, "1e-05"), (0.0001, "0.0001"), (-2.5, "-2.5"), (1234567.0, "1234567.0"),
            (0.1f32 as f64, "0.10000000149011612"), (-0.0, "-0.0"), (1e300, "1e+300"), (123456789012345.6, "123456789012345.6"),
        ];
        for (x, want) in cases {
            assert_eq!(py_float(x), want, "{x}");
        }
    }

    #[test]
    fn nan_and_inf_like_python() {
        // python: json.dumps([float("nan"), float("inf"), -float("inf"), 1.0])
        let v = [PyF64(f64::NAN), PyF64(f64::INFINITY), PyF64(f64::NEG_INFINITY), PyF64(1.0)];
        assert_eq!(dumps_compact(&v, true), "[NaN, Infinity, -Infinity, 1.0]");
    }
}

/// A JSON value with Python semantics: dict key order kept, floats printed like `repr`, NaN allowed.
#[derive(Clone, Debug, PartialEq)]
pub enum Py {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Py>),
    Dict(Vec<(String, Py)>),
}

impl Py {
    pub fn dict() -> Py {
        Py::Dict(Vec::new())
    }
    /// Sets `key` (replacing an existing one in place, like a Python dict).
    pub fn set(&mut self, key: &str, v: impl Into<Py>) -> &mut Py {
        if let Py::Dict(items) = self {
            let v = v.into();
            match items.iter_mut().find(|(k, _)| k == key) {
                Some((_, old)) => *old = v,
                None => items.push((key.to_string(), v)),
            }
        }
        self
    }
    pub fn get(&self, key: &str) -> Option<&Py> {
        match self {
            Py::Dict(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

impl From<bool> for Py { fn from(v: bool) -> Py { Py::Bool(v) } }
impl From<i64> for Py { fn from(v: i64) -> Py { Py::Int(v) } }
impl From<u64> for Py { fn from(v: u64) -> Py { Py::Int(v as i64) } }
impl From<u32> for Py { fn from(v: u32) -> Py { Py::Int(v as i64) } }
impl From<i32> for Py { fn from(v: i32) -> Py { Py::Int(v as i64) } }
impl From<u16> for Py { fn from(v: u16) -> Py { Py::Int(v as i64) } }
impl From<u8> for Py { fn from(v: u8) -> Py { Py::Int(v as i64) } }
impl From<usize> for Py { fn from(v: usize) -> Py { Py::Int(v as i64) } }
impl From<f64> for Py { fn from(v: f64) -> Py { Py::Float(v) } }
impl From<f32> for Py { fn from(v: f32) -> Py { Py::Float(v as f64) } }
impl From<String> for Py { fn from(v: String) -> Py { Py::Str(v) } }
impl From<&str> for Py { fn from(v: &str) -> Py { Py::Str(v.to_string()) } }
impl<T: Into<Py>> From<Vec<T>> for Py { fn from(v: Vec<T>) -> Py { Py::List(v.into_iter().map(Into::into).collect()) } }

impl Serialize for Py {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Py::Null => s.serialize_unit(),
            Py::Bool(b) => s.serialize_bool(*b),
            Py::Int(i) => s.serialize_i64(*i),
            Py::Float(f) => PyF64(*f).serialize(s),
            Py::Str(t) => s.serialize_str(t),
            Py::List(v) => {
                use serde::ser::SerializeSeq;
                let mut seq = s.serialize_seq(Some(v.len()))?;
                for x in v {
                    seq.serialize_element(x)?;
                }
                seq.end()
            }
            Py::Dict(items) => {
                let mut m = s.serialize_map(Some(items.len()))?;
                for (k, v) in items {
                    m.serialize_entry(k, v)?;
                }
                m.end()
            }
        }
    }
}

/// `json.loads(text)` with Python's semantics: dict key order kept (a repeated key keeps its first
/// position and the last value), numbers with `.`/`e` are floats and the rest ints, NaN / Infinity accepted.
pub fn loads(text: &str) -> Result<Py, String> {
    struct P<'a> {
        s: &'a [u8],
        i: usize,
    }
    impl P<'_> {
        fn ws(&mut self) {
            while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
                self.i += 1;
            }
        }
        fn err<T>(&self, what: &str) -> Result<T, String> {
            Err(format!("{what} at char {}", self.i))
        }
        fn lit(&mut self, w: &str) -> bool {
            if self.s[self.i..].starts_with(w.as_bytes()) {
                self.i += w.len();
                true
            } else {
                false
            }
        }
        fn hex4(&mut self) -> Result<u32, String> {
            let h = self.s.get(self.i..self.i + 4).and_then(|b| std::str::from_utf8(b).ok()).and_then(|t| u32::from_str_radix(t, 16).ok());
            self.i += 4;
            h.ok_or_else(|| format!("Invalid \\uXXXX escape at char {}", self.i))
        }
        fn string(&mut self) -> Result<String, String> {
            self.i += 1; // opening quote
            let mut out = String::new();
            loop {
                let start = self.i;
                while self.i < self.s.len() && self.s[self.i] != b'"' && self.s[self.i] != b'\\' {
                    self.i += 1;
                }
                out.push_str(std::str::from_utf8(&self.s[start..self.i]).map_err(|e| e.to_string())?);
                match self.s.get(self.i) {
                    None => return self.err("Unterminated string"),
                    Some(b'"') => {
                        self.i += 1;
                        return Ok(out);
                    }
                    _ => {
                        self.i += 1;
                        let c = *self.s.get(self.i).ok_or("Unterminated string")?;
                        self.i += 1;
                        match c {
                            b'"' => out.push('"'),
                            b'\\' => out.push('\\'),
                            b'/' => out.push('/'),
                            b'b' => out.push('\u{8}'),
                            b'f' => out.push('\u{c}'),
                            b'n' => out.push('\n'),
                            b'r' => out.push('\r'),
                            b't' => out.push('\t'),
                            b'u' => {
                                let mut cp = self.hex4()?;
                                if (0xD800..0xDC00).contains(&cp) && self.s[self.i..].starts_with(b"\\u") {
                                    let save = self.i;
                                    self.i += 2;
                                    let lo = self.hex4()?;
                                    if (0xDC00..0xE000).contains(&lo) {
                                        cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                                    } else {
                                        self.i = save;
                                    }
                                }
                                out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                            }
                            _ => return self.err("Invalid \\escape"),
                        }
                    }
                }
            }
        }
        fn value(&mut self) -> Result<Py, String> {
            self.ws();
            let Some(&c) = self.s.get(self.i) else { return self.err("Expecting value") };
            match c {
                b'{' => {
                    self.i += 1;
                    let mut d = Py::dict();
                    self.ws();
                    if self.s.get(self.i) == Some(&b'}') {
                        self.i += 1;
                        return Ok(d);
                    }
                    loop {
                        self.ws();
                        if self.s.get(self.i) != Some(&b'"') {
                            return self.err("Expecting property name enclosed in double quotes");
                        }
                        let k = self.string()?;
                        self.ws();
                        if !self.lit(":") {
                            return self.err("Expecting ':' delimiter");
                        }
                        let v = self.value()?;
                        d.set(&k, v);
                        self.ws();
                        if self.lit(",") {
                            continue;
                        }
                        if self.lit("}") {
                            return Ok(d);
                        }
                        return self.err("Expecting ',' delimiter");
                    }
                }
                b'[' => {
                    self.i += 1;
                    let mut l = Vec::new();
                    self.ws();
                    if self.lit("]") {
                        return Ok(Py::List(l));
                    }
                    loop {
                        l.push(self.value()?);
                        self.ws();
                        if self.lit(",") {
                            continue;
                        }
                        if self.lit("]") {
                            return Ok(Py::List(l));
                        }
                        return self.err("Expecting ',' delimiter");
                    }
                }
                b'"' => Ok(Py::Str(self.string()?)),
                _ if self.lit("null") => Ok(Py::Null),
                _ if self.lit("true") => Ok(Py::Bool(true)),
                _ if self.lit("false") => Ok(Py::Bool(false)),
                _ if self.lit("NaN") => Ok(Py::Float(f64::NAN)),
                _ if self.lit("Infinity") => Ok(Py::Float(f64::INFINITY)),
                _ if self.lit("-Infinity") => Ok(Py::Float(f64::NEG_INFINITY)),
                _ => {
                    let start = self.i;
                    if self.s[self.i] == b'-' {
                        self.i += 1;
                    }
                    let mut float = false;
                    while let Some(&b) = self.s.get(self.i) {
                        match b {
                            b'0'..=b'9' => {}
                            b'.' | b'e' | b'E' => float = true,
                            b'+' | b'-' if float => {}
                            _ => break,
                        }
                        self.i += 1;
                    }
                    let t = std::str::from_utf8(&self.s[start..self.i]).unwrap();
                    if t.is_empty() || t == "-" {
                        return self.err("Expecting value");
                    }
                    if float {
                        t.parse::<f64>().map(Py::Float).map_err(|e| e.to_string())
                    } else {
                        Ok(t.parse::<i64>().map(Py::Int).unwrap_or_else(|_| Py::Float(t.parse().unwrap_or(f64::NAN))))
                    }
                }
            }
        }
    }
    let mut p = P { s: text.as_bytes(), i: 0 };
    let v = p.value()?;
    p.ws();
    if p.i != p.s.len() {
        return p.err("Extra data");
    }
    Ok(v)
}

/// `json.loads(path.read_text("utf-8"))` (a UTF-8 BOM is an error in Python too, so none is skipped).
pub fn load_file(path: &std::path::Path) -> Result<Py, String> {
    loads(&std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.shown()))?)
}

/// Reads many files on all cores, in order. Only a few are in memory at a time: a level is some megabytes.
pub fn load_ahead(paths: &[std::path::PathBuf]) -> impl Iterator<Item = Result<Py, String>> + '_ {
    paths.chunks(128).flat_map(|part| crate::extract::par_in_order(part, |p| load_file(p)))
}

/// [`load_ahead`] with a function for every file.
pub fn load_each(
    paths: &[std::path::PathBuf],
    mut each: impl FnMut(usize, Result<Py, String>) -> Result<(), String>,
) -> Result<(), String> {
    load_ahead(paths).enumerate().try_for_each(|(i, doc)| each(i, doc))
}

impl Py {
    pub fn as_str(&self) -> Option<&str> {
        if let Py::Str(s) = self { Some(s) } else { None }
    }
    /// An int as Python's `isinstance(v, int)` sees it (bools are ints).
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Py::Int(i) => Some(*i),
            Py::Bool(b) => Some(*b as i64),
            _ => None,
        }
    }
    pub fn as_list(&self) -> Option<&[Py]> {
        if let Py::List(l) = self { Some(l) } else { None }
    }
    pub fn items(&self) -> &[(String, Py)] {
        if let Py::Dict(d) = self { d } else { &[] }
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Py> {
        match self {
            Py::Dict(items) => items.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    /// Python `float(v)` (ints, bools, floats and numeric strings).
    pub fn as_float(&self) -> Option<f64> {
        match self {
            Py::Int(i) => Some(*i as f64),
            Py::Bool(b) => Some(*b as i64 as f64),
            Py::Float(f) => Some(*f),
            Py::Str(s) => {
                let t = s.trim().replace('_', "");
                match t.to_ascii_lowercase().trim_start_matches(['+', '-']) {
                    "inf" | "infinity" | "nan" => t.parse::<f64>().ok().or_else(|| {
                        let neg = t.starts_with('-');
                        let v = if t.to_ascii_lowercase().contains("nan") { f64::NAN } else { f64::INFINITY };
                        Some(if neg { -v } else { v })
                    }),
                    _ => t.parse().ok(),
                }
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod loads_tests {
    use super::*;
    #[test]
    fn python_semantics() {
        let v = loads(r#"{"b": 1, "a": [1.0, 2, "xé😀", null, true, NaN], "b": 3}"#).unwrap();
        assert_eq!(v.items()[0].0, "b");
        assert_eq!(v.get("b"), Some(&Py::Int(3)));
        let l = v.get("a").unwrap().as_list().unwrap();
        assert_eq!(l[0], Py::Float(1.0));
        assert_eq!(l[1], Py::Int(2));
        assert_eq!(l[2], Py::Str("xé😀".into()));
        assert_eq!(dumps_compact(&v, false), r#"{"b": 3, "a": [1.0, 2, "xé😀", null, true, NaN]}"#);
    }
}

#[cfg(test)]
mod py_float_ties {
    #[test]
    fn exact_ties_round_half_even() {
        // python: repr(-29.4501495361328125), repr(0.1), repr(1e22), repr(5e-324), repr(1.7976931348623157e308), repr(123456789.125)
        assert_eq!(super::py_float(-29.4501495361328125), "-29.450149536132812");
        assert_eq!(super::py_float(0.1), "0.1");
        assert_eq!(super::py_float(1e22), "1e+22");
        assert_eq!(super::py_float(5e-324), "5e-324");
        assert_eq!(super::py_float(1.7976931348623157e308), "1.7976931348623157e+308");
        assert_eq!(super::py_float(123456789.125), "123456789.125");
        assert_eq!(super::py_float(2f64.powi(-24)), "5.960464477539063e-08");
        assert_eq!(super::py_float(2f64.powi(-25)), "2.9802322387695312e-08");
    }
}
