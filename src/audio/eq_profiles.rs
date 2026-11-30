//! Named settings of the output EQ ("Club PA", "Headphones", "Studio
//! monitors"), so the rig can be fitted to the system it plays through in
//! one tap, whatever the preset.
//!
//! A shared library kept in `eq-profiles.json` in the data directory: a
//! profile saved from one output can be recalled on any other. A profile
//! holds the six bands only; the limiter stays with its output, as its
//! ceiling depends on the device the output feeds. Recalling a profile
//! copies its bands into the output's EQ and switches the EQ on: the output
//! keeps no link to it, so editing or deleting a profile never changes what
//! an output plays.

use std::path::Path;

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use tracing::warn;

use super::master::OutputEq;

const FILE: &str = "eq-profiles.json";
/// Characters of a profile name, at most
pub const NAME_MAX: usize = 40;

/// One saved EQ
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqProfile {
    pub name: String,
    /// Its bands (`on` is not used: a recalled profile is switched on)
    #[serde(default)]
    pub eq: OutputEq,
}

impl EqProfile {
    /// The EQ of an output with this profile recalled
    pub fn recalled(&self) -> OutputEq {
        OutputEq {
            on: true,
            ..self.eq
        }
    }
}

/// Every saved EQ, in the order they were made
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqProfiles {
    pub profiles: Vec<EqProfile>,
}

/// The file as read: each profile parsed on its own, so one bad entry does
/// not lose the others
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Stored {
    profiles: Vec<serde_json::Value>,
}

/// `name` as saved: trimmed, inner spaces collapsed, at most [`NAME_MAX`]
/// characters
pub fn clean_name(name: &str) -> String {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    name.chars()
        .take(NAME_MAX)
        .collect::<String>()
        .trim()
        .to_string()
}

/// The same bands, whether each EQ is on or off
pub fn same_bands(a: &OutputEq, b: &OutputEq) -> bool {
    a.bands() == b.bands()
}

impl EqProfiles {
    /// The saved profiles, else none. A profile that cannot be read, without
    /// a usable name, with a band that is not a finite number, or named as one
    /// before it is left out.
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(FILE);
        let loaded = crate::persist::load_json::<Stored>(&path).unwrap_or_else(|e| {
            warn!(
                path = %path.display(),
                error = format_args!("{e:#}"),
                "EQ profiles not loaded"
            );
            None
        });
        let mut profiles = Self::default();
        for entry in loaded.unwrap_or_default().profiles {
            let mut profile = match serde_json::from_value::<EqProfile>(entry) {
                Ok(profile) => profile,
                Err(e) => {
                    warn!(error = %e, "EQ profile left out: unreadable");
                    continue;
                }
            };
            profile.name = clean_name(&profile.name);
            if profile.name.is_empty()
                || !profile.eq.is_valid()
                || profiles.position(&profile.name).is_some()
            {
                warn!(name = %profile.name, "EQ profile left out: no name, invalid band or same name");
                continue;
            }
            profile.eq.clamp();
            profiles.profiles.push(profile);
        }
        profiles
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        crate::persist::save_json(&data_dir.join(FILE), self)
    }

    fn position(&self, name: &str) -> Option<usize> {
        let name = clean_name(name).to_lowercase();
        self.profiles
            .iter()
            .position(|p| p.name.to_lowercase() == name)
    }

    /// The profile named `name` (case aside)
    pub fn get(&self, name: &str) -> Option<&EqProfile> {
        self.position(name).map(|i| &self.profiles[i])
    }

    /// The first profile with the bands of `eq`
    pub fn matching(&self, eq: &OutputEq) -> Option<&EqProfile> {
        self.profiles.iter().find(|p| same_bands(&p.eq, eq))
    }

    /// Save `eq` as `name`: a new profile, or the bands of the one already
    /// named so (it keeps its place). Returns the name saved.
    pub fn save_as(&mut self, name: &str, eq: &OutputEq) -> Result<String> {
        let name = clean_name(name);
        if name.is_empty() {
            bail!("A profile needs a name");
        }
        let mut eq = *eq;
        eq.clamp();
        eq.on = true;
        match self.position(&name) {
            Some(i) => {
                self.profiles[i] = EqProfile {
                    name: name.clone(),
                    eq,
                };
            }
            None => self.profiles.push(EqProfile {
                name: name.clone(),
                eq,
            }),
        }
        Ok(name)
    }

    /// Rename `from` to `to`, unless another profile has that name. Returns
    /// the new name.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<String> {
        let to = clean_name(to);
        if to.is_empty() {
            bail!("A profile needs a name");
        }
        let Some(i) = self.position(from) else {
            bail!("There is no profile \"{from}\"");
        };
        if self.position(&to).is_some_and(|other| other != i) {
            bail!("A profile is already named \"{to}\"");
        }
        self.profiles[i].name = to.clone();
        Ok(to)
    }

    /// Delete `name`; false if there was no such profile
    pub fn delete(&mut self, name: &str) -> bool {
        match self.position(name) {
            Some(i) => {
                self.profiles.remove(i);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eq_with_mid(gain_db: f32) -> OutputEq {
        let mut eq = OutputEq::default();
        if let Some(b) = eq.band_mut(2) {
            b.gain_db = gain_db;
        }
        eq
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("  Club   PA \n"), "Club PA");
        assert_eq!(clean_name(&"x".repeat(60)).chars().count(), NAME_MAX);
        assert_eq!(clean_name("   "), "");
    }

    #[test]
    fn saving_a_name_again_replaces_the_bands_in_place() {
        let mut profiles = EqProfiles::default();
        profiles.save_as("Club PA", &eq_with_mid(-3.0)).unwrap();
        profiles.save_as("Headphones", &eq_with_mid(2.0)).unwrap();
        let name = profiles.save_as("club pa ", &eq_with_mid(-4.0)).unwrap();
        assert_eq!(name, "club pa");
        let names: Vec<_> = profiles.profiles.iter().map(|p| &p.name).collect();
        assert_eq!(names, ["club pa", "Headphones"]);
        assert_eq!(profiles.get("CLUB PA").unwrap().eq.mid_1.gain_db, -4.0);
        assert!(profiles.save_as("  ", &OutputEq::default()).is_err());
    }

    #[test]
    fn a_profile_keeps_bands_and_is_switched_on_when_recalled() {
        let mut profiles = EqProfiles::default();
        let mut eq = eq_with_mid(30.0);
        eq.on = false;
        profiles.save_as("Monitors", &eq).unwrap();
        let recalled = profiles.get("Monitors").unwrap().recalled();
        assert!(recalled.on);
        // Clamped to the EQ's range
        assert_eq!(recalled.mid_1.gain_db, 12.0);
    }

    #[test]
    fn matching_ignores_on_and_off() {
        let mut profiles = EqProfiles::default();
        profiles.save_as("Flat", &OutputEq::default()).unwrap();
        profiles.save_as("Scoop", &eq_with_mid(-6.0)).unwrap();
        let mut eq = eq_with_mid(-6.0);
        eq.on = false;
        assert_eq!(profiles.matching(&eq).unwrap().name, "Scoop");
        assert!(profiles.matching(&eq_with_mid(1.0)).is_none());
    }

    #[test]
    fn rename_and_delete() {
        let mut profiles = EqProfiles::default();
        profiles.save_as("A", &OutputEq::default()).unwrap();
        profiles.save_as("B", &OutputEq::default()).unwrap();
        assert!(profiles.rename("A", "b").is_err());
        assert!(profiles.rename("Z", "Y").is_err());
        assert!(profiles.rename("A", "").is_err());
        // Changing the case of its own name is allowed
        assert_eq!(profiles.rename("a", " Club  PA ").unwrap(), "Club PA");
        assert_eq!(profiles.rename("club pa", "CLUB PA").unwrap(), "CLUB PA");
        assert!(profiles.delete("b"));
        assert!(!profiles.delete("b"));
        let names: Vec<_> = profiles.profiles.iter().map(|p| &p.name).collect();
        assert_eq!(names, ["CLUB PA"]);
    }

    #[test]
    fn saved_and_loaded_with_defaults_for_missing_fields() {
        let dir = std::env::temp_dir().join(format!("pedalboard-eq-{}", uuid::Uuid::new_v4()));
        assert_eq!(EqProfiles::load(&dir), EqProfiles::default());
        let mut profiles = EqProfiles::default();
        profiles.save_as("Club PA", &eq_with_mid(-3.0)).unwrap();
        profiles.save(&dir).unwrap();
        assert_eq!(EqProfiles::load(&dir), profiles);

        // A missing band takes its default, a missing EQ is flat
        std::fs::write(
            dir.join(FILE),
            r#"{ "profiles": [ { "name": "Old", "eq": { "mid_1": { "gain_db": 2.0 } } },
                               { "name": "Bare" } ] }"#,
        )
        .unwrap();
        let loaded = EqProfiles::load(&dir);
        assert_eq!(loaded.profiles[0].eq.mid_1.gain_db, 2.0);
        assert_eq!(loaded.profiles[0].eq.mid_1.freq, 1000.0);
        assert_eq!(loaded.profiles[1].eq, OutputEq::default());

        // Profiles that cannot be used are left out, the others kept
        std::fs::write(
            dir.join(FILE),
            r#"{ "profiles": [ { "name": "A" }, { "name": "a" }, { "name": " " },
                               { "name": "Text", "eq": { "mid_1": { "gain_db": "loud" } } },
                               { "name": "Huge", "eq": { "mid_1": { "gain_db": 1e300 } } },
                               { "name": 3 },
                               { "name": "B" } ] }"#,
        )
        .unwrap();
        let names: Vec<_> = EqProfiles::load(&dir)
            .profiles
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["A", "B"]);

        // An unreadable file loads as no profiles
        std::fs::write(dir.join(FILE), "not json").unwrap();
        assert_eq!(EqProfiles::load(&dir), EqProfiles::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
