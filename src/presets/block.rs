//! Settings of one block type saved by the user under a name ("block
//! presets"), next to the factory ones a plugin's bundle ships. Kept per
//! plugin URI (built-in blocks have one too), one JSON file per plugin in
//! `block-presets/`, values by port symbol so they survive plugin updates.
//!
//! Our own JSON rather than LV2 preset bundles in `~/.lv2`: built-in blocks
//! are not LV2 plugins, model files are kept relative to the models folder
//! like in presets, the data directory is what backups hold, and renaming
//! or deleting one is a single atomic write.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tracing::warn;

/// Directory of the data directory holding them
pub const DIR: &str = "block-presets";
/// Longest name, in characters
pub const MAX_NAME: usize = 48;

/// One saved setting of a block
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BlockPreset {
    pub name: String,
    /// Control values by port symbol
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, f32>,
    /// Model of a built-in block (NAM, IR), relative to the models folder
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Files of an LV2 plugin's file parameters, by parameter URI
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, String>,
    /// What the LV2 plugin keeps besides its controls (the state
    /// extension), as in a preset's `chain.states`: Turtle, files under
    /// `/openrig-data/`. None: the plugin keeps nothing, or the setting
    /// was saved before states were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// The file of one plugin
#[derive(Debug, Default, Serialize, Deserialize)]
struct PluginFile {
    uri: String,
    #[serde(default)]
    presets: Vec<BlockPreset>,
}

/// Every plugin's saved settings, by URI, sorted by name
#[derive(Debug, Default)]
pub struct BlockPresets {
    dir: PathBuf,
    by_uri: BTreeMap<String, Vec<BlockPreset>>,
    /// Files read for a URI under another name (copied by hand, renamed):
    /// their settings are in `by_uri`, so the file of that URI holds them
    /// all at its next change and they go
    strays: BTreeMap<String, Vec<PathBuf>>,
    /// Files that could not be read: moved aside, never overwritten
    unreadable: Vec<PathBuf>,
}

/// The name, trimmed, if it can be used
pub fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        bail!("Give the setting a name");
    }
    if name.chars().count() > MAX_NAME {
        bail!("Names are at most {MAX_NAME} characters long");
    }
    Ok(name.to_string())
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn sort(presets: &mut [BlockPreset]) {
    presets.sort_by_key(|p| p.name.to_lowercase());
}

/// `name`, or "name 2", "name 3"… if a setting of `presets` has it
fn free_name(presets: &[BlockPreset], name: &str) -> String {
    let taken = |name: &str| presets.iter().any(|p| same_name(&p.name, name));
    if !taken(name) {
        return name.to_string();
    }
    (2..)
        .map(|n| format!("{name} {n}"))
        .find(|name| !taken(name))
        .unwrap_or_default()
}

/// File name of a plugin's settings: readable, and unique by a hash of
/// the whole URI (stable across builds, unlike std's hasher)
pub fn file_name(uri: &str) -> String {
    let readable: String = uri
        .rsplit(['/', '#', ':'])
        .find(|part| !part.is_empty())
        .unwrap_or("plugin")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(40)
        .collect();
    // FNV-1a, 64 bits
    let hash = uri.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{readable}-{hash:016x}.json")
}

impl BlockPresets {
    /// Every file of `<data_dir>/block-presets`; unreadable ones are left
    /// out (and left on disk). Several files of one plugin are merged, its
    /// own file first; a name met again gets a number rather than be lost.
    pub fn load(data_dir: &Path) -> Self {
        let mut presets = Self {
            dir: data_dir.join(DIR),
            ..Self::default()
        };
        let mut paths: Vec<PathBuf> = match std::fs::read_dir(&presets.dir) {
            Ok(entries) => entries
                .flatten()
                .map(|e| e.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
                .collect(),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    warn!(dir = %presets.dir.display(), error = %e, "Block settings unreadable");
                }
                return presets;
            }
        };
        paths.sort();
        let mut files = Vec::new();
        for path in paths {
            match crate::persist::load_json::<PluginFile>(&path) {
                Ok(Some(file)) if !file.uri.is_empty() => {
                    let own = path.file_name() == Some(file_name(&file.uri).as_ref());
                    files.push((!own, path, file));
                }
                Ok(_) => {}
                Err(e) => {
                    warn!(
                        path = %path.display(),
                        error = format_args!("{e:#}"),
                        "Block settings unreadable; left out"
                    );
                    presets.unreadable.push(path);
                }
            }
        }
        // A plugin's own file first, then the others by name
        files.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        for (stray, path, file) in files {
            if stray {
                presets
                    .strays
                    .entry(file.uri.clone())
                    .or_default()
                    .push(path);
            }
            let list = presets.by_uri.entry(file.uri).or_default();
            for mut preset in file.presets {
                preset.name = free_name(list, &preset.name);
                list.push(preset);
            }
            sort(list);
        }
        presets
    }

    /// The settings saved for `uri`, sorted by name
    pub fn list(&self, uri: &str) -> &[BlockPreset] {
        self.by_uri.get(uri).map_or(&[], Vec::as_slice)
    }

    /// The setting of `uri` named `name` (any case)
    pub fn get(&self, uri: &str, name: &str) -> Option<&BlockPreset> {
        self.list(uri).iter().find(|p| same_name(&p.name, name))
    }

    /// Save `preset` for `uri`, replacing the one of the same name
    pub fn save(&mut self, uri: &str, mut preset: BlockPreset) -> Result<()> {
        preset.name = clean_name(&preset.name)?;
        // JSON has no NaN: one would make the whole file unreadable
        preset.values.retain(|_, v| v.is_finite());
        let mut presets = self.list(uri).to_vec();
        presets.retain(|p| !same_name(&p.name, &preset.name));
        presets.push(preset);
        self.commit(uri, presets)
    }

    /// Rename a setting of `uri`; another one cannot have the new name
    pub fn rename(&mut self, uri: &str, from: &str, to: &str) -> Result<()> {
        let to = clean_name(to)?;
        let mut presets = self.list(uri).to_vec();
        if presets
            .iter()
            .any(|p| same_name(&p.name, &to) && !same_name(&p.name, from))
        {
            bail!("A setting is already named {to}");
        }
        let preset = presets
            .iter_mut()
            .find(|p| same_name(&p.name, from))
            .ok_or_else(|| anyhow!("Setting {from} not found"))?;
        preset.name = to;
        self.commit(uri, presets)
    }

    /// Delete a setting of `uri`
    pub fn delete(&mut self, uri: &str, name: &str) -> Result<()> {
        let mut presets = self.list(uri).to_vec();
        let before = presets.len();
        presets.retain(|p| !same_name(&p.name, name));
        if presets.len() == before {
            bail!("Setting {name} not found");
        }
        self.commit(uri, presets)
    }

    /// Write the settings of `uri` (the file goes with the last one), then
    /// keep them: memory only changes once the disk has
    fn commit(&mut self, uri: &str, mut presets: Vec<BlockPreset>) -> Result<()> {
        sort(&mut presets);
        let path = self.dir.join(file_name(uri));
        if let Some(i) = self.unreadable.iter().position(|p| *p == path) {
            // Kept for a look by hand rather than replaced
            let aside = path.with_extension("json.bad");
            std::fs::rename(&path, &aside)
                .map_err(|e| anyhow!("Cannot move {} aside: {e}", path.display()))?;
            warn!(path = %aside.display(), "Unreadable block settings moved aside");
            self.unreadable.swap_remove(i);
        }
        if presets.is_empty() {
            match std::fs::remove_file(&path) {
                Ok(()) => crate::persist::sync_dir(&self.dir),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(anyhow!("Cannot delete {}: {e}", path.display())),
            }
            self.by_uri.remove(uri);
        } else {
            let file = PluginFile {
                uri: uri.to_string(),
                presets,
            };
            crate::persist::save_json(&path, &file)?;
            self.by_uri.insert(file.uri, file.presets);
        }
        for stray in self.strays.remove(uri).unwrap_or_default() {
            if let Err(e) = std::fs::remove_file(&stray) {
                warn!(path = %stray.display(), error = %e, "Old block settings file left");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AMP: &str = "urn:pedalboard:nam";
    const FX: &str = "http://example.org/plugins/fx#delay";

    fn temp() -> PathBuf {
        std::env::temp_dir().join(format!("pedalboard-block-{}", uuid::Uuid::new_v4()))
    }

    fn preset(name: &str, gain: f32) -> BlockPreset {
        BlockPreset {
            name: name.to_string(),
            values: [("gain".to_string(), gain)].into(),
            ..Default::default()
        }
    }

    #[test]
    fn saved_settings_survive_a_restart_by_plugin() {
        let dir = temp();
        let mut presets = BlockPresets::load(&dir);
        assert!(presets.list(AMP).is_empty());
        presets.save(AMP, preset("  Lead ", 0.8)).unwrap();
        presets.save(AMP, preset("crunch", 0.5)).unwrap();
        presets.save(FX, preset("Slap", 0.1)).unwrap();
        // Same name in another case: replaced
        presets.save(AMP, preset("LEAD", 0.9)).unwrap();

        let again = BlockPresets::load(&dir);
        let names: Vec<&str> = again.list(AMP).iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["crunch", "LEAD"]);
        assert_eq!(again.get(AMP, "lead").unwrap().values["gain"], 0.9);
        assert_eq!(again.list(FX).len(), 1);
        assert!(!dir
            .join(DIR)
            .join(format!("{}.tmp", file_name(AMP)))
            .exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rename_and_delete() {
        let dir = temp();
        let mut presets = BlockPresets::load(&dir);
        presets.save(FX, preset("A", 0.1)).unwrap();
        presets.save(FX, preset("B", 0.2)).unwrap();
        assert!(presets.rename(FX, "A", "b").is_err(), "name taken");
        assert!(presets.rename(FX, "A", " ").is_err());
        assert!(presets.rename(FX, "Z", "C").is_err());
        presets.rename(FX, "a", "Clean").unwrap();
        // A new case of its own name is fine
        presets.rename(FX, "Clean", "CLEAN").unwrap();
        assert_eq!(presets.get(FX, "clean").unwrap().name, "CLEAN");
        presets.delete(FX, "b").unwrap();
        assert!(presets.delete(FX, "b").is_err());
        presets.delete(FX, "clean").unwrap();
        assert!(presets.list(FX).is_empty());
        // The last one takes the file with it
        assert!(!dir.join(DIR).join(file_name(FX)).exists());
        assert!(BlockPresets::load(&dir).list(FX).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn names_are_checked() {
        assert_eq!(clean_name("  Lead  ").unwrap(), "Lead");
        assert!(clean_name("").is_err());
        assert!(clean_name(&"x".repeat(MAX_NAME + 1)).is_err());
        assert!(clean_name(&"é".repeat(MAX_NAME)).is_ok());
    }

    #[test]
    fn file_names_are_plain_and_unique() {
        let a = file_name("http://example.org/plugins/fx#delay");
        let b = file_name("http://example.org/other/fx#delay");
        assert_ne!(a, b);
        assert!(a.starts_with("delay-") && a.ends_with(".json"));
        assert!(file_name("urn:pedalboard:nam-amp-cab").starts_with("nam-amp-cab-"));
        assert!(file_name("").starts_with("plugin-"));
        assert_eq!(a, file_name("http://example.org/plugins/fx#delay"));
    }

    #[test]
    fn plugin_states_are_kept_and_only_when_there_is_one() {
        let dir = temp();
        let mut presets = BlockPresets::load(&dir);
        let turtle = "<urn:openrig:state> <urn:x#v> \"1\" .";
        let stateful = BlockPreset {
            state: Some(turtle.to_string()),
            ..preset("Stateful", 0.3)
        };
        presets.save(FX, stateful.clone()).unwrap();
        presets.save(FX, preset("Plain", 0.4)).unwrap();

        let text = std::fs::read_to_string(dir.join(DIR).join(file_name(FX))).unwrap();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["presets"][1]["state"], turtle);
        // No state: no field, as settings saved before states were
        assert!(json["presets"][0].get("state").is_none());

        let again = BlockPresets::load(&dir);
        assert_eq!(again.get(FX, "stateful"), Some(&stateful));
        assert_eq!(again.get(FX, "plain").map(|p| &p.state), Some(&None));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn older_or_partial_files_load() {
        let dir = temp();
        std::fs::create_dir_all(dir.join(DIR)).unwrap();
        std::fs::write(
            dir.join(DIR).join("x.json"),
            format!(r#"{{"uri":"{FX}","presets":[{{"name":"Bare"}}],"later":1}}"#),
        )
        .unwrap();
        std::fs::write(dir.join(DIR).join("broken.json"), "not json").unwrap();
        let presets = BlockPresets::load(&dir);
        assert_eq!(
            presets.list(FX),
            [BlockPreset {
                name: "Bare".into(),
                ..Default::default()
            }]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn files_under_another_name_merge_and_lose_nothing() {
        let dir = temp();
        let mut presets = BlockPresets::load(&dir);
        presets.save(FX, preset("Lead", 0.1)).unwrap();
        // A copy of an older file, renamed by hand, with a clashing name
        std::fs::write(
            dir.join(DIR).join("my delay.json"),
            format!(
                r#"{{"uri":"{FX}","presets":[{{"name":"lead","values":{{"gain":0.5}}}},{{"name":"Dub"}}]}}"#
            ),
        )
        .unwrap();
        let mut presets = BlockPresets::load(&dir);
        let names: Vec<&str> = presets.list(FX).iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Dub", "Lead", "lead 2"]);
        // Its own file wins the name
        assert_eq!(presets.get(FX, "Lead").unwrap().values["gain"], 0.1);

        // The next change writes them all in the plugin's file
        presets.save(FX, preset("Slap", 0.2)).unwrap();
        assert!(!dir.join(DIR).join("my delay.json").exists());
        let again = BlockPresets::load(&dir);
        assert_eq!(again.list(FX).len(), 4);
        assert_eq!(again.get(FX, "lead 2").unwrap().values["gain"], 0.5);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_unreadable_file_is_moved_aside_not_overwritten() {
        let dir = temp();
        std::fs::create_dir_all(dir.join(DIR)).unwrap();
        let path = dir.join(DIR).join(file_name(FX));
        std::fs::write(&path, "{ edited by hand").unwrap();
        let mut presets = BlockPresets::load(&dir);
        assert!(presets.list(FX).is_empty());
        let mut nan = preset("Slap", 0.2);
        nan.values.insert("time".into(), f32::NAN);
        presets.save(FX, nan).unwrap();
        assert_eq!(
            std::fs::read_to_string(path.with_extension("json.bad")).unwrap(),
            "{ edited by hand"
        );
        // Written without the value JSON cannot hold, so it reads back
        let again = BlockPresets::load(&dir);
        assert_eq!(again.list(FX), [preset("Slap", 0.2)]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
