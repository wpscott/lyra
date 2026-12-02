//! Style packages the plugin can offer.
//!
//! A package is a folder with a `style.json` and its images, shipped under the
//! plugin's data directory:
//!
//! ```text
//! plugins/lyric_obs/data/styles/<name>/style.json
//! data/obs-plugins/lyric_obs/styles/<name>/style.json    (legacy layout)
//! ```
//!
//! The directory is discovered from the module's own path, the same way the
//! locale files are, so a portable OBS install finds its styles without an
//! environment variable.

use std::path::{Path, PathBuf};

/// A package the properties list can offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Package {
    /// The folder name, which is what the setting stores.
    pub(crate) name: String,
    /// `style.json` inside that folder.
    pub(crate) manifest: PathBuf,
}

/// Where the plugin's own files live, nearest layout first.
pub(crate) fn directory() -> Option<PathBuf> {
    let module = crate::locale::module_path()?;
    let folder = module.parent()?;
    let modern = folder.join("data").join("styles");
    if modern.is_dir() {
        return Some(modern);
    }
    // The legacy layout keeps data under the OBS install's data directory,
    // which is the module's grandparent for `obs-plugins/64bit/<module>.dll`.
    let legacy = folder
        .parent()?
        .parent()?
        .join("data")
        .join("obs-plugins")
        .join("lyric_obs")
        .join("styles");
    legacy.is_dir().then_some(legacy)
}

/// Every package under `root`, sorted by folder name.
///
/// A folder without a `style.json` is skipped: an empty directory is not a
/// style, and offering it would give the user a setting that does nothing.
pub(crate) fn packages_in(root: &Path) -> Vec<Package> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut packages: Vec<Package> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let manifest = entry.path().join("style.json");
            if !manifest.is_file() {
                return None;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            Some(Package { name, manifest })
        })
        .collect();
    packages.sort_by(|a, b| a.name.cmp(&b.name));
    packages
}

/// The package a setting selects.
///
/// The list stores `0` for "None" and `1..` for the packages in order, so the
/// mapping is one-based and an out-of-range index means "None" rather than the
/// nearest package: a scene saved with a style that has since been deleted must
/// not silently adopt a different one.
pub(crate) fn package_at(packages: &[Package], index: i64) -> Option<&Package> {
    if index <= 0 {
        return None;
    }
    packages.get(index as usize - 1)
}
/// The packages this install can offer.
pub(crate) fn packages() -> Vec<Package> {
    directory()
        .map(|root| packages_in(&root))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/style-tests")
            .join(format!("obs-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn the_setting_is_one_based_and_none_is_zero() {
        let packages = vec![
            Package {
                name: "alpha".into(),
                manifest: PathBuf::from("alpha/style.json"),
            },
            Package {
                name: "beta".into(),
                manifest: PathBuf::from("beta/style.json"),
            },
        ];
        assert!(package_at(&packages, 0).is_none());
        assert_eq!(package_at(&packages, 1).unwrap().name, "alpha");
        assert_eq!(package_at(&packages, 2).unwrap().name, "beta");
        // A deleted package must not fall back to its neighbour.
        assert!(package_at(&packages, 3).is_none());
    }
    #[test]
    fn a_folder_without_a_manifest_is_not_a_style() {
        let root = temp_dir("discovery");
        std::fs::create_dir_all(root.join("empty")).unwrap();
        std::fs::create_dir_all(root.join("rose")).unwrap();
        std::fs::write(root.join("rose").join("style.json"), "{}").unwrap();
        let packages = packages_in(&root);
        assert_eq!(packages.len(), 1);
        assert_eq!(packages[0].name, "rose");
        assert!(
            packages[0].manifest.ends_with("rose/style.json")
                || packages[0].manifest.ends_with("rose\\style.json")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn packages_are_sorted_so_the_list_is_stable() {
        let root = temp_dir("sorted");
        for name in ["zeta", "alpha"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("style.json"), "{}").unwrap();
        }
        let names: Vec<String> = packages_in(&root).into_iter().map(|p| p.name).collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_root_is_empty_rather_than_panicking() {
        assert!(packages_in(Path::new("no-such-directory")).is_empty());
    }

    #[test]
    fn the_shipped_packages_parse() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../styles");
        let packages = packages_in(&root);
        assert!(!packages.is_empty(), "the repo ships sample styles");
        for package in packages {
            let style = lyr_style::Style::from_path(&package.manifest)
                .unwrap_or_else(|err| panic!("{}: {err}", package.name));
            assert!(!style.name.is_empty());
        }
    }
}
