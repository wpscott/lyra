//! Links against libobs when an import library is available.
//!
//! `scripts/make-obs-lib.ps1` generates `target/obs-sdk/obs.lib` from the
//! installed OBS, which keeps the plugin matched to the runtime that will load
//! it. Without it the crate builds as an empty library so the rest of the
//! workspace still compiles on a machine without OBS.

use std::path::Path;

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let workspace = Path::new(&manifest).join("../..");
    let candidates = [
        workspace.join("target/obs-sdk/obs.lib"),
        Path::new("C:/Program Files/obs-studio/lib/obs.lib").to_path_buf(),
    ];

    // Printed before the early return: without it cargo keeps the cached "no
    // library" answer, and generating obs.lib afterwards changes nothing until
    // the crate is cleaned.
    for candidate in &candidates {
        println!("cargo:rerun-if-changed={}", candidate.display());
    }

    let Some(lib) = candidates.iter().find(|p| p.exists()) else {
        println!("cargo:warning=obs.lib not found, building lyra-obs as a stub");
        return;
    };

    println!(
        "cargo:rustc-link-search=native={}",
        lib.parent().unwrap().display()
    );
    println!("cargo:rustc-link-lib=obs");
    println!("cargo:rustc-cfg=has_obs");
}
