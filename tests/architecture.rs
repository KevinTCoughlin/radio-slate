#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a source file that cannot be read should fail the test"
)]

//! The layer rule in `docs/architecture.md`: rules never import the code that
//! runs processes, touches files or draws. The compiler does not check this
//! between modules of one crate, so this test does.

use std::{
    fs,
    path::{Path, PathBuf},
};

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    files
}

/// Lines in `layer` that name one of the `forbidden` modules of this crate,
/// by path or inside a `use crate::{…}` group.
fn violations(layer: &str, forbidden: &[&str]) -> Vec<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join(layer);
    let files = rust_files(&dir);
    assert!(!files.is_empty(), "no source files in {}", dir.display());
    let mut found = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        let mut in_group = false;
        for (index, line) in text.lines().enumerate() {
            let code = line.trim_start();
            if code.starts_with("//") {
                continue;
            }
            in_group |= code.starts_with("use crate::{");
            let named = forbidden.iter().any(|module| {
                code.contains(&format!("crate::{module}"))
                    || (in_group
                        && code
                            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                            .any(|word| word == *module))
            });
            if named {
                found.push(format!("{}:{}: {code}", file.display(), index + 1));
            }
            if code.ends_with(';') {
                in_group = false;
            }
        }
    }
    found
}

#[test]
fn layers_only_depend_inwards() {
    let outer = ["infrastructure", "config", "ui"];
    let mut found = violations("domain", &outer);
    found.extend(violations("domain", &["application"]));
    found.extend(violations("application", &outer));
    found.extend(violations("infrastructure", &["ui"]));
    assert!(
        found.is_empty(),
        "see docs/architecture.md:\n{}",
        found.join("\n")
    );
}
