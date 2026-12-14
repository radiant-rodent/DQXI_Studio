//! Python's `repr()` for the values the tools print into text files (disassembly listings).

/// `str.isprintable()` for one character: false for the Unicode categories Cc, Cf, Cs, Co, Cn,
/// Zl, Zp and Zs other than the ASCII space. Covers the ranges that occur in game text; unassigned
/// code points (Cn) are approximated by the noncharacters and the unassigned planes.
pub fn is_printable(c: char) -> bool {
    let o = c as u32;
    if o == 0x20 {
        return true;
    }
    let not = matches!(o,
        0x00..=0x1F | 0x7F..=0xA0 | 0xAD
        | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x180E
        | 0x1680 | 0x2000..=0x200F | 0x2028..=0x202F | 0x205F..=0x2064 | 0x2066..=0x206F
        | 0x3000 | 0xD800..=0xF8FF | 0xFDD0..=0xFDEF | 0xFEFF | 0xFFF0..=0xFFFB
        | 0x110BD | 0x110CD | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F
        | 0xF0000..=0x10FFFF);
    let nonchar = (o & 0xFFFE) == 0xFFFE;
    let unassigned_planes = (0x30000..=0xDFFFF).contains(&o) && !(0x30000..=0x3134F).contains(&o) && !(0x31350..=0x323AF).contains(&o);
    !(not || nonchar || unassigned_planes)
}

/// `repr(str)`.
pub fn str_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if !is_printable(c) => {
                let o = c as u32;
                if o < 0x100 {
                    out.push_str(&format!("\\x{o:02x}"));
                } else if o < 0x10000 {
                    out.push_str(&format!("\\u{o:04x}"));
                } else {
                    out.push_str(&format!("\\U{o:08x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// `repr(float)` (`nan`, `inf`, `-inf` for non-finite values).
pub fn float_repr(x: f64) -> String {
    if x.is_nan() {
        "nan".into()
    } else if x.is_infinite() {
        if x > 0.0 { "inf".into() } else { "-inf".into() }
    } else {
        crate::json::py_float(x)
    }
}


/// Python `f"{x:.{prec}f}"` (correct rounding of the exact binary value, `-0.0000` kept).
pub fn fixed(x: f64, prec: usize) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let s = format!("{:.*}", prec, x);
    // Rust drops the sign of a negative value that rounds to zero; Python keeps it
    if x.is_sign_negative() && !s.starts_with('-') { format!("-{s}") } else { s }
}

/// Python `f"{x:g}"` (6 significant digits, trailing zeros removed).
pub fn general(x: f64) -> String {
    general_prec(x, 6)
}

/// Python `f"{x:.{p}g}"`.
pub fn general_prec(x: f64, p: usize) -> String {
    let p = p.max(1);
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    let sci = format!("{:.*e}", p - 1, x); // d.ddd e±X after correct rounding to p digits
    let (mant, exp) = sci.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    if (-4..p as i32).contains(&exp) {
        let s = fixed(x, (p as i32 - 1 - exp) as usize);
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
    } else {
        let mant = if mant.contains('.') { mant.trim_end_matches('0').trim_end_matches('.') } else { mant };
        format!("{mant}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_python() {
        // python: repr("it's"), repr('a"b'), repr("a'b\"c"), repr("tab\there"), repr("\x01\x7f\xa0"), repr("やくそう　")
        assert_eq!(str_repr("it's"), "\"it's\"");
        assert_eq!(str_repr("a\"b"), "'a\"b'");
        assert_eq!(str_repr("a'b\"c"), "'a\\'b\"c'");
        assert_eq!(str_repr("tab\there"), "'tab\\there'");
        assert_eq!(str_repr("\x01\x7f\u{a0}"), "'\\x01\\x7f\\xa0'");
        assert_eq!(str_repr("やくそう\u{3000}"), "'やくそう\\u3000'");
        assert_eq!(float_repr(f64::NAN), "nan");
        assert_eq!(float_repr(0.5), "0.5");
    }

    #[test]
    fn fixed_and_general_like_python() {
        let vals = [0.00005, 0.00015, 0.12345, 0.5, 1.5, 2.5, -0.00001, 1e-9, 123.45675, 0.2 + 0.1, 1.0 / 3.0, 2.675, -2.5e-5, 1e20];
        let f4 = ["0.0001", "0.0001", "0.1235", "0.5000", "1.5000", "2.5000", "-0.0000", "0.0000", "123.4567", "0.3000", "0.3333", "2.6750", "-0.0000", "100000000000000000000.0000"];
        let f5 = ["0.00005", "0.00015", "0.12345", "0.50000", "1.50000", "2.50000", "-0.00001", "0.00000", "123.45675", "0.30000", "0.33333", "2.67500", "-0.00003", "100000000000000000000.00000"];
        let f3 = ["0.000", "0.000", "0.123", "0.500", "1.500", "2.500", "-0.000", "0.000", "123.457", "0.300", "0.333", "2.675", "-0.000", "100000000000000000000.000"];
        for (i, &v) in vals.iter().enumerate() {
            assert_eq!(fixed(v, 4), f4[i], "{v} .4f");
            assert_eq!(fixed(v, 5), f5[i], "{v} .5f");
            assert_eq!(fixed(v, 3), f3[i], "{v} .3f");
        }
        let g = [(1.0, "1"), (2.0, "2"), (4.0, "4"), (0.5, "0.5"), (1e-5, "1e-05"), (123456.0, "123456"), (1234567.0, "1.23457e+06"),
                 (0.0001, "0.0001"), (0.00001, "1e-05"), (1.5, "1.5"), (3.14159265, "3.14159"), (100000.0, "100000"), (1e16, "1e+16"), (-0.0, "-0"), (0.0, "0")];
        for (v, want) in g {
            assert_eq!(general(v), want, "{v} g");
        }
    }
}
