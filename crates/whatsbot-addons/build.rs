//! Embebe las fuentes Rust del crate para que `help update` funcione sin el
//! árbol de fuentes al lado, igual que `//go:embed *.go`.

use std::path::Path;

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let src = Path::new(&manifest).join("src");
    println!("cargo:rerun-if-changed=src");

    let mut names: Vec<String> = std::fs::read_dir(&src)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .filter(|name| {
                    name.ends_with(".rs") && name != "help.rs" && !name.ends_with("_test.rs")
                })
                .collect()
        })
        .unwrap_or_default();
    names.sort();

    let mut out = String::from("pub static SOURCES: &[(&str, &str)] = &[\n");
    for name in names {
        let full = src.join(&name);
        out.push_str(&format!(
            "    ({name:?}, include_str!({:?})),\n",
            full.to_string_lossy()
        ));
    }
    out.push_str("];\n");

    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR");
    std::fs::write(Path::new(&out_dir).join("help_sources.rs"), out)
        .expect("escribir help_sources.rs");
}
