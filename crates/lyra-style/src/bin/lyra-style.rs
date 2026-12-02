//! `lyra-style`: check a style package before sharing it.
//!
//! ```text
//! lyra-style check styles/rose-garden
//! lyra-style list styles
//! ```
//!
//! Exit codes: `0` clean, `1` warnings only, `2` errors. A warning is something
//! that renders but is probably a mistake; an error is something that will not
//! look the way the author meant.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lyra_style::{Severity, Style};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        usage();
        return ExitCode::from(2);
    };
    match (command, args.get(1)) {
        ("check", Some(path)) => check(Path::new(path)),
        ("list", Some(path)) => list(Path::new(path)),
        ("list", None) => list(Path::new(".")),
        ("--help" | "-h" | "help", _) => {
            usage();
            ExitCode::SUCCESS
        }
        (other, _) => {
            eprintln!("error: unknown command {other:?}");
            usage();
            ExitCode::from(2)
        }
    }
}

fn usage() {
    println!("usage:");
    println!("  lyra-style check <package-or-style.json>   validate a package");
    println!("  lyra-style list [directory]                list packages in a directory");
}

/// Validate one package. The path may be the folder or the `style.json` itself.
fn check(path: &Path) -> ExitCode {
    let manifest: PathBuf = if path.is_dir() {
        path.join("style.json")
    } else {
        path.to_path_buf()
    };
    let directory = manifest
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    println!("checking {}", manifest.display());

    let style = match Style::from_path(&manifest) {
        Ok(style) => style,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };
    println!(
        "  {} — {} decoration(s), {} image file(s), {} effect(s) drawn",
        style.name,
        style.decorations.len(),
        style.image_files().len(),
        [
            style.emphasis.is_some(),
            style.interlude.is_some(),
            style.emit.is_some(),
            style.text.outline.is_some(),
            style.to_theme(56.0).gradient.is_some(),
        ]
        .iter()
        .filter(|drawn| **drawn)
        .count()
    );

    let mut errors = 0;
    let mut warnings = 0;
    for issue in style.check(&directory) {
        match issue.severity {
            Severity::Error => errors += 1,
            Severity::Warning => warnings += 1,
        }
        println!("  {issue}");
    }
    // Parse-time warnings are the "not drawn yet" list, which is worth showing in
    // a validator: an author should know a field is ignored before shipping it.
    for warning in &style.warnings {
        warnings += 1;
        println!("  warning: {warning}");
    }

    if errors > 0 {
        println!("{errors} error(s), {warnings} warning(s)");
        ExitCode::from(2)
    } else if warnings > 0 {
        println!("ok with {warnings} warning(s)");
        ExitCode::from(1)
    } else {
        println!("ok");
        ExitCode::SUCCESS
    }
}

/// List the packages a directory holds, with their names and image counts.
fn list(root: &Path) -> ExitCode {
    let Ok(entries) = std::fs::read_dir(root) else {
        eprintln!("error: cannot read {}", root.display());
        return ExitCode::from(2);
    };
    let mut found = 0;
    let mut packages: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && path.join("style.json").is_file())
        .collect();
    packages.sort();
    for package in packages {
        match Style::from_path(package.join("style.json")) {
            Ok(style) => {
                found += 1;
                println!(
                    "{:<16} {:<24} {} image(s)",
                    package
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    style.name,
                    style.image_files().len()
                );
            }
            Err(err) => {
                found += 1;
                println!(
                    "{:<16} <unreadable: {err}>",
                    package
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                );
            }
        }
    }
    println!("{found} package(s) in {}", root.display());
    ExitCode::SUCCESS
}
