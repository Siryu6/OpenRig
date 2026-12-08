//! A folder of LV2 bundles as the app keeps them: the data folder's `lv2`
//! (store installs, copies by hand) and the folder of the plugins shipped
//! with the app (`bundled`). The scan, the store, the bundled plugins and
//! backups read the same names and receipts from here.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::fs;
use std::path::Path;

use crate::persist::sync_dir;

/// The receipt the store writes in a bundle it installs (`store::install`)
pub const RECEIPT: &str = ".openrig.json";

/// A bundle's folder name given from outside (the store's index,
/// `bundled.json`): `<name>.lv2`, one path component, no hidden name
pub fn valid_bundle(bundle: &str) -> bool {
    bundle.ends_with(".lv2")
        && bundle.len() > 4
        && !bundle.starts_with('.')
        && bundle
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
}

/// The bundle folders of `dir` by name, sorted: `<name>.lv2`, not hidden
/// (the store's leftovers are). None when `dir` cannot be read.
pub fn bundles(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.ends_with(".lv2") && !name.starts_with('.'))
        .collect();
    found.sort();
    found
}

/// What a store receipt says of the bundle's origin
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Origin {
    pub package: String,
    pub version: String,
}

/// The origin of the bundle folder `bundle`, if the store installed it
/// (None: copied by hand, or its receipt is not readable)
pub fn origin(bundle: &Path) -> Option<Origin> {
    serde_json::from_slice(&fs::read(bundle.join(RECEIPT)).ok()?).ok()
}

/// Delete the bundle folder `bundle` of `dir`: out of the LV2 path at once
/// (renamed `.removed-…`, which the store's `install::clean` deletes if a
/// power cut stops this), then deleted
pub fn remove(dir: &Path, bundle: &str) -> Result<()> {
    if !valid_bundle(bundle) {
        bail!("Invalid bundle name: {bundle}");
    }
    let doomed = dir.join(format!(".removed-{}", uuid::Uuid::new_v4()));
    fs::rename(dir.join(bundle), &doomed).with_context(|| format!("Cannot remove {bundle}"))?;
    sync_dir(dir);
    fs::remove_dir_all(&doomed).with_context(|| format!("Cannot remove {bundle}"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn names() {
        assert!(valid_bundle("gx_sd1.lv2"));
        assert!(!valid_bundle(".lv2"));
        assert!(!valid_bundle("../x.lv2"));
        assert!(!valid_bundle("a/b.lv2"));
    }

    #[test]
    fn bundles_and_origins() {
        let dir = std::env::temp_dir().join(format!("pedalboard-lv2-dir-{}", uuid::Uuid::new_v4()));
        for name in ["b.lv2", "a.lv2", ".staging-a.lv2", "notes"] {
            fs::create_dir_all(dir.join(name)).unwrap();
        }
        fs::write(dir.join("c.lv2"), "a file").unwrap();
        fs::write(
            dir.join("a.lv2").join(RECEIPT),
            r#"{"package": "p", "version": "1.0", "license": "MIT"}"#,
        )
        .unwrap();
        assert_eq!(bundles(&dir), ["a.lv2", "b.lv2"]);
        assert_eq!(
            origin(&dir.join("a.lv2")),
            Some(Origin {
                package: "p".into(),
                version: "1.0".into()
            })
        );
        assert_eq!(origin(&dir.join("b.lv2")), None);
        assert!(bundles(&dir.join("none")).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
