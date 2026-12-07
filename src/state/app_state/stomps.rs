//! Stomp switches

use super::*;

/// Stomp switches a block can be assigned to (bounds an index from the UI)
const MAX_STOMP_SWITCHES: usize = 64;

impl AppState {
    /// Block toggled by stomp switch `slot`: the one assigned to it, else
    /// the n-th block not assigned to another switch
    pub fn stomp_target(&self, slot: usize) -> Option<usize> {
        self.effect_chain.locked().stomp_target(slot)
    }

    /// Change stomp switch `slot` with `f`, then drop the switches left as
    /// they are by default
    fn edit_stomp(&self, slot: usize, f: impl FnOnce(&mut Stomp)) -> Result<()> {
        if slot >= MAX_STOMP_SWITCHES {
            return Err(anyhow!("No stomp switch {}", slot.saturating_add(1)));
        }
        let mut chain = self.effect_chain.locked();
        if chain.stomps.len() <= slot {
            chain.stomps.resize(slot + 1, Stomp::default());
        }
        if let Some(stomp) = chain.stomps.get_mut(slot) {
            f(stomp);
        }
        while chain.stomps.last().is_some_and(Stomp::is_default) {
            chain.stomps.pop();
        }
        self.mark_dirty();
        Ok(())
    }

    /// Assign a block to stomp switch `slot` (None: back to automatic), and
    /// the switch of its plugin it plays (port symbol of a toggle; None: the
    /// block on and off). The switch stays momentary or latching.
    pub fn assign_stomp(
        &self,
        slot: usize,
        instance_id: Option<usize>,
        param: Option<&str>,
    ) -> Result<()> {
        if let Some(id) = instance_id {
            if self.effect_chain.locked().find(id).is_none() {
                return Err(anyhow!("Node {} not found", id));
            }
            if let Some(symbol) = param {
                self.stomp_switch(id, symbol)?;
            }
        }
        self.edit_stomp(slot, |stomp| {
            stomp.block = instance_id;
            stomp.mode.param = param.filter(|_| instance_id.is_some()).map(str::to_string);
        })
    }

    /// Make stomp switch `slot` momentary (on while held) or latching
    pub fn set_stomp_momentary(&self, slot: usize, momentary: bool) -> Result<()> {
        self.edit_stomp(slot, |stomp| stomp.mode.momentary = momentary)
    }

    /// Block of stomp switch `slot` and how the switch plays it
    pub fn stomp(&self, slot: usize) -> Option<(usize, StompMode)> {
        self.effect_chain.locked().stomp(slot)
    }

    /// Position and port of the switch (toggle parameter) `symbol` of a
    /// block
    pub fn stomp_switch(&self, instance_id: usize, symbol: &str) -> Result<(usize, PortInfo)> {
        let uri = match self.effect_chain.locked().find(instance_id) {
            Some(ChainNode::Plugin { uri, .. }) => uri.clone(),
            _ => return Err(anyhow!("Plugin {} not found", instance_id)),
        };
        self.lv2_host
            .scanner()
            .find_by_uri(&uri)
            .and_then(|info| {
                info.control_inputs()
                    .enumerate()
                    .find(|(_, p)| p.toggled && p.symbol == symbol)
                    .map(|(index, p)| (index, p.clone()))
            })
            .ok_or_else(|| anyhow!("No switch {} on block {}", symbol, instance_id))
    }

    /// A press of stomp switch `slot`: flips its block or its plugin's
    /// switch. A momentary switch says what its release undoes.
    pub fn press_stomp(&self, slot: usize) -> Result<Pressed> {
        let (instance_id, mode) = self
            .stomp(slot)
            .ok_or_else(|| anyhow!("No block on switch {}", slot.saturating_add(1)))?;
        let (target, before, after) = match mode.param.as_deref() {
            None => {
                let bypassed = self.toggle_bypass(instance_id)?;
                let after = if bypassed { 0.0 } else { 1.0 };
                (MidiTarget::Bypass, 1.0 - after, after)
            }
            Some(symbol) => {
                let (index, port) = self.stomp_switch(instance_id, symbol)?;
                let (min, max) = (port.min, port.max);
                let before = self
                    .effect_chain
                    .locked()
                    .params
                    .get(&instance_id)
                    .and_then(|p| p.get(index))
                    .copied()
                    .unwrap_or(min);
                let after = if before > (min + max) / 2.0 { min } else { max };
                let after = self.set_parameter(instance_id, index, after)?;
                (MidiTarget::Parameter(index), before, after)
            }
        };
        let on = match target {
            MidiTarget::Bypass => after > 0.5,
            MidiTarget::Parameter(_) => after > before,
        };
        Ok(Pressed {
            instance_id,
            target,
            on,
            held: mode.momentary.then_some(Held {
                instance_id,
                target,
                before,
                after,
                load: self.loads.load(Ordering::Relaxed),
            }),
        })
    }

    /// The release of a momentary switch: puts back what its press changed,
    /// unless something else (a scene, a preset, a touch) changed it since.
    /// Returns what it put back.
    pub fn release_stomp(&self, held: Held) -> Result<Option<Held>> {
        if held.load != self.loads.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let current = {
            let chain = self.effect_chain.locked();
            match held.target {
                MidiTarget::Bypass => {
                    chain
                        .is_enabled(held.instance_id)
                        .map(|on| if on { 1.0 } else { 0.0 })
                }
                MidiTarget::Parameter(index) => chain
                    .params
                    .get(&held.instance_id)
                    .and_then(|p| p.get(index))
                    .copied(),
            }
        };
        if current != Some(held.after) {
            return Ok(None);
        }
        match held.target {
            MidiTarget::Bypass => {
                self.set_block_enabled(held.instance_id, held.before > 0.5)?;
            }
            MidiTarget::Parameter(index) => {
                self.set_parameter(held.instance_id, index, held.before)?;
            }
        }
        Ok(Some(held))
    }

    // === MIDI ===
}
