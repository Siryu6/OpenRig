use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use tracing::{debug, info, warn};

use super::{store, Preset};

/// Setlist: up to 8 preset slots,
/// preloaded so that changing song is a crossfade with no disk access
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Setlist {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,

    /// Preset IDs in this setlist (max 8 for 8 footswitches)
    pub preset_slots: Vec<Option<String>>,
}

impl Setlist {
    pub fn new(name: String) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            description: String::new(),
            preset_slots: vec![None; 8], // 8 slots for 8 footswitches
        }
    }

    pub fn set_preset_slot(&mut self, slot: usize, preset_id: Option<String>) -> Result<()> {
        if slot >= self.preset_slots.len() {
            return Err(anyhow::anyhow!("Slot {} out of range", slot));
        }
        self.preset_slots[slot] = preset_id;
        Ok(())
    }

    pub fn get_preset_slot(&self, slot: usize) -> Option<&String> {
        self.preset_slots.get(slot).and_then(|opt| opt.as_ref())
    }
}

/// The setlists, kept in the `scenes/` folder of the data directory (its
/// name from before setlists were called so), with the presets of the
/// open one preloaded
pub struct SetlistManager {
    dir: PathBuf,
    setlists: HashMap<String, Setlist>,
    /// File each setlist was loaded from or saved to
    files: HashMap<String, PathBuf>,
    current_setlist_id: Option<String>,
    /// Slot last switched to in the current setlist
    active_slot: Option<usize>,

    /// Preloaded preset states for active setlist
    /// This allows instant switching without loading from disk
    preloaded_presets: HashMap<String, Preset>,
}

impl SetlistManager {
    /// Open (or create) a setlists directory and load its setlists
    pub fn new(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        let mut manager = Self {
            setlists: HashMap::new(),
            files: HashMap::new(),
            current_setlist_id: None,
            active_slot: None,
            preloaded_presets: HashMap::new(),
            dir,
        };
        for (path, setlist) in store::load_dir::<Setlist>(&manager.dir)? {
            manager.files.insert(setlist.id.clone(), path);
            manager.setlists.insert(setlist.id.clone(), setlist);
        }
        info!(
            count = manager.setlists.len(),
            dir = %manager.dir.display(),
            "Setlists loaded"
        );
        Ok(manager)
    }

    /// Save a setlist to disk (new or updated)
    pub fn save_setlist(&mut self, setlist: &Setlist) -> Result<()> {
        let previous = self.files.get(&setlist.id).map(PathBuf::as_path);
        let path = store::save(&self.dir, &setlist.id, setlist, previous)?;
        info!(name = %setlist.name, path = %path.display(), "Setlist saved");
        self.files.insert(setlist.id.clone(), path);
        self.setlists.insert(setlist.id.clone(), setlist.clone());
        Ok(())
    }

    /// Create new setlist
    pub fn create_setlist(&mut self, name: String) -> Result<String> {
        let setlist = Setlist::new(name);
        let id = setlist.id.clone();

        self.save_setlist(&setlist)?;

        Ok(id)
    }

    /// Delete setlist
    pub fn delete_setlist(&mut self, id: &str) -> Result<()> {
        let setlist = self
            .setlists
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("Setlist not found: {}", id))?;

        let name = setlist.name.clone();
        let path = self
            .files
            .get(id)
            .cloned()
            .unwrap_or_else(|| store::file_for(&self.dir, id));
        if path.exists() {
            fs::remove_file(&path).context("Failed to delete setlist file")?;
        }
        self.files.remove(id);

        self.setlists.remove(id);

        if self.current_setlist_id.as_ref() == Some(&id.to_string()) {
            self.current_setlist_id = None;
            self.preloaded_presets.clear();
        }

        info!(name = %name, "Setlist deleted");
        Ok(())
    }

    /// Get all setlists
    pub fn list_setlists(&self) -> Vec<&Setlist> {
        self.setlists.values().collect()
    }

    /// Get current setlist
    pub fn current_setlist(&self) -> Option<&Setlist> {
        self.current_setlist_id
            .as_ref()
            .and_then(|id| self.setlists.get(id))
    }

    /// Load setlist and preload all its presets
    /// This is the key feature: all presets in the setlist are loaded into memory
    pub fn load_setlist(
        &mut self,
        id: &str,
        preset_loader: impl Fn(&str) -> Result<Preset>,
    ) -> Result<()> {
        let setlist = self
            .setlists
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Setlist not found: {}", id))?;

        debug!(name = %setlist.name, slots = setlist.preset_slots.len(), "Loading setlist");

        // Preload all presets in the setlist
        self.preloaded_presets.clear();
        let mut loaded_count = 0;

        for slot_preset_id in setlist.preset_slots.iter().flatten() {
            match preset_loader(slot_preset_id) {
                Ok(preset) => {
                    self.preloaded_presets.insert(preset.id.clone(), preset);
                    loaded_count += 1;
                }
                Err(e) => {
                    warn!(
                        preset = %slot_preset_id,
                        error = format_args!("{e:#}"),
                        "Setlist preset skipped"
                    );
                }
            }
        }

        self.current_setlist_id = Some(id.to_string());
        self.active_slot = None;

        info!(
            name = %setlist.name,
            preloaded = loaded_count,
            assigned = setlist.preset_slots.iter().flatten().count(),
            "Setlist loaded"
        );

        Ok(())
    }

    /// Leave the current setlist and free its preloaded presets
    pub fn close_setlist(&mut self) {
        self.current_setlist_id = None;
        self.active_slot = None;
        self.preloaded_presets.clear();
    }

    /// Slot last switched to in the current setlist
    pub fn active_slot(&self) -> Option<usize> {
        self.active_slot
    }

    /// Mark `slot` as the one played again, if setlist `id` is still the
    /// open one (a preset switch undone)
    pub fn restore_active_slot(&mut self, id: &str, slot: Option<usize>) {
        if self.current_setlist_id.as_deref() == Some(id) {
            self.active_slot = slot;
        }
    }

    /// Preset on `slot` of the open setlist, if any
    pub fn slot_preset_id(&self, slot: usize) -> Option<String> {
        self.current_setlist()?.get_preset_slot(slot).cloned()
    }

    /// Switch to a preset slot in the current setlist (instant, no disk I/O)
    pub fn switch_to_slot(&mut self, slot: usize) -> Result<Option<Preset>> {
        let setlist = self
            .current_setlist()
            .ok_or_else(|| anyhow::anyhow!("No setlist loaded"))?;

        if slot >= setlist.preset_slots.len() {
            return Err(anyhow::anyhow!("Slot {} out of range", slot));
        }

        match setlist.get_preset_slot(slot) {
            Some(preset_id) => {
                let preset = self
                    .preloaded_presets
                    .get(preset_id)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("Preset not preloaded: {}", preset_id))?;

                info!(slot, preset = %preset.name, "Setlist slot selected");
                self.active_slot = Some(slot);
                Ok(Some(preset))
            }
            None => {
                debug!(slot, "Setlist slot is empty");
                Ok(None)
            }
        }
    }

    /// A preset was deleted: its preloaded copy no longer plays
    pub fn forget_preset(&mut self, id: &str) -> Result<()> {
        self.preloaded_presets.remove(id);
        // Empty its slots in every setlist, so Next / Previous never land
        // on it
        let mut changed: Vec<Setlist> = self
            .setlists
            .values()
            .filter(|s| s.preset_slots.iter().flatten().any(|p| p == id))
            .cloned()
            .collect();
        for setlist in &mut changed {
            for slot in &mut setlist.preset_slots {
                if slot.as_deref() == Some(id) {
                    *slot = None;
                }
            }
            self.save_setlist(setlist)?;
        }
        Ok(())
    }

    /// A preset was saved again: setlists play the new version
    pub fn refresh_preset(&mut self, preset: &Preset) {
        if let Some(copy) = self.preloaded_presets.get_mut(&preset.id) {
            *copy = preset.clone();
        }
    }

    /// Slots of the current setlist that can be played: assigned to a
    /// preset that is loaded
    pub fn playable_slots(&self) -> Vec<usize> {
        let Some(setlist) = self.current_setlist() else {
            return Vec::new();
        };
        setlist
            .preset_slots
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.as_ref()
                    .is_some_and(|id| self.preloaded_presets.contains_key(id))
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// Update setlist slot
    pub fn update_setlist_slot(
        &mut self,
        setlist_id: &str,
        slot: usize,
        preset_id: Option<String>,
    ) -> Result<()> {
        let mut setlist = self
            .setlists
            .get(setlist_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Setlist not found: {}", setlist_id))?;

        setlist.set_preset_slot(slot, preset_id)?;
        self.save_setlist(&setlist)?;

        Ok(())
    }
}
