//! Development only: the lines of "Show changes", all of them. `diff_lines <project>`
use dqxi_formats::mod_diff::{Mark, program};
fn main() {
    for d in program(std::path::Path::new(&std::env::args().nth(1).unwrap())).unwrap() {
        println!("==== {}", d.name);
        for l in d.lines {
            println!("{}{} {}", match l.mark { Mark::Same => ' ', Mark::Gone => '-', Mark::New => '+' }, l.at, l.text);
        }
    }
}
