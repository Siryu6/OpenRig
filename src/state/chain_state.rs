use anyhow::{anyhow, Result};
use std::collections::{BTreeMap, HashMap};

use super::expression::BlockPedal;
use super::stomp::Stomp;
use crate::audio::split_chain::walk;
use crate::audio::{ChainNode, SplitType};
use crate::midi::{MidiAssign, MidiTarget};
use crate::plugins::scanner::PluginInfo;
use crate::plugins::Lv2Host;
use crate::presets::{
    PluginConfig, PresetChain, SavedMidiAssign, SceneSnapshot, SymbolValues, DEFAULT_BPM,
};

/// Parameters kept for a plugin that is not installed
const MAX_PARAMETERS: usize = 1024;

fn default_parameters(host: &Lv2Host, uri: &str) -> Vec<f32> {
    host.scanner()
        .find_by_uri(uri)
        .map(|info| info.default_parameters())
        .unwrap_or_default()
}

pub(super) fn find_in_mut(nodes: &mut [ChainNode], id: usize) -> Option<&mut ChainNode> {
    for node in nodes {
        if node.instance_id() == id {
            return Some(node);
        }
        if let ChainNode::Split {
            top_chain,
            bottom_chain,
            ..
        } = node
        {
            if let Some(found) = find_in_mut(top_chain, id) {
                return Some(found);
            }
            if let Some(found) = find_in_mut(bottom_chain, id) {
                return Some(found);
            }
        }
    }
    None
}

fn remove_in(nodes: &mut Vec<ChainNode>, id: usize) -> Option<ChainNode> {
    if let Some(pos) = nodes.iter().position(|n| n.instance_id() == id) {
        return Some(nodes.remove(pos));
    }
    for node in nodes.iter_mut() {
        if let ChainNode::Split {
            top_chain,
            bottom_chain,
            ..
        } = node
        {
            if let Some(removed) = remove_in(top_chain, id).or_else(|| remove_in(bottom_chain, id))
            {
                return Some(removed);
            }
        }
    }
    None
}

/// Chain holding the places of `parent`: the main chain, or a split branch
fn container_mut(
    nodes: &mut Vec<ChainNode>,
    parent: Option<(usize, bool)>,
) -> Option<&mut Vec<ChainNode>> {
    match parent {
        None => Some(nodes),
        Some((split_id, top)) => match find_in_mut(nodes, split_id)? {
            ChainNode::Split {
                top_chain,
                bottom_chain,
                ..
            } => Some(if top { top_chain } else { bottom_chain }),
            ChainNode::Plugin { .. } => None,
        },
    }
}

/// Position of a node: the chain it is in and its index there
fn place_of(nodes: &[ChainNode], id: usize, parent: Option<(usize, bool)>) -> Option<ChainPlace> {
    if let Some(index) = nodes.iter().position(|n| n.instance_id() == id) {
        return Some(ChainPlace { parent, index });
    }
    nodes.iter().find_map(|node| match node {
        ChainNode::Split {
            instance_id,
            top_chain,
            bottom_chain,
            ..
        } => place_of(top_chain, id, Some((*instance_id, true)))
            .or_else(|| place_of(bottom_chain, id, Some((*instance_id, false)))),
        ChainNode::Plugin { .. } => None,
    })
}

/// A place in the chain tree: index in the main chain (`parent` None) or in
/// the top / bottom branch of split `parent`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainPlace {
    pub parent: Option<(usize, bool)>,
    pub index: usize,
}

/// The effect chain as edited by the UI: a tree of plugins and splits plus
/// the parameter values of every plugin. This is the single source of truth;
/// the audio thread receives copies of it.
#[derive(Debug, Clone)]
pub struct EffectChainState {
    pub nodes: Vec<ChainNode>,
    /// Parameter values per plugin instance_id (control inputs, in order)
    pub params: HashMap<usize, Vec<f32>>,
    /// Model file per block instance_id, relative to the models directory
    pub files: HashMap<usize, String>,
    /// Files of LV2 plugins per block instance_id: parameter URI to a path
    /// relative to the models directory
    pub param_files: HashMap<usize, BTreeMap<String, String>>,
    /// Colour name per block instance_id (rack drawing only)
    pub colors: HashMap<usize, String>,
    /// Trails the user turned on or off per block instance_id; the others
    /// keep their plugin's default (on for delays and reverbs)
    pub trails: HashMap<usize, bool>,
    pub next_instance_id: usize,
    pub stereo_mode: bool,
    /// Scenes of the preset (see `state::scenes`); the chain above is the
    /// live state of scene `scene`
    pub scenes: Vec<Option<SceneSnapshot>>,
    pub scene: usize,
    /// Tempo, beats per minute
    pub bpm: f32,
    /// What each footswitch does in stomp mode (by default: turns the
    /// n-th block on and off)
    pub stomps: Vec<Stomp>,
    /// MIDI CCs learned by the blocks
    pub midi: Vec<MidiAssign>,
    /// Expression pedal settings per block instance_id, when not the
    /// default (see `state::expression`)
    pub pedals: HashMap<usize, BlockPedal>,
    /// Values by port symbol of the blocks whose plugin is not installed,
    /// kept as loaded so that saving again does not lose them
    pub held_values: HashMap<usize, SymbolValues>,
    /// Port symbol of the parameters learned on these blocks, by
    /// (instance_id, position)
    pub held_midi: HashMap<(usize, usize), String>,
    /// Saved state of the LV2 plugins that have one, per block instance_id
    /// (see `plugins::lv2_state`): taken from the running instances before
    /// the chain is rebuilt or saved
    pub states: HashMap<usize, String>,
    /// States the user replaced (block settings loaded): an edit of the
    /// preset, unlike what plugins change in their state by themselves.
    /// Not saved.
    pub state_edits: u64,
}

impl Default for EffectChainState {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            params: HashMap::new(),
            files: HashMap::new(),
            param_files: HashMap::new(),
            colors: HashMap::new(),
            trails: HashMap::new(),
            next_instance_id: 0,
            stereo_mode: false,
            scenes: Vec::new(),
            scene: 0,
            bpm: DEFAULT_BPM,
            stomps: Vec::new(),
            midi: Vec::new(),
            pedals: HashMap::new(),
            held_values: HashMap::new(),
            held_midi: HashMap::new(),
            states: HashMap::new(),
            state_edits: 0,
        }
    }
}

impl EffectChainState {
    pub fn new() -> Self {
        Self::default()
    }

    fn new_id(&mut self) -> usize {
        let id = self.next_instance_id;
        self.next_instance_id = self.next_instance_id.saturating_add(1);
        id
    }

    fn plugin_node(&mut self, uri: &str, defaults: Vec<f32>) -> (usize, ChainNode) {
        let instance_id = self.new_id();
        self.params.insert(instance_id, defaults);
        let node = ChainNode::Plugin {
            instance_id,
            uri: uri.to_string(),
            enabled: true,
            num_inputs: 1,
            num_outputs: 1,
        };
        (instance_id, node)
    }

    fn split_node(&mut self, split_type: SplitType) -> (usize, ChainNode) {
        let instance_id = self.new_id();
        let node = ChainNode::Split {
            instance_id,
            split_type,
            enabled: true,
            top_chain: Vec::new(),
            bottom_chain: Vec::new(),
            ab_select_a: true,
            mix_ratio: 0.5,
            pan: [0.0, 0.0],
            branch_inputs: [None; 2],
            num_inputs: 1,
            num_outputs: 1,
        };
        (instance_id, node)
    }

    pub fn find(&self, instance_id: usize) -> Option<&ChainNode> {
        walk(&self.nodes).find(|n| n.instance_id() == instance_id)
    }

    /// Plugins in processing order (depth-first, top branch before bottom)
    pub fn plugins(&self) -> Vec<&ChainNode> {
        walk(&self.nodes).filter(|n| !n.is_split()).collect()
    }

    /// Number of plugins (splits not counted)
    pub fn plugin_count(&self) -> usize {
        self.plugins().len()
    }

    /// Where a block added after node `after` goes: right after it, in the
    /// chain or split branch that holds it (after a split: after the whole
    /// split). At the end of the main chain when `after` is `None` or not
    /// in the chain.
    pub fn place_after(&self, after: Option<usize>) -> ChainPlace {
        after
            .and_then(|id| self.place_of(id))
            .map(|place| ChainPlace {
                index: place.index.saturating_add(1),
                ..place
            })
            .unwrap_or(ChainPlace {
                parent: None,
                index: self.nodes.len(),
            })
    }

    /// The place past the last node of a chain: the main chain (`parent`
    /// None) or a split branch
    fn end_of(&mut self, parent: Option<(usize, bool)>) -> Result<ChainPlace> {
        let index = container_mut(&mut self.nodes, parent)
            .ok_or_else(|| anyhow!("No such branch"))?
            .len();
        Ok(ChainPlace { parent, index })
    }

    /// Put the node made by `make` at `place`; checks the place before
    /// making the node, so a refused insert leaves nothing behind
    fn insert_node(
        &mut self,
        place: ChainPlace,
        make: impl FnOnce(&mut Self) -> (usize, ChainNode),
    ) -> Result<usize> {
        let end = self.end_of(place.parent)?;
        if place.index > end.index {
            return Err(anyhow!("Position {} out of range", place.index));
        }
        let (id, node) = make(self);
        if let Some(nodes) = container_mut(&mut self.nodes, place.parent) {
            nodes.insert(place.index, node);
        }
        Ok(id)
    }

    /// Insert a plugin at `place` (see `place_after`)
    pub fn insert_plugin(
        &mut self,
        place: ChainPlace,
        uri: &str,
        defaults: Vec<f32>,
    ) -> Result<usize> {
        self.insert_node(place, |c| c.plugin_node(uri, defaults))
    }

    /// Insert an empty split at `place`
    pub fn insert_split(&mut self, place: ChainPlace, split_type: SplitType) -> Result<usize> {
        self.insert_node(place, |c| c.split_node(split_type))
    }

    /// Append a plugin at the end of the main chain
    pub fn add_plugin(&mut self, uri: &str, defaults: Vec<f32>) -> usize {
        let (id, node) = self.plugin_node(uri, defaults);
        self.nodes.push(node);
        id
    }

    /// Append an empty split at the end of the main chain
    pub fn add_split(&mut self, split_type: SplitType) -> usize {
        let (id, node) = self.split_node(split_type);
        self.nodes.push(node);
        id
    }

    /// Append a plugin to one branch of a split (any depth)
    pub fn add_to_split(
        &mut self,
        split_id: usize,
        top: bool,
        uri: &str,
        defaults: Vec<f32>,
    ) -> Result<usize> {
        if !matches!(self.find(split_id), Some(ChainNode::Split { .. })) {
            return Err(anyhow!("Node {} is not a split", split_id));
        }
        let place = self.end_of(Some((split_id, top)))?;
        self.insert_plugin(place, uri, defaults)
    }

    /// Remove a node (and everything inside it, for a split)
    pub fn remove(&mut self, instance_id: usize) -> Result<()> {
        let removed = remove_in(&mut self.nodes, instance_id)
            .ok_or_else(|| anyhow!("Node {} not found", instance_id))?;
        let ids: Vec<usize> = walk(std::slice::from_ref(&removed))
            .map(ChainNode::instance_id)
            .collect();
        for &id in &ids {
            self.params.remove(&id);
            self.files.remove(&id);
            self.param_files.remove(&id);
            self.colors.remove(&id);
            self.trails.remove(&id);
            self.pedals.remove(&id);
            self.held_values.remove(&id);
            self.states.remove(&id);
        }
        self.held_midi.retain(|(id, _), _| !ids.contains(id));
        Ok(())
    }

    /// Where a node is
    pub fn place_of(&self, instance_id: usize) -> Option<ChainPlace> {
        place_of(&self.nodes, instance_id, None)
    }

    /// Move a node (a split with its branches) to `place`, as counted
    /// before the move. Fails when `place` is inside the node itself.
    pub fn move_to(&mut self, instance_id: usize, mut place: ChainPlace) -> Result<()> {
        let from = self
            .place_of(instance_id)
            .ok_or_else(|| anyhow!("Node {} not found", instance_id))?;
        if let Some((split_id, _)) = place.parent {
            let inside = self.find(instance_id).is_some_and(|node| {
                walk(std::slice::from_ref(node)).any(|n| n.instance_id() == split_id)
            });
            if inside {
                return Err(anyhow!("Cannot move a split into itself"));
            }
        }
        let len = container_mut(&mut self.nodes, place.parent)
            .ok_or_else(|| anyhow!("No such branch"))?
            .len();
        if place.index > len {
            return Err(anyhow!("Position {} out of range", place.index));
        }
        if from.parent == place.parent && from.index < place.index {
            place.index -= 1;
        }
        let node = remove_in(&mut self.nodes, instance_id)
            .ok_or_else(|| anyhow!("Node {} not found", instance_id))?;
        match container_mut(&mut self.nodes, place.parent) {
            Some(nodes) => nodes.insert(place.index.min(nodes.len()), node),
            // Cannot happen (checked above); never lose the node
            None => self.nodes.push(node),
        }
        Ok(())
    }

    pub fn is_enabled(&self, instance_id: usize) -> Option<bool> {
        match self.find(instance_id)? {
            ChainNode::Plugin { enabled, .. } | ChainNode::Split { enabled, .. } => Some(*enabled),
        }
    }

    pub fn set_enabled(&mut self, instance_id: usize, value: bool) -> Result<()> {
        match find_in_mut(&mut self.nodes, instance_id) {
            Some(ChainNode::Plugin { enabled, .. }) | Some(ChainNode::Split { enabled, .. }) => {
                *enabled = value;
                Ok(())
            }
            None => Err(anyhow!("Node {} not found", instance_id)),
        }
    }

    /// Flip the A/B selection of a split; returns the new `select_a`
    pub fn toggle_split_ab(&mut self, split_id: usize) -> Result<bool> {
        match find_in_mut(&mut self.nodes, split_id) {
            Some(ChainNode::Split { ab_select_a, .. }) => {
                *ab_select_a = !*ab_select_a;
                Ok(*ab_select_a)
            }
            _ => Err(anyhow!("Node {} is not a split", split_id)),
        }
    }

    /// Change what a split does with its branches (its blocks are kept)
    pub fn set_split_type(&mut self, split_id: usize, kind: SplitType) -> Result<()> {
        match find_in_mut(&mut self.nodes, split_id) {
            Some(ChainNode::Split { split_type, .. }) => {
                *split_type = kind;
                Ok(())
            }
            _ => Err(anyhow!("Node {} is not a split", split_id)),
        }
    }

    /// Set the top/bottom balance of a split; returns the clamped ratio
    pub fn set_split_mix(&mut self, split_id: usize, ratio: f32) -> Result<f32> {
        match find_in_mut(&mut self.nodes, split_id) {
            Some(ChainNode::Split { mix_ratio, .. }) => {
                *mix_ratio = ratio.clamp(0.0, 1.0);
                Ok(*mix_ratio)
            }
            _ => Err(anyhow!("Node {} is not a split", split_id)),
        }
    }

    /// Place the top and bottom branches of a split between left and right;
    /// returns the clamped pans and whether the split was panned before
    pub fn set_split_pan(&mut self, split_id: usize, value: [f32; 2]) -> Result<([f32; 2], bool)> {
        match find_in_mut(&mut self.nodes, split_id) {
            Some(ChainNode::Split {
                split_type, pan, ..
            }) => {
                let was = crate::plugins::chain::is_panned(*split_type, *pan);
                *pan = value.map(|p| p.clamp(-1.0, 1.0));
                Ok((*pan, was))
            }
            _ => Err(anyhow!("Node {} is not a split", split_id)),
        }
    }

    /// Feed branch `branch` (0 top, 1 bottom) of a split with an input
    /// of the interface (0 = the first), or with the signal reaching the
    /// split (None)
    pub fn set_split_input(
        &mut self,
        split_id: usize,
        branch: usize,
        input: Option<usize>,
    ) -> Result<()> {
        match find_in_mut(&mut self.nodes, split_id) {
            Some(ChainNode::Split { branch_inputs, .. }) => {
                let slot = branch_inputs
                    .get_mut(branch)
                    .ok_or_else(|| anyhow!("A split has no branch {}", branch))?;
                if let Some(i) = input.filter(|&i| i >= crate::audio::routing::MAX_PORTS) {
                    return Err(anyhow!("No input {}", i + 1));
                }
                *slot = input;
                Ok(())
            }
            _ => Err(anyhow!("Node {} is not a split", split_id)),
        }
    }

    pub fn parameters(&self, instance_id: usize) -> &[f32] {
        self.params
            .get(&instance_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn set_parameter(&mut self, instance_id: usize, index: usize, value: f32) -> Result<()> {
        let values = self
            .params
            .get_mut(&instance_id)
            .ok_or_else(|| anyhow!("Plugin {} not found", instance_id))?;
        let slot = values
            .get_mut(index)
            .ok_or_else(|| anyhow!("Parameter {} out of range", index))?;
        *slot = value;
        Ok(())
    }

    /// Plugin of each block of the chain that the host knows
    fn plugin_infos<'a>(
        &self,
        scanner: &'a crate::plugins::scanner::PluginScanner,
    ) -> HashMap<usize, &'a PluginInfo> {
        self.plugins()
            .into_iter()
            .filter_map(|n| match n {
                ChainNode::Plugin {
                    instance_id, uri, ..
                } => Some((*instance_id, scanner.find_by_uri(uri)?)),
                _ => None,
            })
            .collect()
    }

    /// The chain as saved in a preset: what it sounds like now, the
    /// current scene included. Parameters are saved by port symbol, and by
    /// position for older versions of the app.
    pub fn to_preset_chain(&self, host: &Lv2Host) -> PresetChain {
        self.preset_chain_with(host, self.saved_scenes())
    }

    /// The chain as kept by a session: as `to_preset_chain`, but with the
    /// scenes as stored, so that edits not stored in the current scene stay
    /// edits after a restart
    pub fn to_session_chain(&self, host: &Lv2Host) -> PresetChain {
        self.preset_chain_with(host, self.stored_scenes())
    }

    fn preset_chain_with(
        &self,
        host: &Lv2Host,
        mut scenes: Vec<Option<SceneSnapshot>>,
    ) -> PresetChain {
        let scanner = host.scanner();
        let infos = self.plugin_infos(&scanner);
        let by_symbol = |params: &HashMap<usize, Vec<f32>>| -> HashMap<usize, SymbolValues> {
            params
                .iter()
                .filter_map(|(id, values)| Some((*id, infos.get(id)?.values_by_symbol(values))))
                .collect()
        };
        let mut params_by_symbol = by_symbol(&self.params);
        for (id, values) in &self.held_values {
            if self.find(*id).is_some() {
                params_by_symbol.insert(*id, values.clone());
            }
        }
        // Scenes keep the symbol values of missing plugins they were loaded with
        for scene in scenes.iter_mut().flatten() {
            scene.params_by_symbol.extend(by_symbol(&scene.params));
        }
        let midi = self
            .saved_midi()
            .into_iter()
            .map(|assign| {
                let symbol = match assign.target {
                    MidiTarget::Parameter(index) => infos
                        .get(&assign.instance_id)
                        .and_then(|info| info.parameter_symbol(index))
                        .map(str::to_string)
                        .or_else(|| self.held_midi.get(&(assign.instance_id, index)).cloned()),
                    MidiTarget::Bypass => None,
                };
                SavedMidiAssign { assign, symbol }
            })
            .collect();
        let (stomps, stomp_modes) = super::stomp::save(&self.stomps);
        PresetChain {
            nodes: self.nodes.clone(),
            params: self.params.clone(),
            params_by_symbol,
            files: self.files.clone(),
            param_files: self.param_files.clone(),
            colors: self.colors.clone(),
            trails: self.trails.clone(),
            scenes,
            scene: self.scene,
            bpm: self.bpm,
            stomps,
            stomp_modes,
            midi,
            pedals: self.pedals.clone(),
            states: self.states.clone(),
        }
    }

    /// True if this chain and `other` save as the same preset, whatever
    /// scene each one plays. Plugin states are left out (plugins may
    /// change what they keep by themselves, which is no edit), except the
    /// ones the user replaced.
    pub fn same_preset(&self, other: &Self) -> bool {
        /// The tree without what scenes change
        fn structure(nodes: &[ChainNode]) -> Vec<ChainNode> {
            nodes
                .iter()
                .map(|node| match node.clone() {
                    ChainNode::Plugin {
                        instance_id,
                        uri,
                        num_inputs,
                        num_outputs,
                        ..
                    } => ChainNode::Plugin {
                        instance_id,
                        uri,
                        enabled: true,
                        num_inputs,
                        num_outputs,
                    },
                    ChainNode::Split {
                        instance_id,
                        split_type,
                        top_chain,
                        bottom_chain,
                        branch_inputs,
                        num_inputs,
                        num_outputs,
                        ..
                    } => ChainNode::Split {
                        instance_id,
                        split_type,
                        enabled: true,
                        top_chain: structure(&top_chain),
                        bottom_chain: structure(&bottom_chain),
                        ab_select_a: true,
                        mix_ratio: 0.5,
                        pan: [0.0; 2],
                        // Not changed by scenes: an edit of the preset
                        branch_inputs,
                        num_inputs,
                        num_outputs,
                    },
                })
                .collect()
        }
        structure(&self.nodes) == structure(&other.nodes)
            && self.files == other.files
            && self.param_files == other.param_files
            && self.colors == other.colors
            && self.trails == other.trails
            && self.stereo_mode == other.stereo_mode
            && self.bpm == other.bpm
            && self.stomps == other.stomps
            && self.midi == other.midi
            && self.pedals == other.pedals
            && self.heard_scenes() == other.heard_scenes()
            && self.state_edits == other.state_edits
    }

    /// Rebuild from a saved chain. Parameters are read by port symbol when
    /// saved so, else by position; missing ones get the defaults of the
    /// plugin so that `params` always matches the plugin ports. Blocks
    /// whose plugin is not installed keep what was saved.
    pub fn from_preset_chain(chain: &PresetChain, host: &Lv2Host, stereo_mode: bool) -> Self {
        let mut state = Self {
            nodes: chain.nodes.clone(),
            next_instance_id: 0,
            stereo_mode,
            scenes: chain.scenes.clone(),
            scene: chain.scene.min(super::scenes::SCENE_COUNT - 1),
            bpm: super::tempo::clamp_bpm(chain.bpm),
            stomps: super::stomp::load(&chain.stomps, &chain.stomp_modes),
            ..Self::default()
        };
        let ids: Vec<usize> = walk(&state.nodes).map(ChainNode::instance_id).collect();
        state.next_instance_id = ids.iter().max().map_or(0, |m| m.saturating_add(1));

        let scanner = host.scanner();
        let infos = state.plugin_infos(&scanner);
        let plugins: Vec<usize> = state
            .plugins()
            .into_iter()
            .map(ChainNode::instance_id)
            .collect();
        for id in plugins {
            let saved = chain.params.get(&id).map(Vec::as_slice);
            let by_symbol = chain.params_by_symbol.get(&id);
            let values = match infos.get(&id) {
                Some(info) => info.values_from_saved(saved, by_symbol),
                // Plugin not installed: keep its values for when it is back
                None => {
                    if let Some(by_symbol) = by_symbol {
                        state.held_values.insert(id, by_symbol.clone());
                    }
                    saved.map(<[f32]>::to_vec).unwrap_or_default()
                }
            };
            state.params.insert(id, values);
        }
        for scene in state.scenes.iter_mut().flatten() {
            for (id, by_symbol) in std::mem::take(&mut scene.params_by_symbol) {
                match infos.get(&id) {
                    Some(info) => {
                        let saved = scene.params.get(&id).map(Vec::as_slice);
                        let values = info.values_from_saved(saved, Some(&by_symbol));
                        scene.params.insert(id, values);
                    }
                    None => {
                        scene.params_by_symbol.insert(id, by_symbol);
                    }
                }
            }
        }
        // A learned parameter is found by its symbol; gone, its CC is dropped
        for saved in &chain.midi {
            let mut assign = saved.assign;
            if let (MidiTarget::Parameter(index), Some(symbol)) = (assign.target, &saved.symbol) {
                match infos.get(&assign.instance_id) {
                    Some(info) => match info.parameter_index(symbol) {
                        Some(index) => assign.target = MidiTarget::Parameter(index),
                        None => continue,
                    },
                    None => {
                        state
                            .held_midi
                            .insert((assign.instance_id, index), symbol.clone());
                    }
                }
            }
            state.midi.push(assign);
        }
        // Files and colours of the nodes that exist (splits can be coloured)
        let keep = |id: &usize| ids.contains(id);
        state.files = chain
            .files
            .iter()
            .filter(|(id, _)| keep(id))
            .map(|(id, f)| (*id, f.clone()))
            .collect();
        state.param_files = chain
            .param_files
            .iter()
            .filter(|(id, _)| keep(id))
            .map(|(id, f)| (*id, f.clone()))
            .collect();
        state.colors = chain
            .colors
            .iter()
            .filter(|(id, _)| keep(id))
            .map(|(id, c)| (*id, c.clone()))
            .collect();
        state.trails = chain
            .trails
            .iter()
            .filter(|(id, _)| keep(id))
            .map(|(id, on)| (*id, *on))
            .collect();
        state.pedals = chain
            .pedals
            .iter()
            .filter(|(id, _)| keep(id))
            .map(|(id, pedal)| (*id, *pedal))
            .collect();
        state.states = chain
            .states
            .iter()
            .filter(|(id, _)| keep(id))
            .map(|(id, saved)| (*id, saved.clone()))
            .collect();
        // The scene it plays, as saved
        state.store_scene_once();
        state
    }

    /// Rebuild from the flat plugin list of older presets
    pub fn from_plugin_configs(
        plugins: &[PluginConfig],
        host: &Lv2Host,
        stereo_mode: bool,
    ) -> Self {
        let mut state = Self {
            stereo_mode,
            ..Self::default()
        };
        for config in plugins {
            let mut values = default_parameters(host, &config.uri);
            if values.is_empty() {
                // Plugin not installed: keep its values for when it is back
                // (bounded: a damaged file must not ask for gigabytes)
                let count = config
                    .parameters
                    .keys()
                    .max()
                    .map_or(0, |m| m.saturating_add(1))
                    .min(MAX_PARAMETERS);
                values = vec![0.0; count];
            }
            for (&index, &value) in &config.parameters {
                if let Some(slot) = values.get_mut(index) {
                    *slot = value;
                }
            }
            let id = state.add_plugin(&config.uri, values);
            // Cannot fail: the block was just added
            let _ = state.set_enabled(id, !config.bypassed);
        }
        state.store_scene_once();
        state
    }
}
