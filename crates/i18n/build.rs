//! Turns `lang/*.po` into sorted tables, compiled into the program: nothing to read at startup.

use std::fmt::Write;

include!("src/po.rs");

fn main() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lang");
    println!("cargo::rerun-if-changed={}", dir.display());
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "po")).collect();
    files.sort();
    let mut out = String::from("pub static BUILT_IN: &[BuiltIn] = &[\n");
    for f in files {
        println!("cargo::rerun-if-changed={}", f.display());
        let mut po = parse(&std::fs::read_to_string(&f).unwrap());
        for e in &po.errors {
            println!("cargo::warning={}: {e}", f.display());
        }
        po.texts.sort();
        let code = f.file_stem().unwrap().to_string_lossy();
        writeln!(out, "BuiltIn {{ code: {code:?}, plural: {:?}, texts: &[", po.plural).unwrap();
        for (k, v) in po.texts {
            writeln!(out, "({k:?}, &{v:?}),").unwrap();
        }
        out += "] },\n";
    }
    out += "];\n";
    std::fs::write(std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("built_in.rs"), out).unwrap();
}
