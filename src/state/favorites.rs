//! Favorite blocks of the Add effect page: the effects starred there, kept
//! for the pedalboard (not in presets). An effect is known by its URI: the
//! LV2 URI of a plugin (OpenRig FX included) or the URI of a built-in
//! block. A favorite whose plugin is not installed stays in the file, so it
//! comes back with the plugin, and is not shown meanwhile.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;
use tracing::warn;

pub const FILE: &str = "favorite-blocks.json";

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Favorites {
    /// URIs of the favorite effects
    #[serde(default)]
    blocks: BTreeSet<String>,
}

impl Favorites {
    /// The saved favorites; none if the file is missing or unreadable
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(FILE);
        crate::persist::load_json(&path)
            .unwrap_or_else(|e| {
                warn!(
                    path = %path.display(),
                    error = format_args!("{e:#}"),
                    "Favorite effects unreadable; starting with none"
                );
                None
            })
            .unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        crate::persist::save_json(&data_dir.join(FILE), self)
    }

    pub fn contains(&self, uri: &str) -> bool {
        self.blocks.contains(uri)
    }

    /// Star or unstar `uri`; true when it is now a favorite
    pub fn toggle(&mut self, uri: &str) -> bool {
        if self.blocks.remove(uri) {
            false
        } else {
            self.blocks.insert(uri.to_string());
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_toggle_and_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("pedalboard-fav-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        // Nothing saved yet
        let mut favorites = Favorites::load(&dir);
        assert!(!favorites.contains("urn:a"));

        assert!(favorites.toggle("urn:a"));
        assert!(favorites.toggle("urn:b"));
        assert!(!favorites.toggle("urn:b"));
        favorites.save(&dir).unwrap();

        let loaded = Favorites::load(&dir);
        assert_eq!(loaded, favorites);
        assert!(loaded.contains("urn:a"));
        assert!(!loaded.contains("urn:b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_file_means_no_favorites() {
        let dir = std::env::temp_dir().join(format!("pedalboard-fav-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), "not json").unwrap();
        assert_eq!(Favorites::load(&dir), Favorites::default());
        // Unknown fields from a later version do not lose the list
        std::fs::write(
            dir.join(FILE),
            r#"{"blocks": ["urn:a"], "order": ["urn:a"]}"#,
        )
        .unwrap();
        assert!(Favorites::load(&dir).contains("urn:a"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
