//! Bakes source provenance into the native addon without requiring a checkout.

use std::path::{Path, PathBuf};
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).current_dir(root).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn repository_root() -> Option<PathBuf> {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .ancestors()
        .find(|dir| dir.join("Cargo.toml").is_file() && dir.join("projects").is_dir())
        .map(Path::to_path_buf)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let Some(root) = repository_root() else {
        println!("cargo:rustc-env=OPEN2D_SOURCE_REV=unknown");
        println!("cargo:rustc-env=OPEN2D_SOURCE_DIRTY=false");
        return;
    };
    let revision = git(&root, &["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
    let dirty = git(&root, &["status", "--porcelain"]).is_some_and(|status| !status.is_empty());
    println!("cargo:rustc-env=OPEN2D_SOURCE_REV={revision}");
    println!("cargo:rustc-env=OPEN2D_SOURCE_DIRTY={dirty}");
}
