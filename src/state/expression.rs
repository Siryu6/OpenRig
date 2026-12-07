//! The expression pedal. As floor units assign their first expression
//! pedal to a wah or a volume block when it is added (Helix's EXP 1), the
//! CC set as the expression pedal in Settings → MIDI drives the control of
//! a block that states it is a pedal (`openrig:pedalPosition`, see
//! [`PEDAL_ROLES`]): when the block is added, and when a preset is loaded
//! with that control following no controller. It is then a learned CC like
//! any other, saved with the preset, with its heel / toe range.
//!
//! A block can also switch itself with the pedal (auto on / off, as
//! Helix's wah auto-engage): on as soon as the pedal leaves the heel, off
//! once it rests heel down for [`REST`]. This runs where learned CCs are
//! applied (the UI thread): the block is switched by the same live command
//! as a footswitch, nothing runs on the audio thread.
//!
//! [`PEDAL_ROLES`]: crate::plugins::scanner::PEDAL_ROLES

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::chain_state::EffectChainState;
use crate::audio::split_chain::walk;
use crate::audio::ChainNode;
use crate::midi::{MidiAssign, MidiTarget};

/// CC values that count as heel down: pedals rarely send a clean 0
pub const HEEL_ZONE: u8 = 3;
/// Time heel down before an auto on / off block switches off
pub const REST: Duration = Duration::from_millis(500);

/// Expression pedal settings of a block, saved with the preset
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BlockPedal {
    /// On when the pedal moves, off once it rests heel down
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto_engage: bool,
    /// The user cleared the pedal's controller: the expression pedal is
    /// not assigned to it again
    #[serde(default, skip_serializing_if = "is_false")]
    pub unassigned: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl BlockPedal {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl EffectChainState {
    /// Expression pedal settings of a block
    pub fn pedal(&self, instance_id: usize) -> BlockPedal {
        self.pedals.get(&instance_id).copied().unwrap_or_default()
    }

    /// Change the expression pedal settings of a block (kept only when not
    /// the default); returns whether they changed
    pub fn update_pedal(&mut self, instance_id: usize, f: impl FnOnce(&mut BlockPedal)) -> bool {
        let before = self.pedal(instance_id);
        let mut pedal = before;
        f(&mut pedal);
        if pedal.is_default() {
            self.pedals.remove(&instance_id);
        } else {
            self.pedals.insert(instance_id, pedal);
        }
        pedal != before
    }

    /// Assign `controller` to the pedal control of the blocks that have one
    /// following no controller (`pedal_parameter`: the position of a
    /// plugin's pedal control, by URI), unless the user cleared it; `only`:
    /// just that block. Returns the blocks assigned.
    pub fn assign_expression(
        &mut self,
        controller: u8,
        only: Option<usize>,
        pedal_parameter: impl Fn(&str) -> Option<usize>,
    ) -> Vec<usize> {
        let candidates: Vec<(usize, usize)> = walk(&self.nodes)
            .filter_map(|node| match node {
                ChainNode::Plugin {
                    instance_id, uri, ..
                } if only.is_none_or(|id| id == *instance_id) => {
                    Some((*instance_id, pedal_parameter(uri)?))
                }
                _ => None,
            })
            .collect();
        let mut assigned = Vec::new();
        for (instance_id, index) in candidates {
            let target = MidiTarget::Parameter(index);
            if self.pedal(instance_id).unassigned || self.midi_assign(instance_id, target).is_some()
            {
                continue;
            }
            self.midi
                .push(MidiAssign::new(controller, instance_id, target));
            assigned.push(instance_id);
        }
        assigned
    }

    /// The expression pedal moved from CC `from` to CC `to`: the pedal
    /// controls following `from` follow `to`, their range kept. Returns
    /// whether any moved.
    pub fn move_expression(
        &mut self,
        from: u8,
        to: u8,
        pedal_parameter: impl Fn(&str) -> Option<usize>,
    ) -> bool {
        let pedals: Vec<(usize, MidiTarget)> = walk(&self.nodes)
            .filter_map(|node| match node {
                ChainNode::Plugin {
                    instance_id, uri, ..
                } => Some((*instance_id, MidiTarget::Parameter(pedal_parameter(uri)?))),
                _ => None,
            })
            .collect();
        let mut moved = false;
        for assign in &mut self.midi {
            if assign.controller == from && pedals.contains(&(assign.instance_id, assign.target)) {
                assign.controller = to;
                moved = true;
            }
        }
        moved
    }
}

/// Auto on / off of one block, from the CC values of its pedal
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AutoEngage {
    /// Since when the pedal is heel down
    heel_since: Option<Instant>,
}

impl AutoEngage {
    /// The pedal sent `value`: Some(true) when the block should be on
    /// (the pedal is off the heel)
    pub fn moved(&mut self, value: u8, now: Instant) -> Option<bool> {
        if value > HEEL_ZONE {
            self.heel_since = None;
            return Some(true);
        }
        self.heel_since.get_or_insert(now);
        None
    }

    /// Some(false) once, when the pedal has rested heel down for [`REST`]
    pub fn poll(&mut self, now: Instant) -> Option<bool> {
        let since = self.heel_since?;
        if now.saturating_duration_since(since) < REST {
            return None;
        }
        self.heel_since = None;
        Some(false)
    }
}

/// Auto on / off of the blocks whose pedal moved, by instance id
#[derive(Debug, Default)]
pub struct AutoEngages(HashMap<usize, AutoEngage>);

impl AutoEngages {
    /// The pedal of block `instance_id` sent `value` (see
    /// [`AutoEngage::moved`])
    pub fn moved(&mut self, instance_id: usize, value: u8, now: Instant) -> Option<bool> {
        self.0.entry(instance_id).or_default().moved(value, now)
    }

    /// Blocks whose pedal has now rested heel down long enough: to switch
    /// off
    pub fn rested(&mut self, now: Instant) -> Vec<usize> {
        let rested = self
            .0
            .iter_mut()
            .filter_map(|(&id, engage)| (engage.poll(now) == Some(false)).then_some(id))
            .collect();
        self.0.retain(|_, engage| engage.heel_since.is_some());
        rested
    }

    /// Forget every block (another chain was loaded)
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Forget a block (its auto on / off was turned off)
    pub fn forget(&mut self, instance_id: usize) {
        self.0.remove(&instance_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAH: &str = "urn:test:wah";
    const DRIVE: &str = "urn:test:drive";

    fn plugin(instance_id: usize, uri: &str) -> ChainNode {
        ChainNode::Plugin {
            instance_id,
            uri: uri.into(),
            enabled: true,
            num_inputs: 1,
            num_outputs: 1,
        }
    }

    /// A wah (pedal: its control 2), a drive (no pedal), another wah
    fn chain() -> EffectChainState {
        EffectChainState {
            nodes: vec![plugin(1, WAH), plugin(2, DRIVE), plugin(3, WAH)],
            ..Default::default()
        }
    }

    fn pedal_parameter(uri: &str) -> Option<usize> {
        (uri == WAH).then_some(2)
    }

    #[test]
    fn the_expression_pedal_goes_to_pedal_controls_following_nothing() {
        let mut c = chain();
        // Block 3's pedal already follows another CC: kept
        c.learn_midi(7, 3, MidiTarget::Parameter(2)).unwrap();
        assert_eq!(c.assign_expression(1, None, pedal_parameter), vec![1]);
        assert_eq!(c.midi_controller(1, MidiTarget::Parameter(2)), Some(1));
        let assign = c.midi_assign(1, MidiTarget::Parameter(2)).unwrap();
        assert_eq!((assign.heel, assign.toe), (0, 100));
        assert_eq!(c.midi_controller(3, MidiTarget::Parameter(2)), Some(7));
        assert_eq!(c.midi_controller(2, MidiTarget::Parameter(2)), None);
        // Done twice, nothing more
        assert!(c.assign_expression(1, None, pedal_parameter).is_empty());
        assert_eq!(c.midi.len(), 2);
    }

    #[test]
    fn one_block_only_and_cleared_pedals_are_left_alone() {
        let mut c = chain();
        assert!(c.update_pedal(1, |p| p.unassigned = true));
        assert!(c.assign_expression(2, Some(1), pedal_parameter).is_empty());
        assert!(c.assign_expression(2, Some(2), pedal_parameter).is_empty());
        assert_eq!(c.assign_expression(2, None, pedal_parameter), vec![3]);
        assert_eq!(c.midi_controller(1, MidiTarget::Parameter(2)), None);
    }

    #[test]
    fn moving_the_expression_pedal_moves_its_pedal_controls_only() {
        let mut c = chain();
        c.assign_expression(1, None, pedal_parameter);
        c.learn_midi(1, 2, MidiTarget::Parameter(0)).unwrap();
        assert!(c.set_midi_range(1, MidiTarget::Parameter(2), 20, 80));
        assert!(c.move_expression(1, 2, pedal_parameter));
        let assign = c.midi_assign(1, MidiTarget::Parameter(2)).unwrap();
        assert_eq!((assign.controller, assign.heel, assign.toe), (2, 20, 80));
        assert_eq!(c.midi_controller(3, MidiTarget::Parameter(2)), Some(2));
        // A control learned on that CC that is not a pedal stays
        assert_eq!(c.midi_controller(2, MidiTarget::Parameter(0)), Some(1));
        assert!(!c.move_expression(1, 2, pedal_parameter));
    }

    #[test]
    fn block_pedal_settings_are_kept_only_when_set() {
        let mut c = chain();
        assert!(c.update_pedal(1, |p| p.auto_engage = true));
        assert!(!c.update_pedal(1, |p| p.auto_engage = true));
        assert!(c.pedal(1).auto_engage);
        assert!(c.update_pedal(1, |p| p.auto_engage = false));
        assert!(c.pedals.is_empty());
        let json = serde_json::to_string(&BlockPedal {
            auto_engage: true,
            unassigned: false,
        })
        .unwrap();
        assert_eq!(json, r#"{"auto_engage":true}"#);
    }

    #[test]
    fn auto_engage_turns_on_off_the_heel_and_off_after_resting() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut e = AutoEngage::default();
        // Heel down: nothing yet, then off after REST
        assert_eq!(e.moved(0, t0), None);
        assert_eq!(e.poll(ms(499)), None);
        assert_eq!(e.poll(ms(500)), Some(false));
        assert_eq!(e.poll(ms(2000)), None, "switched off once");
        // Off the heel: on, at once
        assert_eq!(e.moved(HEEL_ZONE + 1, ms(2100)), Some(true));
        assert_eq!(e.moved(127, ms(2110)), Some(true));
        assert_eq!(e.poll(ms(5000)), None, "never off while away from the heel");
        // Back to the heel, the values within the heel zone keep the rest
        // going from the first one
        assert_eq!(e.moved(2, ms(6000)), None);
        assert_eq!(e.moved(0, ms(6300)), None);
        assert_eq!(e.poll(ms(6400)), None);
        // Leaving the heel before the rest is over keeps the block on
        assert_eq!(e.moved(40, ms(6450)), Some(true));
        assert_eq!(e.poll(ms(7000)), None);
        assert_eq!(e.moved(0, ms(7000)), None);
        assert_eq!(e.poll(ms(7500)), Some(false));
    }

    #[test]
    fn rested_blocks_are_told_once_and_forgotten() {
        let t0 = Instant::now();
        let mut e = AutoEngages::default();
        assert_eq!(e.moved(1, 0, t0), None);
        assert_eq!(e.moved(2, 90, t0), Some(true));
        assert!(e.rested(t0 + Duration::from_millis(100)).is_empty());
        assert_eq!(e.rested(t0 + REST), vec![1]);
        assert!(e.rested(t0 + REST * 4).is_empty());
        assert!(e.0.is_empty());
        e.moved(3, 0, t0);
        e.forget(3);
        assert!(e.rested(t0 + REST).is_empty());
    }
}
