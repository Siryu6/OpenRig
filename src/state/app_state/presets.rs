//! Presets, scenes and setlists

use super::*;

impl AppState {
    /// Recall scene `slot` of the preset, live (see `state::scenes`)
    pub fn select_scene(&self, slot: usize) -> Result<()> {
        let edits = self.live_settings().scene_edits;
        let mut chain = self.effect_chain.locked();
        let switch = chain.select_scene(slot, edits)?;
        self.play_switch(&mut chain, switch);
        self.mark_dirty();
        Ok(())
    }

    /// Bring the audio chain to a scene recalled in `chain`
    fn play_switch(&self, chain: &mut EffectChainState, switch: SceneSwitch) {
        if switch.rebuild {
            self.send_spec(chain);
        } else {
            for command in switch.commands {
                self.send_command(command);
            }
        }
    }

    pub fn rename_scene(&self, slot: usize, name: &str) -> Result<()> {
        self.effect_chain.locked().rename_scene(slot, name)?;
        self.mark_dirty();
        Ok(())
    }

    /// Move scene `from` to slot `to` (see `EffectChainState::move_scene`):
    /// a change of the preset, nothing for the audio chain
    pub fn move_scene(&self, from: usize, to: usize) -> Result<()> {
        self.effect_chain.locked().move_scene(from, to)?;
        self.mark_dirty();
        Ok(())
    }

    /// Copy scene `from` onto slot `to`; onto the scene played, it is heard
    /// at once
    pub fn copy_scene(&self, from: usize, to: usize) -> Result<()> {
        let mut chain = self.effect_chain.locked();
        let switch = chain.copy_scene(from, to)?;
        self.play_switch(&mut chain, switch);
        self.mark_dirty();
        Ok(())
    }

    /// Clear scene `slot` back to empty (not the scene played)
    pub fn clear_scene(&self, slot: usize) -> Result<()> {
        self.effect_chain.locked().clear_scene(slot)?;
        self.mark_dirty();
        Ok(())
    }

    /// Keep or drop the changes made to a scene when leaving it. Going
    /// from Keep to Discard keeps those made so far.
    pub fn set_scene_edits(&self, edits: SceneEdits) {
        let was = std::mem::replace(&mut self.live.locked().scene_edits, edits);
        if was == SceneEdits::Keep && edits == SceneEdits::Discard {
            self.effect_chain.locked().store_scene();
        }
        self.mark_dirty();
    }

    /// What is not saved: the preset, the scene played (worked out again
    /// only after a change)
    pub fn edit_status(&self) -> EditStatus {
        let changes = self.changes.load(Ordering::Relaxed);
        if let Some((at, status)) = *self.edits.locked() {
            if at == changes {
                return status;
            }
        }
        let has_preset = self.current_preset_id().is_some();
        let chain = self.chain();
        let status = {
            let saved = self.saved.locked();
            EditStatus {
                preset_modified: !has_preset || !chain.same_preset(&saved),
                scene_edited: chain
                    .differs_from(saved.scenes.get(chain.scene).and_then(Option::as_ref)),
            }
        };
        *self.edits.locked() = Some((changes, status));
        status
    }

    /// The chain the current preset now has saved
    pub(super) fn set_saved(&self, chain: EffectChainState) {
        *self.saved.locked() = chain;
        *self.edits.locked() = None;
    }

    // === Tempo ===

    /// Leave the current setlist (Program Change then addresses the preset
    /// list)
    pub fn close_setlist(&self) {
        self.setlist_manager.locked().close_setlist();
        self.mark_dirty();
    }

    /// Preset before or after the current one, in the setlist when one is
    /// loaded (its slot), else in the preset list (its id); wraps around
    pub fn preset_step(&self, step: Step) -> Option<PresetStep> {
        let next = |len: usize, from: Option<usize>| -> Option<usize> {
            if len == 0 {
                return None;
            }
            Some(match (from, step) {
                (None, Step::Next) => 0,
                (None, Step::Previous) => len - 1,
                (Some(i), Step::Next) => (i + 1) % len,
                (Some(i), Step::Previous) => (i + len - 1) % len,
            })
        };
        {
            let setlists = self.setlist_manager.locked();
            if setlists.current_setlist().is_some() {
                let filled = setlists.playable_slots();
                let at = setlists
                    .active_slot()
                    .and_then(|s| filled.iter().position(|&f| f == s));
                return next(filled.len(), at).map(|i| PresetStep::Slot(filled[i]));
            }
        }
        let presets = self.preset_refs();
        let current = self.current_preset_id();
        let at = presets
            .iter()
            .position(|(id, _)| Some(id) == current.as_ref());
        next(presets.len(), at).map(|i| PresetStep::Preset(presets[i].0.clone()))
    }

    // === Presets ===

    /// Save the current chain as a new preset
    pub fn save_preset(&self, name: String) -> Result<String> {
        let mut preset = Preset::new(name);
        self.store_scene();
        self.store_chain(&mut preset);
        // A copy of a preset imported from a rig still lacks its models
        if let Some(current) = self.preset_manager.locked().current_preset() {
            preset.rig_models.clone_from(&current.rig_models);
        }
        let id = self.preset_manager.locked().add_preset(preset)?;
        debug!(id = %id, "Chain saved as a new preset");
        self.set_saved(self.chain());
        self.mark_dirty();
        Ok(id)
    }

    /// Save the current chain over the current preset, keeping its id (so
    /// its setlist slots and Program Change number); a new preset when
    /// none is current
    pub fn update_preset(&self) -> Result<String> {
        // Unlocked before `else`: saving a new preset locks the presets again
        let current = self.preset_manager.locked().current_preset().cloned();
        let Some(mut preset) = current else {
            return self.save_preset("Untitled".into());
        };
        self.store_scene();
        self.store_chain(&mut preset);
        preset.touch();
        // Lock order: presets, then scenes
        let mut presets = self.preset_manager.locked();
        presets.save_preset(&preset)?;
        self.setlist_manager.locked().refresh_preset(&preset);
        debug!(id = %preset.id, "Chain saved over the current preset");
        drop(presets);
        self.set_saved(self.chain());
        self.mark_dirty();
        Ok(preset.id)
    }

    /// Save `preset` (an imported rig) as a new preset, without loading it
    pub fn add_preset(&self, preset: Preset) -> Result<String> {
        let id = self.preset_manager.locked().add_preset(preset)?;
        self.mark_dirty();
        Ok(id)
    }

    /// The chain as it is now, as a preset named after the current one (its
    /// description and tags too), for a rig export; not saved
    pub fn current_as_preset(&self) -> Preset {
        let current = self.preset_manager.locked().current_preset().cloned();
        let mut preset = current.unwrap_or_else(|| Preset::new("Unsaved".into()));
        self.store_chain(&mut preset);
        preset
    }

    /// Saving means what is heard: the current scene takes the edits made
    /// to it
    fn store_scene(&self) {
        self.effect_chain.locked().store_scene();
    }

    /// Put the current chain into `preset`
    fn store_chain(&self, preset: &mut Preset) {
        let chain = self.chain_with_states();
        // The flat list of the first versions is read, no longer written
        preset.plugins.clear();
        preset.stereo_mode = chain.stereo_mode;
        preset.chain = Some(chain.to_preset_chain(&self.lv2_host));
    }

    /// Replace the chain with a loaded one
    pub(super) fn load_chain(&self, state: EffectChainState) -> Result<()> {
        self.loads.fetch_add(1, Ordering::Relaxed);
        self.auto_engages.locked().clear();
        self.set_saved(state.clone());
        let mut chain = self.effect_chain.locked();
        *chain = state;
        // A new lineage: the instances running now belong to the chain
        // replaced, their states are not this chain's
        {
            let mut audio = self.audio.locked();
            audio.states_from = audio.generation + 1;
            audio.block_states_from.clear();
        }
        self.send_spec(&mut chain);
        self.mark_dirty();
        Ok(())
    }

    /// The chain of a saved preset, the expression pedal assigned to the
    /// pedals following no controller
    pub(super) fn chain_of(&self, preset: &Preset) -> EffectChainState {
        let mut chain = match &preset.chain {
            Some(chain) => {
                EffectChainState::from_preset_chain(chain, &self.lv2_host, preset.stereo_mode)
            }
            None => EffectChainState::from_plugin_configs(
                &preset.plugins,
                &self.lv2_host,
                preset.stereo_mode,
            ),
        };
        self.assign_expression(&mut chain, None);
        chain
    }

    fn apply_preset(&self, preset: &Preset) {
        let _ = self.load_chain(self.chain_of(preset));
        info!(name = %preset.name, "Preset applied");
    }

    pub fn load_preset(&self, id: &str) -> Result<()> {
        let preset = self.preset_manager.locked().load_preset(id)?;
        self.apply_preset(&preset);
        Ok(())
    }

    pub fn delete_preset(&self, id: &str) -> Result<()> {
        self.preset_manager.locked().delete_preset(id)?;
        self.setlist_manager.locked().forget_preset(id)?;
        self.mark_dirty();
        Ok(())
    }

    pub fn list_presets(&self) -> Vec<Preset> {
        let manager = self.preset_manager.locked();
        let mut presets: Vec<Preset> = manager.list_presets().into_iter().cloned().collect();
        presets.sort_by_key(|p| p.name.to_lowercase());
        presets
    }

    /// Ids and names of the presets, in the order of `list_presets`,
    /// without cloning their chains
    pub fn preset_refs(&self) -> Vec<(String, String)> {
        let manager = self.preset_manager.locked();
        let mut refs: Vec<_> = manager
            .list_presets()
            .into_iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        refs.sort_by_key(|(_, name)| name.to_lowercase());
        refs
    }

    pub fn current_preset_id(&self) -> Option<String> {
        self.preset_manager
            .locked()
            .current_preset()
            .map(|p| p.id.clone())
    }

    /// Slot of the current setlist last switched to
    pub fn active_setlist_slot(&self) -> Option<usize> {
        self.setlist_manager.locked().active_slot()
    }

    pub fn current_preset_name(&self) -> String {
        self.preset_manager
            .locked()
            .current_preset()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Unsaved".to_string())
    }

    // === Scenes ===

    pub fn create_setlist(&self, name: String) -> Result<String> {
        self.setlist_manager.locked().create_setlist(name)
    }

    /// Make a scene current and preload all its presets in memory
    pub fn load_setlist(&self, setlist_id: &str) -> Result<()> {
        // Lock order: presets, then scenes
        let presets = self.preset_manager.locked();
        self.setlist_manager
            .locked()
            .load_setlist(setlist_id, |id| {
                presets
                    .get(id)
                    .cloned()
                    .ok_or_else(|| anyhow!("Preset not found: {}", id))
            })?;
        self.mark_dirty();
        Ok(())
    }

    /// Switch to a slot of the open setlist (presets are preloaded).
    /// Returns false when the slot is empty.
    pub fn switch_to_setlist_slot(&self, slot: usize) -> Result<bool> {
        let preset = self.setlist_manager.locked().switch_to_slot(slot)?;
        match preset {
            Some(preset) => {
                // The preset becomes the current one, as when loaded by hand
                if let Err(e) = self.preset_manager.locked().load_preset(&preset.id) {
                    warn!(
                        id = %preset.id,
                        error = format_args!("{e:#}"),
                        "Setlist preset played but not made current"
                    );
                }
                self.apply_preset(&preset);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    pub fn current_setlist_id(&self) -> Option<String> {
        self.setlist_manager
            .locked()
            .current_setlist()
            .map(|s| s.id.clone())
    }

    /// Assign (or clear, with `None`) a slot of the open setlist
    pub fn set_current_setlist_slot(&self, slot: usize, preset_id: Option<String>) -> Result<()> {
        let setlist_id = self
            .current_setlist_id()
            .ok_or_else(|| anyhow!("No setlist open"))?;
        self.update_setlist_slot(&setlist_id, slot, preset_id)?;
        // Reload so the new preset is preloaded
        self.load_setlist(&setlist_id)
    }

    pub fn update_setlist_slot(
        &self,
        setlist_id: &str,
        slot: usize,
        preset_id: Option<String>,
    ) -> Result<()> {
        self.setlist_manager
            .locked()
            .update_setlist_slot(setlist_id, slot, preset_id)
    }

    pub fn list_setlists(&self) -> Vec<crate::presets::Setlist> {
        let manager = self.setlist_manager.locked();
        let mut setlists: Vec<_> = manager.list_setlists().into_iter().cloned().collect();
        setlists.sort_by_key(|s| s.name.to_lowercase());
        setlists
    }

    /// Ids and names of the setlists, in the order of `list_setlists`
    pub fn setlist_refs(&self) -> Vec<(String, String)> {
        let manager = self.setlist_manager.locked();
        let mut refs: Vec<_> = manager
            .list_setlists()
            .into_iter()
            .map(|s| (s.id.clone(), s.name.clone()))
            .collect();
        refs.sort_by_key(|(_, name)| name.to_lowercase());
        refs
    }

    pub fn delete_setlist(&self, setlist_id: &str) -> Result<()> {
        self.setlist_manager.locked().delete_setlist(setlist_id)?;
        self.mark_dirty();
        Ok(())
    }
}
