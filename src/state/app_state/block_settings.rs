//! Settings saved for one block and loaded like an edit

use super::*;

impl AppState {
    fn block_uri(&self, instance_id: usize) -> Result<String> {
        self.plugin_uri(instance_id)
            .ok_or_else(|| anyhow!("Plugin {} not found", instance_id))
    }

    /// Settings block `instance_id` can load, by position: the ones saved
    /// for its plugin (by name), then the plugin's factory presets
    pub fn block_settings(&self, instance_id: usize) -> Vec<BlockSetting> {
        let Ok(uri) = self.block_uri(instance_id) else {
            return Vec::new();
        };
        let mut settings: Vec<BlockSetting> = self
            .block_presets
            .locked()
            .list(&uri)
            .iter()
            .map(|p| BlockSetting {
                name: p.name.clone(),
                user: true,
                files: p.files.len() + usize::from(p.file.is_some()),
            })
            .collect();
        if let Some(info) = self.lv2_host.scanner().find_by_uri(&uri) {
            settings.extend(info.presets.iter().map(|p| BlockSetting {
                name: p.label.clone(),
                user: false,
                files: p.files.len(),
            }));
        }
        settings
    }

    /// Save the settings of block `instance_id` under `name` for every
    /// block of its plugin (replacing a setting of that name); returns the
    /// name as saved. Values that follow the tempo are left out; the
    /// plugin's state, if it keeps one, is taken as it is now.
    pub fn save_block_setting(&self, instance_id: usize, name: &str) -> Result<String> {
        let name = crate::presets::block::clean_name(name)?;
        let (uri, preset) = {
            let mut c = self.effect_chain.locked();
            self.take_states(&mut c);
            let Some(ChainNode::Plugin { uri, .. }) = c.find(instance_id) else {
                return Err(anyhow!("Plugin {} not found", instance_id));
            };
            let scanner = self.lv2_host.scanner();
            let info = scanner
                .find_by_uri(uri)
                .ok_or_else(|| anyhow!("Plugin not installed: {}", uri))?;
            let values = info
                .control_inputs()
                .zip(c.parameters(instance_id))
                .filter(|(port, _)| !port.symbol.is_empty() && !port.tempo)
                .map(|(port, &value)| (port.symbol.clone(), value))
                .collect();
            let preset = BlockPreset {
                name: name.clone(),
                values,
                file: c.files.get(&instance_id).cloned(),
                files: c.param_files.get(&instance_id).cloned().unwrap_or_default(),
                state: c.states.get(&instance_id).cloned(),
            };
            (uri.clone(), preset)
        };
        self.block_presets.locked().save(&uri, preset)?;
        info!(plugin = %uri, name = %name, "Block setting saved");
        Ok(name)
    }

    /// Rename a saved setting of block `instance_id`'s plugin
    pub fn rename_block_setting(&self, instance_id: usize, from: &str, to: &str) -> Result<()> {
        let uri = self.block_uri(instance_id)?;
        self.block_presets.locked().rename(&uri, from, to)
    }

    /// Delete a saved setting of block `instance_id`'s plugin
    pub fn delete_block_setting(&self, instance_id: usize, name: &str) -> Result<()> {
        let uri = self.block_uri(instance_id)?;
        self.block_presets.locked().delete(&uri, name)
    }

    /// Load setting `position` of [`Self::block_settings`] into block
    /// `instance_id`. A normal edit of the block, so of the current scene.
    pub fn apply_block_setting(&self, instance_id: usize, position: usize) -> Result<()> {
        let uri = self.block_uri(instance_id)?;
        let saved = self.block_presets.locked().list(&uri).to_vec();
        if let Some(preset) = saved.get(position) {
            let files = preset.files.clone().into_iter().collect();
            return self.load_block_values(
                instance_id,
                &uri,
                |symbol| preset.values.get(symbol).copied(),
                preset.file.clone(),
                files,
                preset.state.clone(),
            );
        }
        let scanner = self.lv2_host.scanner();
        let preset = scanner
            .find_by_uri(&uri)
            .and_then(|info| info.presets.get(position - saved.len()))
            .ok_or_else(|| anyhow!("Setting {} not found", position))?;
        // Files in the models folder are kept relative, like a chosen file
        let models = self.models_dir();
        let files = preset
            .files
            .iter()
            .map(|(param, path)| {
                let path = Path::new(path);
                let file = path
                    .strip_prefix(&models)
                    .map_or_else(|_| portable(path), portable);
                (param.clone(), file)
            })
            .collect();
        self.load_block_values(
            instance_id,
            &uri,
            |symbol| {
                preset
                    .values
                    .iter()
                    .find(|(s, _)| s == symbol)
                    .map(|&(_, v)| v)
            },
            None,
            files,
            None,
        )
    }

    /// Set the values `value_of` gives by port symbol (clamped to the
    /// port's range) and the files of block `instance_id`. What it leaves
    /// out keeps its value, as do the values following the tempo. Live
    /// commands when only values change (tails ring on), a rebuild when a
    /// file does, since loading one is not real-time safe.
    ///
    /// A plugin `state` replaces the block's, through a rebuild (only a
    /// new instance can take one) unless it is the one running. It covers
    /// everything the plugin keeps, its files too: `files` then replace
    /// the block's files instead of adding to them, or a file the block
    /// had would win over the one in the state.
    fn load_block_values(
        &self,
        instance_id: usize,
        uri: &str,
        value_of: impl Fn(&str) -> Option<f32>,
        file: Option<String>,
        files: Vec<(String, String)>,
        state: Option<String>,
    ) -> Result<()> {
        let scanner = self.lv2_host.scanner();
        let info = scanner
            .find_by_uri(uri)
            .ok_or_else(|| anyhow!("Plugin not installed: {}", uri))?;
        let mut c = self.effect_chain.locked();
        if !matches!(c.find(instance_id), Some(ChainNode::Plugin { uri: u, .. }) if u == uri) {
            return Err(anyhow!("Plugin {} not found", instance_id));
        }
        let current = info.values_from_saved(Some(c.parameters(instance_id)), None);
        let values: Vec<f32> = info
            .control_inputs()
            .zip(&current)
            .map(|(port, &value)| {
                // Saved before the control existed: from the one it split from
                let saved = value_of(&port.symbol)
                    .or_else(|| port.default_from.as_deref().and_then(&value_of));
                (port, value, saved)
            })
            .map(|(port, value, saved)| match saved {
                Some(v) if !port.tempo && !port.symbol.is_empty() => {
                    v.clamp(port.min.min(port.max), port.max.max(port.min))
                }
                _ => value,
            })
            .collect();
        let new_state = state.as_ref().is_some_and(|state| {
            self.take_states(&mut c);
            c.states.get(&instance_id) != Some(state)
        });
        let saved_files = c.param_files.get(&instance_id);
        let new_files = if state.is_some() {
            let wanted: BTreeMap<String, String> = files.iter().cloned().collect();
            saved_files.map_or(!wanted.is_empty(), |saved| *saved != wanted)
        } else {
            files
                .iter()
                .any(|(param, f)| saved_files.and_then(|s| s.get(param)) != Some(f))
        };
        let new_file = new_files
            || file
                .as_ref()
                .is_some_and(|f| c.files.get(&instance_id) != Some(f));
        let changed: Vec<(usize, f32)> = values
            .iter()
            .enumerate()
            .filter(|&(i, v)| c.parameters(instance_id).get(i) != Some(v))
            .map(|(i, &v)| (i, v))
            .collect();
        let live = !new_file
            && !new_state
            && c.parameters(instance_id).len() == values.len()
            && changed.len() <= crate::state::scenes::MAX_COMMANDS;
        if live {
            for (index, value) in changed {
                c.set_parameter(instance_id, index, value)?;
                self.send_command(ChainCommand::SetParameter {
                    instance_id,
                    index,
                    value,
                });
            }
        } else {
            c.params.insert(instance_id, values);
            if let Some(file) = file {
                c.files.insert(instance_id, file);
            }
            if state.is_some() {
                if files.is_empty() {
                    c.param_files.remove(&instance_id);
                } else {
                    c.param_files
                        .insert(instance_id, files.into_iter().collect());
                }
            } else if !files.is_empty() {
                c.param_files.entry(instance_id).or_default().extend(files);
            }
            match state {
                Some(state) if new_state => {
                    c.state_edits += 1;
                    self.send_spec_with_state(&mut c, instance_id, state);
                }
                _ => self.send_spec(&mut c),
            }
        }
        self.mark_dirty();
        Ok(())
    }
}
