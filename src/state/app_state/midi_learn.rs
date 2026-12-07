//! MIDI assignments and learn

use super::*;

impl AppState {
    pub fn midi_settings(&self) -> MidiSettings {
        *self.midi.locked()
    }

    /// Channel listened to: 1–16, or `midi::OMNI`
    pub fn set_midi_channel(&self, channel: u8) {
        self.midi.locked().channel = channel.min(16);
        self.mark_dirty();
    }

    pub fn set_midi_clock(&self, on: bool) {
        self.midi.locked().clock = on;
        self.mark_dirty();
    }

    /// Make a block target follow `controller`
    pub fn learn_midi(&self, controller: u8, instance_id: usize, target: MidiTarget) -> Result<()> {
        self.effect_chain
            .locked()
            .learn_midi(controller, instance_id, target)?;
        self.mark_dirty();
        Ok(())
    }

    /// Assignment of a target of a block, if any
    pub fn midi_assign(&self, instance_id: usize, target: MidiTarget) -> Option<MidiAssign> {
        self.effect_chain.locked().midi_assign(instance_id, target)
    }

    /// Heel and toe (percent of the range) of a learned target
    pub fn set_midi_range(&self, instance_id: usize, target: MidiTarget, heel: u8, toe: u8) {
        if self
            .effect_chain
            .locked()
            .set_midi_range(instance_id, target, heel, toe)
        {
            self.mark_dirty();
        }
    }

    pub fn clear_midi(&self, instance_id: usize, target: MidiTarget) {
        if self.effect_chain.locked().clear_midi(instance_id, target) {
            self.mark_dirty();
        }
    }

    /// Apply a learned CC to the targets following it; returns the targets
    /// that changed
    pub fn midi_controller(&self, controller: u8, value: u8) -> Vec<(usize, MidiTarget)> {
        let targets = self.effect_chain.locked().midi_targets(controller);
        let mut changed = Vec::new();
        for assign in targets {
            let (instance_id, target) = (assign.instance_id, assign.target);
            let position = assign.position(value);
            let done = match target {
                MidiTarget::Bypass => self.set_block_enabled(instance_id, position >= 0.5),
                MidiTarget::Parameter(index) => self.midi_parameter(instance_id, index, position),
            };
            match done {
                Ok(true) => changed.push((instance_id, target)),
                Ok(false) => {}
                Err(e) => warn!(
                    controller,
                    error = format_args!("{e:#}"),
                    "MIDI CC not applied"
                ),
            }
        }
        changed
    }

    /// Turn a block on or off; returns whether it changed
    pub fn set_block_enabled(&self, instance_id: usize, enabled: bool) -> Result<bool> {
        let current = self
            .effect_chain
            .locked()
            .is_enabled(instance_id)
            .ok_or_else(|| anyhow!("Node {} not found", instance_id))?;
        if current == enabled {
            return Ok(false);
        }
        self.toggle_bypass(instance_id)?;
        Ok(true)
    }

    /// Set parameter `index` of a block from a CC value, over the range of
    /// the port; returns whether it changed
    /// Set a parameter to `position` (0–1) of its range; returns whether it
    /// changed
    fn midi_parameter(&self, instance_id: usize, index: usize, position: f32) -> Result<bool> {
        let (uri, current) = {
            let chain = self.effect_chain.locked();
            let uri = match chain.find(instance_id) {
                Some(ChainNode::Plugin { uri, .. }) => uri.clone(),
                _ => return Err(anyhow!("Plugin {} not found", instance_id)),
            };
            let current = chain
                .params
                .get(&instance_id)
                .and_then(|p| p.get(index))
                .copied();
            (uri, current)
        };
        let port = self
            .lv2_host
            .scanner()
            .find_by_uri(&uri)
            .and_then(|info| info.control_inputs().nth(index).cloned())
            .ok_or_else(|| anyhow!("Parameter {} not found", index))?;
        let target = if port.toggled {
            if position >= 0.5 {
                port.max
            } else {
                port.min
            }
        } else if port.enumeration && !port.scale_points.is_empty() {
            let mut values: Vec<f32> = port.scale_points.iter().map(|(_, v)| *v).collect();
            values.sort_by(f32::total_cmp);
            let last = values.len() - 1;
            values[((position.clamp(0.0, 1.0) * last as f32).round() as usize).min(last)]
        } else {
            crate::midi::scale(
                position,
                port.min,
                port.max,
                port.integer || port.enumeration,
            )
        };
        if current == Some(target) {
            return Ok(false);
        }
        self.set_parameter(instance_id, index, target)?;
        Ok(true)
    }
}
