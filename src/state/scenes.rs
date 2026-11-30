//! Scenes within a preset (Helix "snapshots", Quad Cortex "scenes"): the
//! on/off state of the blocks, their knobs and the split settings, recalled
//! with live commands. The chain is not rebuilt, so nothing drops out and
//! delay and reverb tails ring on across the switch.
//!
//! The slot of the current scene holds it as last stored; the live chain
//! is the scene as it sounds now, edits included. What leaving a scene
//! does with those edits is a setting ([`SceneEdits`]): stored in the slot
//! (Keep), or dropped so that the scene comes back as stored (Discard).
//! Saving the preset stores the current scene first, as it sounds. An
//! empty slot starts as a copy of the scene left, edits included.

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

use super::app_state::find_in_mut;
use super::stomp::{Stomp, StompMode};
use super::EffectChainState;
use crate::audio::split_chain::walk;
use crate::audio::ChainNode;
use crate::plugins::chain::is_panned;
use crate::plugins::ChainCommand;
use crate::presets::{SceneSnapshot, SplitSnapshot};

/// Scenes per preset (one per footswitch on two rows of four)
pub const SCENE_COUNT: usize = 8;
/// More changes than this rebuild the chain rather than flood the queue
/// (scene recalls, block settings)
pub(crate) const MAX_COMMANDS: usize = 512;

/// What recalling a scene asks of the audio chain
#[derive(Debug, Default)]
pub struct SceneSwitch {
    pub commands: Vec<ChainCommand>,
    /// Routing changed (a split panned on or off): rebuild instead
    pub rebuild: bool,
}

/// What leaving a scene does with the changes made while playing it
/// (stomps, knobs, split settings)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SceneEdits {
    /// Stored in the scene: the current scene is always being edited
    #[default]
    Keep,
    /// Dropped: every scene comes back as it was saved
    Discard,
}

impl SceneEdits {
    pub fn name(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Discard => "discard",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Keep, Self::Discard]
            .into_iter()
            .find(|e| e.name() == name)
    }
}

pub fn default_scene_name(slot: usize) -> String {
    format!("Scene {}", slot.saturating_add(1))
}

/// Turn a block on or off as the scene has it (`on`; unchanged when the
/// scene does not know it), with the command for the audio chain
fn set_enabled(
    enabled: &mut bool,
    on: Option<&bool>,
    instance_id: usize,
    switch: &mut SceneSwitch,
) {
    if let Some(&on) = on {
        if *enabled != on {
            *enabled = on;
            switch.commands.push(ChainCommand::SetEnabled {
                instance_id,
                enabled: on,
            });
        }
    }
}

impl EffectChainState {
    /// The live state of the chain, as a scene
    pub fn capture_scene(&self, name: String) -> SceneSnapshot {
        let mut scene = SceneSnapshot {
            name,
            ..Default::default()
        };
        for node in walk(&self.nodes) {
            let id = node.instance_id();
            match node {
                ChainNode::Plugin { enabled, .. } => {
                    scene.enabled.insert(id, *enabled);
                    if let Some(values) = self.params.get(&id) {
                        scene.params.insert(id, values.clone());
                    }
                    if let Some(values) = self.held_values.get(&id) {
                        scene.params_by_symbol.insert(id, values.clone());
                    }
                }
                ChainNode::Split {
                    enabled,
                    ab_select_a,
                    mix_ratio,
                    pan,
                    ..
                } => {
                    scene.enabled.insert(id, *enabled);
                    scene.splits.insert(
                        id,
                        SplitSnapshot {
                            select_a: *ab_select_a,
                            mix: *mix_ratio,
                            pan: *pan,
                        },
                    );
                }
            }
        }
        scene
    }

    /// Name of scene `slot`
    pub fn scene_name(&self, slot: usize) -> String {
        match self.scenes.get(slot) {
            Some(Some(scene)) if !scene.name.trim().is_empty() => scene.name.clone(),
            _ => default_scene_name(slot),
        }
    }

    /// True if scene `slot` holds something (the current one always does)
    pub fn scene_used(&self, slot: usize) -> bool {
        slot == self.scene || matches!(self.scenes.get(slot), Some(Some(_)))
    }

    pub fn rename_scene(&mut self, slot: usize, name: &str) -> Result<()> {
        if slot >= SCENE_COUNT {
            return Err(anyhow!("No scene {}", slot.saturating_add(1)));
        }
        if self.scenes.len() < SCENE_COUNT {
            self.scenes.resize(SCENE_COUNT, None);
        }
        let name = name.trim();
        let name = if name.is_empty() {
            default_scene_name(slot)
        } else {
            name.to_string()
        };
        match &mut self.scenes[slot] {
            Some(scene) => scene.name = name,
            // Nothing stored yet: filled on its first visit, or when left
            empty => {
                *empty = Some(SceneSnapshot {
                    name,
                    ..Default::default()
                })
            }
        }
        Ok(())
    }

    /// Store the live state in the current slot: the scene becomes what
    /// it sounds like now
    pub fn store_scene(&mut self) {
        if self.scenes.len() < SCENE_COUNT {
            self.scenes.resize(SCENE_COUNT, None);
        }
        // `scene` is public: keep it a slot
        self.scene = self.scene.min(SCENE_COUNT - 1);
        let name = self.scene_name(self.scene);
        self.scenes[self.scene] = Some(self.capture_scene(name));
    }

    /// True if scene `slot` was stored (not only named, or never used)
    fn scene_stored(&self, slot: usize) -> bool {
        matches!(self.scenes.get(slot), Some(Some(s)) if !s.enabled.is_empty())
    }

    /// Store the current scene unless it already was: a chain just loaded
    /// keeps the scene it plays as its saved state
    pub(super) fn store_scene_once(&mut self) {
        if !self.scene_stored(self.scene) {
            self.store_scene();
        }
    }

    /// True if scenes were never used: the live chain says it all
    fn scenes_unused(&self) -> bool {
        self.scene == 0
            && self
                .scenes
                .iter()
                .enumerate()
                .all(|(slot, scene)| match scene {
                    None => true,
                    // Scene 1 stored when the chain was loaded, never renamed
                    Some(_) => slot == 0 && self.scene_name(0) == default_scene_name(0),
                })
    }

    /// Scenes as they sound: the current one as heard now, blocks that are
    /// gone left out. Empty if scenes were never used.
    pub fn saved_scenes(&self) -> Vec<Option<SceneSnapshot>> {
        if self.scenes_unused() {
            return Vec::new();
        }
        self.heard_scenes()
    }

    /// Every slot, the current scene as heard now, blocks that are gone
    /// left out
    pub(super) fn heard_scenes(&self) -> Vec<Option<SceneSnapshot>> {
        let mut scenes = self.scenes.clone();
        scenes.resize(SCENE_COUNT, None);
        if let Some(current) = scenes.get_mut(self.scene) {
            *current = Some(self.capture_scene(self.scene_name(self.scene)));
        }
        self.without_gone_blocks(scenes)
    }

    /// Scenes as stored (the current one without the edits made since),
    /// blocks that are gone left out: what a session keeps
    pub fn stored_scenes(&self) -> Vec<Option<SceneSnapshot>> {
        self.without_gone_blocks(self.scenes.clone())
    }

    fn without_gone_blocks(
        &self,
        mut scenes: Vec<Option<SceneSnapshot>>,
    ) -> Vec<Option<SceneSnapshot>> {
        let ids: Vec<usize> = walk(&self.nodes).map(ChainNode::instance_id).collect();
        for scene in scenes.iter_mut().flatten() {
            scene.enabled.retain(|id, _| ids.contains(id));
            scene.params.retain(|id, _| ids.contains(id));
            scene.params_by_symbol.retain(|id, _| ids.contains(id));
            scene.splits.retain(|id, _| ids.contains(id));
        }
        scenes
    }

    /// True if the live chain differs from `scene` (None: a scene not
    /// saved at all): recalling it would change something
    pub fn differs_from(&self, scene: Option<&SceneSnapshot>) -> bool {
        match scene.filter(|s| !s.enabled.is_empty()) {
            Some(scene) => !self.clone().recall(scene).commands.is_empty(),
            None => !self.nodes.is_empty(),
        }
    }

    /// Recall scene `slot`: the chain takes its state, and the commands that
    /// bring the audio chain there are returned. `edits` says what becomes
    /// of the changes made to the scene left. Blocks the scene does not
    /// know (added since) keep their state.
    pub fn select_scene(&mut self, slot: usize, edits: SceneEdits) -> Result<SceneSwitch> {
        if slot >= SCENE_COUNT {
            return Err(anyhow!("No scene {}", slot.saturating_add(1)));
        }
        match edits {
            SceneEdits::Keep => self.store_scene(),
            // Dropped, unless the scene left was never stored
            SceneEdits::Discard => self.store_scene_once(),
        }
        self.scene = slot;
        let Some(target) = self.scenes[slot].clone().filter(|s| !s.enabled.is_empty()) else {
            // First visit: a copy of the scene left, as heard
            let name = self.scene_name(slot);
            self.scenes[slot] = Some(self.capture_scene(name));
            return Ok(SceneSwitch::default());
        };
        Ok(self.recall(&target))
    }

    /// Bring the live chain to `target`; the commands that do it for the
    /// audio chain
    fn recall(&mut self, target: &SceneSnapshot) -> SceneSwitch {
        let mut switch = SceneSwitch::default();
        let ids: Vec<usize> = walk(&self.nodes).map(ChainNode::instance_id).collect();
        let stereo = self.stereo_mode;
        for id in ids {
            let params = self.params.get_mut(&id);
            let Some(node) = find_in_mut(&mut self.nodes, id) else {
                continue;
            };
            let instance_id = node.instance_id();
            match node {
                ChainNode::Plugin { enabled, .. } => {
                    set_enabled(enabled, target.enabled.get(&id), instance_id, &mut switch);
                    if let (Some(values), Some(wanted)) = (params, target.params.get(&id)) {
                        for (index, (value, wanted)) in values.iter_mut().zip(wanted).enumerate() {
                            if value != wanted {
                                *value = *wanted;
                                switch.commands.push(ChainCommand::SetParameter {
                                    instance_id,
                                    index,
                                    value: *wanted,
                                });
                            }
                        }
                    }
                }
                ChainNode::Split {
                    enabled,
                    split_type,
                    ab_select_a,
                    mix_ratio,
                    pan,
                    ..
                } => {
                    set_enabled(enabled, target.enabled.get(&id), instance_id, &mut switch);
                    let Some(wanted) = target.splits.get(&id) else {
                        continue;
                    };
                    if *ab_select_a != wanted.select_a {
                        *ab_select_a = wanted.select_a;
                        switch.commands.push(ChainCommand::SetSplitAb {
                            instance_id,
                            select_a: wanted.select_a,
                        });
                    }
                    if *mix_ratio != wanted.mix {
                        *mix_ratio = wanted.mix;
                        switch.commands.push(ChainCommand::SetSplitMix {
                            instance_id,
                            ratio: wanted.mix,
                        });
                    }
                    if *pan != wanted.pan {
                        let was = is_panned(*split_type, *pan);
                        *pan = wanted.pan;
                        switch.rebuild |= stereo && was != is_panned(*split_type, *pan);
                        switch.commands.push(ChainCommand::SetSplitPan {
                            instance_id,
                            pan: wanted.pan,
                        });
                    }
                }
            }
        }
        if switch.commands.len() > MAX_COMMANDS {
            switch.rebuild = true;
        }
        switch
    }

    /// Block of stomp switch `slot`: the one assigned to it, else the n-th
    /// of the blocks no switch is assigned to
    pub fn stomp_target(&self, slot: usize) -> Option<usize> {
        let exists = |id: &usize| self.find(*id).is_some();
        let assigned = |s: &Stomp| s.block.filter(exists);
        if let Some(id) = self.stomps.get(slot).and_then(assigned) {
            return Some(id);
        }
        let taken: Vec<usize> = self.stomps.iter().filter_map(assigned).collect();
        // Automatic switches take the free blocks in order
        let automatic = (0..slot)
            .filter(|s| self.stomps.get(*s).and_then(assigned).is_none())
            .count();
        self.plugins()
            .into_iter()
            .map(ChainNode::instance_id)
            .filter(|id| !taken.contains(id))
            .nth(automatic)
    }

    /// Block of stomp switch `slot` and how the switch plays it. A switch
    /// of the plugin is only kept on the block it was chosen on: on an
    /// automatic block the switch turns it on and off.
    pub fn stomp(&self, slot: usize) -> Option<(usize, StompMode)> {
        let block = self.stomp_target(slot)?;
        let stomp = self.stomps.get(slot).cloned().unwrap_or_default();
        let mut mode = stomp.mode;
        if stomp.block != Some(block) {
            mode.param = None;
        }
        Some((block, mode))
    }

    /// Set every parameter that follows the tempo to `bpm`, in the live
    /// chain and in every scene (the tempo is the preset's, not a scene's:
    /// recalling a scene must not bring an old tempo back); the commands for
    /// the audio chain
    pub fn apply_tempo(
        &mut self,
        bpm: f32,
        tempo_params: impl Fn(&str) -> Vec<usize>,
    ) -> Vec<ChainCommand> {
        self.bpm = bpm;
        let plugins: Vec<(usize, String)> = self
            .plugins()
            .into_iter()
            .filter_map(|n| match n {
                ChainNode::Plugin {
                    instance_id, uri, ..
                } => Some((*instance_id, uri.clone())),
                _ => None,
            })
            .collect();
        let mut commands = Vec::new();
        for (instance_id, uri) in plugins {
            let indexes = tempo_params(&uri);
            for scene in self.scenes.iter_mut().flatten() {
                if let Some(values) = scene.params.get_mut(&instance_id) {
                    for index in &indexes {
                        if let Some(value) = values.get_mut(*index) {
                            *value = bpm;
                        }
                    }
                }
            }
            let Some(values) = self.params.get_mut(&instance_id) else {
                continue;
            };
            for index in indexes {
                if let Some(value) = values.get_mut(index) {
                    if *value != bpm {
                        *value = bpm;
                        commands.push(ChainCommand::SetParameter {
                            instance_id,
                            index,
                            value: bpm,
                        });
                    }
                }
            }
        }
        commands
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::SplitType;

    fn chain() -> EffectChainState {
        let mut chain = EffectChainState::new();
        chain.add_plugin("urn:a", vec![0.5, 1.0]);
        let split = chain.add_split(SplitType::Mix);
        chain.add_to_split(split, true, "urn:b", vec![0.0]).unwrap();
        chain
    }

    #[test]
    fn scenes_recall_bypass_knobs_and_splits_live() {
        let mut chain = chain();
        // Scene 2 starts as a copy of scene 1, then is edited
        assert!(chain
            .select_scene(1, SceneEdits::Keep)
            .unwrap()
            .commands
            .is_empty());
        chain.set_enabled(0, false).unwrap();
        chain.set_parameter(0, 1, 0.25).unwrap();
        chain.set_split_mix(1, 0.8).unwrap();

        let back = chain.select_scene(0, SceneEdits::Keep).unwrap();
        assert!(!back.rebuild);
        assert_eq!(back.commands.len(), 3);
        assert_eq!(chain.is_enabled(0), Some(true));
        assert_eq!(chain.parameters(0), &[0.5, 1.0]);

        // Scene 2 kept its edits
        let again = chain.select_scene(1, SceneEdits::Keep).unwrap();
        assert_eq!(again.commands.len(), 3);
        assert_eq!(chain.is_enabled(0), Some(false));
        assert_eq!(chain.parameters(0), &[0.5, 0.25]);
        assert_eq!(chain.scene, 1);
        assert!(chain.select_scene(SCENE_COUNT, SceneEdits::Keep).is_err());
    }

    #[test]
    fn panning_on_in_stereo_rebuilds() {
        let mut chain = chain();
        chain.stereo_mode = true;
        chain.select_scene(1, SceneEdits::Keep).unwrap();
        chain.set_split_pan(1, [-1.0, 1.0]).unwrap();
        assert!(chain.select_scene(0, SceneEdits::Keep).unwrap().rebuild);
    }

    #[test]
    fn scenes_are_named_and_saved_without_removed_blocks() {
        let mut chain = chain();
        assert!(chain.saved_scenes().is_empty());
        chain.rename_scene(2, " Solo ").unwrap();
        assert_eq!(chain.scene_name(2), "Solo");
        assert_eq!(chain.scene_name(3), "Scene 4");
        // Renamed but never visited: filled on its first visit
        assert!(chain
            .select_scene(2, SceneEdits::Keep)
            .unwrap()
            .commands
            .is_empty());
        assert_eq!(chain.scene_name(2), "Solo");

        chain.remove(0).unwrap();
        let saved = chain.saved_scenes();
        assert_eq!(saved.len(), SCENE_COUNT);
        assert!(saved
            .iter()
            .flatten()
            .all(|s| !s.enabled.contains_key(&0) && !s.params.contains_key(&0)));
        assert!(saved[2].is_some() && saved[0].is_some() && saved[5].is_none());
    }

    #[test]
    fn stomp_switches_take_assigned_then_free_blocks() {
        let mut chain = chain();
        chain.add_plugin("urn:c", vec![]);
        // Blocks in order: 0, 2 (in the split), 3
        assert_eq!(chain.stomp_target(0), Some(0));
        assert_eq!(chain.stomp_target(2), Some(3));
        assert_eq!(chain.stomp_target(3), None);
        chain.stomps = vec![
            Stomp::default(),
            Stomp {
                block: Some(3),
                mode: StompMode::default(),
            },
        ];
        assert_eq!(chain.stomp_target(0), Some(0));
        assert_eq!(chain.stomp_target(1), Some(3));
        assert_eq!(chain.stomp_target(2), Some(2));
        // A removed block frees its switch
        chain.remove(3).unwrap();
        assert_eq!(chain.stomp_target(1), Some(2));
    }

    #[test]
    fn tempo_sets_bpm_parameters() {
        let mut chain = chain();
        let commands = chain.apply_tempo(90.0, |uri| if uri == "urn:a" { vec![1] } else { vec![] });
        assert_eq!(commands.len(), 1);
        assert_eq!(chain.parameters(0), &[0.5, 90.0]);
        assert_eq!(chain.bpm, 90.0);
        assert!(chain.apply_tempo(90.0, |_| vec![1]).is_empty());
    }

    #[test]
    fn scenes_follow_the_tempo() {
        let mut chain = chain();
        let tempo = |uri: &str| if uri == "urn:a" { vec![1] } else { vec![] };
        chain.store_scene();
        chain.select_scene(1, SceneEdits::Discard).unwrap();
        chain.apply_tempo(90.0, tempo);
        // Not an edit of the scene, and not undone by a recall
        assert!(!chain.differs_from(chain.scenes[1].as_ref()));
        chain.select_scene(0, SceneEdits::Discard).unwrap();
        assert_eq!(chain.parameters(0), &[0.5, 90.0]);
        chain.select_scene(1, SceneEdits::Keep).unwrap();
        assert_eq!(chain.parameters(0), &[0.5, 90.0]);
    }

    #[test]
    fn discarded_edits_are_dropped_when_leaving() {
        let mut chain = chain();
        // Scene 2 starts as a copy of what is heard, edits included
        chain.store_scene();
        chain.set_enabled(0, false).unwrap();
        assert!(chain
            .select_scene(1, SceneEdits::Discard)
            .unwrap()
            .commands
            .is_empty());
        assert_eq!(chain.is_enabled(0), Some(false));

        // A stomp and a knob on scene 2, then away and back
        chain.set_enabled(0, true).unwrap();
        chain.set_parameter(0, 0, 0.9).unwrap();
        let away = chain.select_scene(0, SceneEdits::Discard).unwrap();
        // Scene 1 as stored: on, knob as it was
        assert_eq!(away.commands.len(), 1);
        assert_eq!(chain.is_enabled(0), Some(true));
        assert_eq!(chain.parameters(0), &[0.5, 1.0]);
        chain.select_scene(1, SceneEdits::Discard).unwrap();
        assert_eq!(chain.is_enabled(0), Some(false));
        assert_eq!(chain.parameters(0), &[0.5, 1.0]);

        // Selected again, the scene drops its edits too
        chain.set_split_mix(1, 0.1).unwrap();
        assert_eq!(
            chain
                .select_scene(1, SceneEdits::Discard)
                .unwrap()
                .commands
                .len(),
            1
        );
        assert!(!chain.differs_from(chain.scenes[1].as_ref()));
    }

    #[test]
    fn stored_scenes_keep_their_edits_when_discarding() {
        let mut chain = chain();
        chain.store_scene();
        chain.select_scene(1, SceneEdits::Discard).unwrap();
        chain.set_parameter(0, 1, 0.2).unwrap();
        assert!(chain.differs_from(chain.scenes[1].as_ref()));
        // Saving: the scene becomes what it sounds like
        chain.store_scene();
        assert!(!chain.differs_from(chain.scenes[1].as_ref()));
        chain.select_scene(0, SceneEdits::Discard).unwrap();
        chain.select_scene(1, SceneEdits::Discard).unwrap();
        assert_eq!(chain.parameters(0), &[0.5, 0.2]);
    }

    #[test]
    fn a_scene_never_stored_is_stored_when_left() {
        // A chain built by hand: scene 1 was never stored, so it is kept
        let mut chain = chain();
        chain.set_enabled(0, false).unwrap();
        chain.select_scene(1, SceneEdits::Discard).unwrap();
        chain.set_enabled(0, true).unwrap();
        chain.select_scene(0, SceneEdits::Discard).unwrap();
        assert_eq!(chain.is_enabled(0), Some(false));
    }

    #[test]
    fn renaming_does_not_store_edits() {
        let mut chain = chain();
        chain.store_scene();
        chain.set_enabled(0, false).unwrap();
        chain.rename_scene(0, "Verse").unwrap();
        assert_eq!(chain.scene_name(0), "Verse");
        assert!(chain.scenes[0].as_ref().unwrap().enabled[&0]);
        // Named but never visited: still a copy on its first visit
        chain.rename_scene(3, "Solo").unwrap();
        assert!(chain
            .select_scene(3, SceneEdits::Discard)
            .unwrap()
            .commands
            .is_empty());
        assert_eq!(chain.scene_name(3), "Solo");
        assert_eq!(chain.is_enabled(0), Some(false));
    }

    #[test]
    fn scene_one_stored_alone_is_not_saved_as_scenes() {
        let mut chain = chain();
        chain.store_scene();
        assert!(chain.saved_scenes().is_empty());
        // The session keeps it: edits stay edits after a restart
        assert_eq!(chain.stored_scenes().len(), SCENE_COUNT);
        chain.rename_scene(0, "Intro").unwrap();
        assert_eq!(chain.saved_scenes().len(), SCENE_COUNT);
        assert!(SceneEdits::from_name("discard") == Some(SceneEdits::Discard));
        assert_eq!(SceneEdits::default().name(), "keep");
    }
}
