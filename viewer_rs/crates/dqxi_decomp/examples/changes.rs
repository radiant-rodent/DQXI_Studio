//! Development only: what a mod changes, as assembly and as C. `changes <project>`; the decompiler is this program too.
use dqxi_decomp::project::{Project, Shared, Which};
use dqxi_formats::mod_diff::{program, texts};
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a[0] == "--decompiler" {
        std::process::exit(dqxi_decomp::worker::main());
    }
    let root = std::path::PathBuf::from(&a[0]);
    let p = Project::new(&root, Shared::load(&root), || {
        let mut c = std::process::Command::new(std::env::current_exe().unwrap());
        c.arg("--decompiler");
        c
    });
    for d in program(&root).unwrap() {
        println!("==== {} {:08X?} -{} +{}", d.name, d.place, d.gone, d.new);
        print!("{}", if d.new < 20 { d.text(&d.rows(3)) } else { String::new() });
        let Some((at, _)) = d.place.filter(|_| d.function) else { continue };
        let was = if d.added { "".into() } else { p.wait(Which::Before, at).unwrap() };
        match p.wait(Which::Now, at) {
            Ok(now) => {
                let c = texts(&d.name, &was, &now);
                println!("---- C -{} +{}", c.gone, c.new);
                print!("{}", c.text(&c.rows(2)).lines().take(60).map(|l| format!("{l}\n")).collect::<String>());
            }
            Err(e) => println!("---- no C: {e}"),
        }
    }
}
