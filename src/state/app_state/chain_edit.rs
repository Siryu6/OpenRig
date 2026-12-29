//! Editing the chain: blocks, splits, bypass, colours and parameters

use super::*;
use crate::state::ChainPlace;

impl AppState {
    /// Append a block at the end of the main chain
    pub fn add_plugin(&self, uri: &str) -> Result<usize> {
        self.insert_plugin(None, uri)
    }

    /// Add a block right after node `after` (in its split branch when it
    /// is in one), or at the end of the main chain (`None`, or a node no
    /// longer in the chain)
    pub fn insert_plugin(&self, after: Option<usize>, uri: &str) -> Result<usize> {
        let defaults = self.defaults_for(uri)?;
        let id = self.edit(|c| {
            let id = c.insert_plugin(c.place_after(after), uri, defaults)?;
            self.assign_expression(c, Some(id));
            Ok(id)
        })?;
        info!(name = %self.plugin_name(uri), id, "Block added");
        Ok(id)
    }

    /// Append an empty split at the end of the main chain
    pub fn add_split(&self, split_type: SplitType) -> Result<usize> {
        self.insert_split(None, split_type)
    }

    /// Add an empty split right after node `after`, as `insert_plugin`
    pub fn insert_split(&self, after: Option<usize>, split_type: SplitType) -> Result<usize> {
        self.edit(|c| c.insert_split(c.place_after(after), split_type))
    }

    pub fn add_plugin_to_split(&self, split_id: usize, top: bool, uri: &str) -> Result<usize> {
        let defaults = self.defaults_for(uri)?;
        self.edit(|c| {
            let id = c.add_to_split(split_id, top, uri, defaults)?;
            self.assign_expression(c, Some(id));
            Ok(id)
        })
    }

    pub fn remove_node(&self, instance_id: usize) -> Result<()> {
        // With the states as they are: undoing puts the block back as it was
        let before = self.chain_with_states();
        self.edit(|c| c.remove(instance_id))?;
        *self.removed.locked() = Some((before, self.changes.load(Ordering::Relaxed)));
        Ok(())
    }

    /// Put back the block removed last, with its settings, if nothing else
    /// changed since. False when there is nothing to undo.
    pub fn undo_remove(&self) -> Result<bool> {
        let Some((before, changes)) = self.removed.locked().take() else {
            return Ok(false);
        };
        if self.changes.load(Ordering::Relaxed) != changes {
            return Ok(false);
        }
        self.edit(|c| {
            *c = before;
            Ok(())
        })?;
        Ok(true)
    }

    /// Move a node anywhere in the chain (drag and drop in the rack)
    pub fn move_node_to(&self, instance_id: usize, place: ChainPlace) -> Result<()> {
        self.edit(|c| c.move_to(instance_id, place))
    }

    /// Colour of a block in the rack; None for the default look. Does not
    /// touch the audio chain.
    pub fn set_color(&self, instance_id: usize, color: Option<String>) {
        let mut chain = self.effect_chain.locked();
        if chain.find(instance_id).is_none() {
            return;
        }
        match color {
            Some(color) => chain.colors.insert(instance_id, color),
            None => chain.colors.remove(&instance_id),
        };
        self.mark_dirty();
    }

    /// True for a plugin whose sound rings on once its input stops (delays,
    /// reverbs): its block offers trails
    pub fn rings_out(&self, uri: &str) -> bool {
        let scanner = self.lv2_host.scanner();
        scanner.find_by_uri(uri).is_some_and(view_infer::rings_out)
    }

    /// Let a block's tail ring out once bypassed, or not. Saved with the
    /// preset only when it differs from the plugin's default (on).
    pub fn set_trails(&self, instance_id: usize, trails: bool) -> Result<()> {
        self.tweak(|c| {
            if !matches!(c.find(instance_id), Some(ChainNode::Plugin { .. })) {
                return Err(anyhow!("Node {} is not a block", instance_id));
            }
            if trails {
                c.trails.remove(&instance_id);
            } else {
                c.trails.insert(instance_id, false);
            }
            Ok((
                (),
                ChainCommand::SetTrails {
                    instance_id,
                    trails,
                },
            ))
        })
    }

    /// Toggle bypass of a plugin or split; returns true if now bypassed
    pub fn toggle_bypass(&self, instance_id: usize) -> Result<bool> {
        self.tweak(|c| {
            let enabled = !c
                .is_enabled(instance_id)
                .ok_or_else(|| anyhow!("Node {} not found", instance_id))?;
            c.set_enabled(instance_id, enabled)?;
            Ok((
                !enabled,
                ChainCommand::SetEnabled {
                    instance_id,
                    enabled,
                },
            ))
        })
    }

    pub fn toggle_split_ab(&self, split_id: usize) -> Result<bool> {
        self.tweak(|c| {
            let select_a = c.toggle_split_ab(split_id)?;
            Ok((
                select_a,
                ChainCommand::SetSplitAb {
                    instance_id: split_id,
                    select_a,
                },
            ))
        })
    }

    pub fn set_split_type(&self, split_id: usize, kind: SplitType) -> Result<()> {
        self.edit(|c| c.set_split_type(split_id, kind))
    }

    pub fn set_split_mix(&self, split_id: usize, ratio: f32) -> Result<f32> {
        self.tweak(|c| {
            let ratio = c.set_split_mix(split_id, ratio)?;
            Ok((
                ratio,
                ChainCommand::SetSplitMix {
                    instance_id: split_id,
                    ratio,
                },
            ))
        })
    }

    /// Feed branch `branch` (0 top, 1 bottom) of a split with an input of
    /// the interface (0 = the first), or with the signal reaching the split
    /// (None): a live change, faded out and in
    pub fn set_split_input(
        &self,
        split_id: usize,
        branch: usize,
        input: Option<usize>,
    ) -> Result<()> {
        self.tweak(|c| {
            c.set_split_input(split_id, branch, input)?;
            Ok((
                (),
                ChainCommand::SetSplitInput {
                    instance_id: split_id,
                    branch,
                    input,
                },
            ))
        })
    }

    /// Place the branches of a Mix split between left and right. Panning
    /// changes how the chain is routed (stereo after the split), so turning
    /// it on or off rebuilds the chain (returns true); moving it is a live
    /// command.
    pub fn set_split_pan(&self, split_id: usize, pan: [f32; 2]) -> Result<([f32; 2], bool)> {
        let mut chain = self.effect_chain.locked();
        let (pan, was) = chain.set_split_pan(split_id, pan)?;
        let now = matches!(
            chain.find(split_id),
            Some(ChainNode::Split { split_type, .. })
                if crate::plugins::chain::is_panned(*split_type, pan)
        );
        let rebuild = chain.stereo_mode && was != now;
        if rebuild {
            self.send_spec(&mut chain);
        } else {
            self.send_command(ChainCommand::SetSplitPan {
                instance_id: split_id,
                pan,
            });
        }
        self.mark_dirty();
        Ok((pan, rebuild))
    }

    /// Set a plugin parameter (clamped to the port range); returns the value
    pub fn set_parameter(&self, instance_id: usize, index: usize, value: f32) -> Result<f32> {
        self.tweak(|c| {
            let value = match c.find(instance_id) {
                Some(ChainNode::Plugin { uri, .. }) => {
                    let port = self
                        .lv2_host
                        .scanner()
                        .find_by_uri(uri)
                        .and_then(|info| info.control_inputs().nth(index).cloned());
                    match port {
                        Some(p) => value.clamp(p.min.min(p.max), p.max.max(p.min)),
                        None => value,
                    }
                }
                _ => return Err(anyhow!("Plugin {} not found", instance_id)),
            };
            c.set_parameter(instance_id, index, value)?;
            Ok((
                value,
                ChainCommand::SetParameter {
                    instance_id,
                    index,
                    value,
                },
            ))
        })
    }

    /// Mono (both outputs play the same) or stereo outputs; rebuilds the
    /// audio chain
    pub fn set_stereo_mode(&self, stereo: bool) {
        let _ = self.edit(|c| {
            c.stereo_mode = stereo;
            Ok(())
        });
    }

    // === Scenes within the preset ===
}
