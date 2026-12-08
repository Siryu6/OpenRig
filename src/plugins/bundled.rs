//! LV2 bundles shipped with the app: OpenRig's own effects (OR FX) on the
//! pedalboard OS, so a fresh board is playable at once and rigs that use
//! them work without the store.
//!
//! They sit beside the app's binary, in a folder with a `bundled.json`
//! listing them by package and version (written by `os/openrig-fx.sh`):
//! `lv2/` next to an app update (`/data/app/<version>/pedalboard`), or
//! `lib/pedalboard/lv2` of the system's prefix (`/usr/bin/pedalboard`).
//! A desktop install has no such folder: its plugins come from the store.
//!
//! The same bundle may also be in the data folder (installed by the store,
//! or copied by hand). The newest wins: lilv keeps the higher
//! `lv2:minorVersion` / `lv2:microVersion` of a plugin, and on a tie the
//! copy loaded first, which [`load_order`] picks by package version.
//!
//! A store copy no newer than the app's is then of no use, except to the
//! app that ran before an update, which may not ship it: it stays until
//! no update is on trial, then [`remove_superseded`] deletes it.

use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

use super::lv2_dir::{self, valid_bundle};
use crate::version::is_newer;

/// The list of a folder of bundled plugins
pub const MANIFEST: &str = "bundled.json";

/// A bundle shipped with the app
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundled {
    /// Folder name, `or-chorus.lv2`
    pub bundle: String,
    /// Package of the store catalog it comes from, `openrig-fx`
    pub package: String,
    pub version: String,
    pub path: PathBuf,
}

/// One package of `bundled.json`
#[derive(Deserialize)]
struct Package {
    package: String,
    version: String,
    bundles: Vec<String>,
}

/// The folder of the plugins shipped with the running app, if it has one
pub fn dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    dir_of(exe.parent()?)
}

/// The bundled plugins' folder of an app whose binary is in `bin`
fn dir_of(bin: &Path) -> Option<PathBuf> {
    [bin.join("lv2"), bin.join("../lib/pedalboard/lv2")]
        .into_iter()
        .find(|dir| dir.join(MANIFEST).is_file())
}

/// The plugins shipped with the running app (none on a desktop install)
pub fn installed() -> Vec<Bundled> {
    dir().map(|dir| list(&dir)).unwrap_or_default()
}

/// The bundles of the folder `dir` its manifest lists and that are there
pub fn list(dir: &Path) -> Vec<Bundled> {
    let file = dir.join(MANIFEST);
    let read =
        || -> anyhow::Result<Vec<Package>> { Ok(serde_json::from_slice(&fs::read(&file)?)?) };
    let packages = match read() {
        Ok(packages) => packages,
        Err(e) => {
            warn!(file = %file.display(), error = format_args!("{e:#}"), "Bundled plugins not readable");
            return Vec::new();
        }
    };
    packages
        .into_iter()
        .flat_map(|p| {
            let Package {
                package,
                version,
                bundles,
            } = p;
            bundles.into_iter().map(move |bundle| Bundled {
                path: dir.join(&bundle),
                bundle,
                package: package.clone(),
                version: version.clone(),
            })
        })
        .filter(|b| b.path.is_dir() && valid_bundle(&b.bundle))
        .collect()
}

/// The bundled plugins to load before the LV2 path (`.0`), so they win a
/// tie over a copy of the data folder `data`, and after it (`.1`): when
/// the data folder holds the same bundle copied by hand (the owner's
/// choice) or installed by the store from a newer version of its package
pub fn load_order<'a>(
    bundled: &'a [Bundled],
    data: Option<&Path>,
) -> (Vec<&'a Bundled>, Vec<&'a Bundled>) {
    bundled.iter().partition(|b| {
        let Some(copy) = data.map(|d| d.join(&b.bundle)).filter(|c| c.is_dir()) else {
            return true;
        };
        superseded(b, &copy)
    })
}

/// True if `copy` is a store install of the same package as `bundled`, no
/// newer: the bundled one loads instead
fn superseded(bundled: &Bundled, copy: &Path) -> bool {
    lv2_dir::origin(copy)
        .is_some_and(|o| o.package == bundled.package && !is_newer(&o.version, &bundled.version))
}

/// Delete the store copies of the data folder `data` that the bundled
/// plugins supersede (copies by hand and newer ones stay). Only once no
/// update is on trial: an app rolled back to may not ship them.
/// Returns the bundles deleted.
pub fn remove_superseded(bundled: &[Bundled], data: &Path) -> Vec<String> {
    bundled
        .iter()
        .filter(|b| superseded(b, &data.join(&b.bundle)))
        .filter_map(|b| match lv2_dir::remove(data, &b.bundle) {
            Ok(()) => {
                info!(bundle = %b.bundle, version = %b.version, "Store copy of a built-in plugin removed");
                Some(b.bundle.clone())
            }
            Err(e) => {
                warn!(bundle = %b.bundle, error = format_args!("{e:#}"), "Store copy of a built-in plugin not removed");
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn temp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pedalboard-bundled-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn bundled(dir: &Path) -> Vec<Bundled> {
        for name in ["or-chorus.lv2", "or-echo.lv2"] {
            fs::create_dir_all(dir.join(name)).unwrap();
        }
        fs::write(
            dir.join(MANIFEST),
            r#"[{"package": "openrig-fx", "version": "0.3.0",
                 "bundles": ["or-chorus.lv2", "or-echo.lv2", "or-gone.lv2", "../x.lv2"]}]"#,
        )
        .unwrap();
        list(dir)
    }

    fn store_copy(data: &Path, bundle: &str, receipt: Option<&str>) {
        let dir = data.join(bundle);
        fs::create_dir_all(&dir).unwrap();
        if let Some(receipt) = receipt {
            fs::write(dir.join(lv2_dir::RECEIPT), receipt).unwrap();
        }
    }

    fn names<'a>(bundles: &[&'a Bundled]) -> Vec<&'a str> {
        bundles.iter().map(|b| b.bundle.as_str()).collect()
    }

    #[test]
    fn manifest_lists_the_bundles_present() {
        let dir = temp();
        let found = bundled(&dir);
        assert_eq!(
            found.iter().map(|b| b.bundle.as_str()).collect::<Vec<_>>(),
            ["or-chorus.lv2", "or-echo.lv2"]
        );
        assert_eq!(found[0].package, "openrig-fx");
        assert_eq!(found[0].version, "0.3.0");
        assert_eq!(found[0].path, dir.join("or-chorus.lv2"));
        assert!(list(&dir.join("nothing")).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn app_folder_beside_the_binary_or_in_its_prefix() {
        let root = temp();
        let update = root.join("data/app/0.28.0");
        fs::create_dir_all(update.join("lv2")).unwrap();
        fs::write(update.join("lv2").join(MANIFEST), "[]").unwrap();
        assert_eq!(dir_of(&update), Some(update.join("lv2")));
        let system = root.join("usr/bin");
        fs::create_dir_all(&system).unwrap();
        assert_eq!(dir_of(&system), None);
        let lib = root.join("usr/lib/pedalboard/lv2");
        fs::create_dir_all(&lib).unwrap();
        fs::write(lib.join(MANIFEST), "[]").unwrap();
        assert_eq!(dir_of(&system), Some(system.join("../lib/pedalboard/lv2")));
        fs::remove_dir_all(root).unwrap();
    }

    /// The bundled copy wins a tie unless the data folder's copy is newer
    /// or was put there by hand
    #[test]
    fn newest_copy_loads_first() {
        let dir = temp();
        let data = temp();
        let found = bundled(&dir);

        let (first, last) = load_order(&found, Some(&data));
        assert_eq!(names(&first), ["or-chorus.lv2", "or-echo.lv2"]);
        assert!(last.is_empty());

        let receipt = |v: &str| format!(r#"{{"package": "openrig-fx", "version": "{v}"}}"#);
        for (version, store_first) in [("0.2.0", false), ("0.3.0", false), ("0.4.0", true)] {
            store_copy(&data, "or-chorus.lv2", Some(&receipt(version)));
            let (first, last) = load_order(&found, Some(&data));
            let expected = if store_first {
                (vec!["or-echo.lv2"], vec!["or-chorus.lv2"])
            } else {
                (vec!["or-chorus.lv2", "or-echo.lv2"], vec![])
            };
            assert_eq!(
                (names(&first), names(&last)),
                expected,
                "store copy {version}"
            );
        }

        store_copy(&data, "or-echo.lv2", None);
        let (_, last) = load_order(&found, Some(&data));
        assert!(names(&last).contains(&"or-echo.lv2"));

        let (first, _) = load_order(&found, None);
        assert_eq!(first.len(), 2);
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(data).unwrap();
    }

    /// Store copies no newer than the bundled ones go; newer ones, copies
    /// by hand and other packages stay
    #[test]
    fn superseded_store_copies_are_removed() {
        let dir = temp();
        let data = temp();
        let found = bundled(&dir);
        let receipt = |p: &str, v: &str| format!(r#"{{"package": "{p}", "version": "{v}"}}"#);
        store_copy(
            &data,
            "or-chorus.lv2",
            Some(&receipt("openrig-fx", "0.2.0")),
        );
        store_copy(&data, "or-echo.lv2", Some(&receipt("openrig-fx", "0.3.0")));
        assert_eq!(
            remove_superseded(&found, &data),
            ["or-chorus.lv2", "or-echo.lv2"]
        );
        assert!(lv2_dir::bundles(&data).is_empty());

        store_copy(
            &data,
            "or-chorus.lv2",
            Some(&receipt("openrig-fx", "0.4.0")),
        );
        store_copy(&data, "or-echo.lv2", None);
        store_copy(&data, "or-gone.lv2", Some(&receipt("openrig-fx", "0.1.0")));
        assert!(remove_superseded(&found, &data).is_empty());
        store_copy(&data, "or-chorus.lv2", Some(&receipt("other", "0.1.0")));
        assert!(remove_superseded(&found, &data).is_empty());
        assert_eq!(lv2_dir::bundles(&data).len(), 3);
        assert!(remove_superseded(&found, &data.join("none")).is_empty());
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(data).unwrap();
    }
}
