//! Which variable of one text is which of another: names stay with a variable when the decompiler numbers it
//! differently, or when a mod changed the function.

use std::collections::{HashMap, HashSet};

use crate::token::{Kind, split};

/// Variables a text declares, parameters included.
pub fn variables(text: &str) -> HashSet<String> {
    let t = split(text);
    let mut out = HashSet::new();
    let Some(open) = t.iter().position(|t| t.text == "{") else { return out };
    // parameters: the word before a comma or the last bracket
    for i in 1..open {
        if matches!(t[i].text.as_str(), "," | ")") && t[i - 1].kind == Kind::Word && i > 1 && t[i - 2].text != "(" {
            out.insert(t[i - 1].text.clone());
        }
    }
    let mut i = open + 1;
    // "type *name [n];" until something else comes
    while let Some(n) = t[i.min(t.len())..].iter().position(|t| t.text == ";") {
        let d = &t[i..i + n];
        let words = d.iter().take_while(|t| t.kind == Kind::Word).count();
        let stars = d[words..].iter().take_while(|t| t.text == "*").count();
        let name = if stars > 0 { d.get(words + stars) } else { d.get(words.wrapping_sub(1)).filter(|_| words > 1) };
        let rest = words + stars + usize::from(stars > 0);
        let array = d.get(rest).is_none_or(|t| t.text == "[");
        match name {
            Some(v) if words > 0 && v.kind == Kind::Word && array && d[0].text != "return" && d[0].text != "goto" => _ = out.insert(v.text.clone()),
            _ => break,
        }
        i += n + 1;
    }
    out
}

/// Lines without what differs between versions of the decompiler, and the variables of each line in order.
fn lines(text: &str, vars: &HashSet<String>) -> Vec<(String, Vec<String>)> {
    let mut code = String::with_capacity(text.len());
    for t in split(text) {
        code += &t.gap;
        if t.kind != Kind::Comment {
            code += &t.text;
        }
    }
    code.lines()
        .map(|l| {
            let mut used = Vec::new();
            let mut s = String::new();
            for t in split(l) {
                if t.kind == Kind::Word && vars.contains(&t.text) {
                    used.push(t.text);
                    s.push('$');
                } else if let Some(at) = (t.kind == Kind::Word && t.text.len() >= 11).then(|| t.text.get(t.text.len() - 8..)).flatten().filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit())) {
                    s += "@";
                    s += &at.to_ascii_lowercase();
                } else {
                    s += &t.text;
                }
                s.push(' ');
            }
            (s, used)
        })
        .filter(|(s, _)| !s.is_empty())
        .collect()
}

/// "int $ ;": those lines are all alike.
fn declares(line: &str) -> bool {
    !line.contains(['=', '(']) && line.matches('$').count() == 1 && line.starts_with(|c: char| c.is_ascii_alphabetic()) && !line.starts_with("return")
}

/// `local_1c` and `uStack_1c` are the same place.
fn stack_place(v: &str) -> Option<&str> {
    v.strip_prefix("local_").or_else(|| v.split_once("Stack_").map(|p| p.1))
}

/// Variable of `new` -> the same one of `old`. Only those that are certain.
pub fn same(old: &str, new: &str) -> HashMap<String, String> {
    let (a, b) = (variables(old), variables(new));
    let (x, y) = (lines(old, &a), lines(new, &b));
    let texts = |l: &[(String, Vec<String>)]| l.iter().map(|l| l.0.clone()).collect::<Vec<_>>();
    let (p, q) = (texts(&x), texts(&y));
    fn refs(v: &[String]) -> Vec<&str> {
        v.iter().map(String::as_str).collect()
    }
    // how often two stand for each other, and whether one of the lines names something that both texts have
    let mut votes: HashMap<(&str, &str), (u32, bool)> = HashMap::new();
    let mut declared: HashSet<(&str, &str)> = HashSet::new();
    let (mut of_old, mut of_new): (HashMap<&str, u32>, HashMap<&str, u32>) = Default::default();
    for (i, j) in dqxi_formats::mod_diff::common(&refs(&p), &refs(&q)) {
        if declares(&p[i]) {
            declared.extend(x[i].1.iter().zip(&y[j].1).map(|(u, v)| (v.as_str(), u.as_str())));
            continue;
        }
        for (u, v) in x[i].1.iter().zip(&y[j].1) {
            let e = votes.entry((v, u)).or_default();
            *e = (e.0 + 1, e.1 || p[i].contains('@'));
            *of_old.entry(u).or_default() += 1;
            *of_new.entry(v).or_default() += 1;
        }
    }
    let mut out = HashMap::new();
    for ((v, u), (n, named)) in votes {
        let place = |v| stack_place(v).filter(|p| !p.is_empty());
        let fits = match (place(v), place(u)) {
            (Some(p), Some(q)) => p == q,
            (None, None) => true,
            _ => false,
        };
        // once by chance says nothing, and it has to be the same one nearly always
        if fits && (n >= 2 || named || declared.contains(&(v, u))) && n * 5 >= of_old[u] * 4 && n * 5 >= of_new[v] * 4 {
            out.insert(v.to_string(), u.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "\nint FUN_00100000(int param_1)\n\n{\n  int iVar1;\n  uint uVar2;\n  undefined4 local_1c;\n  code *pcVar3;\n  \n  iVar1 = FUN_0010ABCD(param_1);\n  uVar2 = iVar1 + 4;\n  local_1c = uVar2;\n  FUN_00100100(&local_1c);\n  return uVar2;\n}\n";

    #[test]
    fn finds_declared_variables() {
        let mut v: Vec<_> = variables(OLD).into_iter().collect();
        v.sort();
        assert_eq!(v, ["iVar1", "local_1c", "param_1", "pcVar3", "uVar2"]);
    }

    #[test]
    fn a_new_number_keeps_the_variable() {
        let new = OLD.replace("uVar2", "uVar7").replace("iVar1", "uVar2").replace("0010ABCD", "0010abcd").replace("local_1c", "uStack_1c").replace("  return", "  FUN_00100200(uVar7,uVar2);\n  return");
        let m = same(OLD, &new);
        let of = |v: &str| m.get(v).map(String::as_str);
        assert_eq!((of("uVar7"), of("uVar2"), of("uStack_1c"), of("param_1")), (Some("uVar2"), Some("iVar1"), Some("local_1c"), Some("param_1")));
    }
}
