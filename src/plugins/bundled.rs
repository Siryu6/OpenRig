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

use serde::Deserialize;
use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use tracing::warn;

/// The list of a folder of bundled plugins
pub const MANIFEST: &str = "bundled.json";
/// The receipt the store writes in a bundle it installs (`store::install`)
pub const STORE_RECEIPT: &str = ".openrig.json";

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

/// What a store receipt says of the bundle's origin
#[derive(Deserialize)]
struct Origin {
    package: String,
    version: String,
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
        let origin = fs::read(copy.join(STORE_RECEIPT))
            .ok()
            .and_then(|data| serde_json::from_slice::<Origin>(&data).ok());
        match origin {
            Some(o) => o.package == b.package && !is_newer(&o.version, &b.version),
            None => false,
        }
    })
}

/// A bundle's folder name: `<name>.lv2`, no path, no hidden name
pub fn valid_bundle(bundle: &str) -> bool {
    bundle.ends_with(".lv2")
        && bundle.len() > 4
        && !bundle.starts_with('.')
        && bundle
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
}

/// True if version `a` is newer than `b`: dotted numbers compared one by
/// one (`0.10.0` > `0.9.1`, `4.5` = `4.5.0`), a `v` prefix and anything
/// after `-` or `+` ignored. A version that is not numbers is never newer.
pub fn is_newer(a: &str, b: &str) -> bool {
    match (numbers(a), numbers(b)) {
        (Some(a), Some(b)) => compare(&a, &b) == Ordering::Greater,
        _ => false,
    }
}

fn numbers(version: &str) -> Option<Vec<u64>> {
    let version = version.trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    let core = version.split(['-', '+']).next()?;
    core.split('.').map(|n| n.parse().ok()).collect()
}

fn compare(a: &[u64], b: &[u64]) -> Ordering {
    let len = a.len().max(b.len());
    let at = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
    (0..len)
        .map(|i| at(a, i).cmp(&at(b, i)))
        .find(|o| o.is_ne())
        .unwrap_or(Ordering::Equal)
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
            fs::write(dir.join(STORE_RECEIPT), receipt).unwrap();
        }
    }

    fn names<'a>(bundles: &[&'a Bundled]) -> Vec<&'a str> {
        bundles.iter().map(|b| b.bundle.as_str()).collect()
    }

    #[test]
    fn versions() {
        assert!(is_newer("0.4.0", "0.3.0"));
        assert!(is_newer("0.10.0", "0.9.1"));
        assert!(is_newer("v1.0", "0.99.99"));
        assert!(is_newer("4.5.1", "4.5"));
        assert!(!is_newer("4.5", "4.5.0"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.2.0", "0.3.0"));
        assert!(!is_newer("1.0.0-rc.1", "1.0.0"));
        assert!(!is_newer("latest", "0.3.0"));
        assert!(!is_newer("0.3.0", "latest"));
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
}
