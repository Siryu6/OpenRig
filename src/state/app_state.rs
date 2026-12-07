use crate::sync::MutexExt;
use anyhow::{anyhow, Result};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tracing::{debug, info, warn};

use super::scenes::SceneEdits;
use super::stomp::{Held, Pressed, Stomp, StompMode};
use super::tempo::TapTempo;
use crate::audio::split_chain::walk;
use crate::audio::transport::TransportEvent;
use crate::audio::{ChainControl, ChainNode, Looper, LooperSettings, SplitType, Tuner};
use crate::midi::{MidiAssign, MidiSettings, MidiTarget, Step};
use crate::plugins::scanner::{PluginInfo, PortInfo};
use crate::plugins::view_infer;
use crate::plugins::{ChainCommand, ChainSpec, Lv2Host, SignalMap};
use crate::presets::{
    BlockPreset, BlockPresets, PluginConfig, Preset, PresetChain, PresetManager, SavedMidiAssign,
    SceneSnapshot, SetlistManager, SymbolValues, DEFAULT_BPM,
};

/// A setting a block can load (see [`AppState::block_settings`])
#[derive(Clone, Debug, PartialEq)]
pub struct BlockSetting {
    pub name: String,
    /// Saved by the user (else shipped with the plugin)
    pub user: bool,
    /// Files it loads
    pub files: usize,
}

/// Models of one tone: the files of a folder of the models directory (a
/// TONE3000 download or a folder the user made). A file at the top of the
/// directory is a tone of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPack {
    pub title: String,
    pub creator: Option<String>,
    /// TONE3000 gear type, if known
    pub gear: Option<String>,
    /// Picture of the tone, saved with its models (TONE3000 downloads)
    pub picture: Option<PathBuf>,
    /// Downloaded from TONE3000: its blocks carry the TONE3000 mark
    pub tone3000: bool,
    /// Presets: paths relative to the models directory, sorted
    pub files: Vec<String>,
}

impl ModelPack {
    fn new(root: &Path, dir: &Path, files: Vec<String>) -> Self {
        #[derive(serde::Deserialize)]
        struct ToneInfo {
            title: Option<String>,
            creator: Option<String>,
            gear: Option<String>,
            source: Option<String>,
        }
        let info: Option<ToneInfo> = (!dir.as_os_str().is_empty())
            .then(|| {
                let path = root.join(dir).join(crate::plugins::scanner::TONE_INFO_FILE);
                serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
            })
            .flatten();
        let fallback = if dir.as_os_str().is_empty() {
            files
                .first()
                .map(|f| Self::preset_name(f))
                .unwrap_or_default()
        } else {
            without_id(&dir.file_name().unwrap_or_default().to_string_lossy()).to_string()
        };
        let tone3000 = info
            .as_ref()
            .and_then(|i| i.source.as_deref())
            .is_some_and(|s| s.contains("TONE3000"));
        let (title, creator, gear) = match info {
            Some(info) => (info.title.unwrap_or(fallback), info.creator, info.gear),
            None => (fallback, None, None),
        };
        let picture = (!dir.as_os_str().is_empty())
            .then(|| {
                root.join(dir)
                    .join(crate::plugins::scanner::TONE_PICTURE_FILE)
            })
            .filter(|p| p.is_file());
        Self {
            title,
            creator,
            gear,
            picture,
            tone3000,
            files,
        }
    }

    /// Title for the small rack blocks, without what follows a separator
    /// ("Mesa Boogie 2x12 V30 - XR IR PACK" -> "Mesa Boogie 2x12 V30")
    pub fn short_title(&self) -> String {
        let cut = [" - ", " | ", " (", " [", ": "]
            .iter()
            .filter_map(|sep| self.title.find(sep))
            .filter(|&i| i > 0)
            .min();
        cut.map_or(&*self.title, |i| self.title[..i].trim_end())
            .to_string()
    }

    /// Short preset names: file names without the words every preset of
    /// the tone starts with ("Boss MT-2 - Doom Metal" -> "Doom Metal")
    pub fn preset_labels(&self) -> Vec<String> {
        let names: Vec<String> = self.files.iter().map(|f| Self::preset_name(f)).collect();
        if names.len() < 2 {
            return names;
        }
        let first = &names[0];
        let mut common = names.iter().skip(1).fold(first.len(), |len, name| {
            first
                .char_indices()
                .zip(name.chars())
                .take_while(|((i, a), b)| *i < len && a == b)
                .last()
                .map_or(0, |((i, a), _)| i + a.len_utf8())
        });
        // Cut at a word boundary only (after the whole space: some take
        // more than a byte)
        common = first
            .get(..common)
            .and_then(|f| f.char_indices().rev().find(|(_, c)| c.is_whitespace()))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let trimmed: Vec<String> = names
            .iter()
            .map(|n| {
                n.get(common..)
                    .unwrap_or(n)
                    .trim_start_matches([' ', '-', '_', ':', '·'])
                    .to_string()
            })
            .collect();
        if trimmed.iter().any(String::is_empty) {
            names
        } else {
            trimmed
        }
    }

    /// Display name of a preset: its file name without extension
    pub fn preset_name(file: &str) -> String {
        Path::new(file).file_stem().map_or_else(
            || file.to_string(),
            |s| without_id(&s.to_string_lossy()).to_string(),
        )
    }
}

/// A path relative to the models directory as saved in presets: always
/// with `/`, so presets move between Windows and other systems
fn portable(path: &Path) -> String {
    let path = path.to_string_lossy();
    if std::path::MAIN_SEPARATOR == '/' {
        path.into_owned()
    } else {
        path.replace(std::path::MAIN_SEPARATOR, "/")
    }
}

/// TONE3000 folders and models end with their id, which is not shown:
/// "Boss MT-2 [96210]" -> "Boss MT-2"
fn without_id(name: &str) -> &str {
    match name.rsplit_once(" [") {
        Some((title, id))
            if id.len() > 1
                && id.ends_with(']')
                && id[..id.len() - 1].bytes().all(|b| b.is_ascii_digit()) =>
        {
            title
        }
        _ => name,
    }
}

/// Where presets and scenes are stored: `$PEDALBOARD_DATA_DIR`, else the
/// platform data directory (`~/.local/share/pedalboard` on Linux).
pub fn data_dir() -> PathBuf {
    std::env::var_os("PEDALBOARD_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::data_dir().map(|d| d.join("pedalboard")))
        .unwrap_or_else(|| PathBuf::from("pedalboard-data"))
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
    /// Values by port symbol of the blocks whose plugin is not installed,
    /// kept as loaded so that saving again does not lose them
    pub held_values: HashMap<usize, SymbolValues>,
    /// Port symbol of the parameters learned on these blocks, by
    /// (instance_id, position)
    pub held_midi: HashMap<(usize, usize), String>,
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
            held_values: HashMap::new(),
            held_midi: HashMap::new(),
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
            self.held_values.remove(&id);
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
        }
    }

    /// True if this chain and `other` save as the same preset, whatever
    /// scene each one plays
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
            && self.heard_scenes() == other.heard_scenes()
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

/// The chain and settings in use, restored at start-up
const SESSION_FILE: &str = "session.json";
/// Session autosave: this long after the last change…
const AUTOSAVE_QUIET: Duration = Duration::from_secs(2);
/// …or after this long while changes go on
const AUTOSAVE_MAX_DELAY: Duration = Duration::from_secs(30);

/// Changes of the session saved, and when they happened
#[derive(Default)]
struct Autosave {
    saved: u64,
    seen: u64,
    last_change: Option<std::time::Instant>,
    waiting_since: Option<std::time::Instant>,
}

/// Parameters kept for a plugin that is not installed
const MAX_PARAMETERS: usize = 1024;
/// Stomp switches a block can be assigned to (bounds an index from the UI)
const MAX_STOMP_SWITCHES: usize = 64;

fn default_parameters(host: &Lv2Host, uri: &str) -> Vec<f32> {
    host.scanner()
        .find_by_uri(uri)
        .map(|info| info.default_parameters())
        .unwrap_or_default()
}

/// Link to the audio thread
#[derive(Default)]
struct AudioLink {
    control: Option<ChainControl>,
    /// Generation of the last spec sent
    generation: u64,
}

/// Global application state, shared by the UI callbacks
pub struct AppState {
    pub lv2_host: Arc<Lv2Host>,
    pub effect_chain: Arc<Mutex<EffectChainState>>,
    pub tuner: Arc<Mutex<Tuner>>,
    pub looper: Arc<Mutex<Looper>>,
    /// What the looper shows, read without its lock (see [`LooperMonitor`])
    pub looper_monitor: Arc<crate::audio::LooperMonitor>,
    pub preset_manager: Arc<Mutex<PresetManager>>,
    pub setlist_manager: Arc<Mutex<SetlistManager>>,
    audio: Mutex<AudioLink>,
    data_dir: PathBuf,
    /// Session changes so far, and when to save them
    changes: AtomicU64,
    autosave: Mutex<Autosave>,
    /// The chain before the last block removed, and the change count right
    /// after: the removal can be undone while nothing else changed
    removed: Mutex<Option<(EffectChainState, u64)>>,
    /// Chains loaded so far (presets, the session): a switch held across a
    /// load has nothing left to put back
    loads: AtomicU64,
    /// The chain as last loaded or saved, as the current preset has it:
    /// what the live chain is compared with to tell unsaved edits
    saved: Mutex<EffectChainState>,
    /// Unsaved edits, and the change count they were worked out at
    edits: Mutex<Option<(u64, EditStatus)>>,
    session_file: crate::presets::BackgroundWriter,
    /// Tones already read, by block and directory, with the time their
    /// folder last changed (the rack shows them at every refresh)
    packs: crate::sync::MtimeCache<(String, PathBuf), ModelPack>,
    live: Mutex<LiveSettings>,
    midi: Mutex<MidiSettings>,
    tap: Mutex<TapTempo>,
    /// Parameter order and knob strip of each plugin, as arranged
    param_layouts: Mutex<super::param_layout::Layouts>,
    /// Settings of each block type saved under a name
    block_presets: Mutex<BlockPresets>,
    /// Effects starred on the Add effect page
    favorites: Mutex<super::favorites::Favorites>,
    light_theme: AtomicBool,
    /// Cores the effect chain runs on (0: as many as useful)
    dsp_cores: AtomicUsize,
    /// Level (dBu) at which the audio interface input reaches 0 dBFS, as
    /// f32 bits, NaN when not set (see `plugins::interface_level`)
    interface_input_level: AtomicU32,
    /// Name written as the author of exported rigs
    rig_author: Mutex<String>,
}

/// What the footswitches do
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FootswitchMode {
    /// Switch n recalls scene n of the preset
    Scenes,
    /// Switch n turns a block on or off
    #[default]
    Stomp,
    /// Switch n loads preset n of the setlist
    Setlist,
}

impl FootswitchMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Scenes => "scenes",
            Self::Stomp => "stomp",
            Self::Setlist => "setlist",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Scenes, Self::Stomp, Self::Setlist]
            .into_iter()
            .find(|m| m.name() == name)
    }
}

/// Where a step through the presets lands
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresetStep {
    /// Slot of the current setlist
    Slot(usize),
    /// Preset of the preset list
    Preset(String),
}

/// Footswitch and scene settings, kept with the session
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LiveSettings {
    #[serde(default)]
    pub mode: FootswitchMode,
    /// The last footswitch taps the tempo, and held, opens the tuner
    #[serde(default = "yes")]
    pub tap_switch: bool,
    /// What leaving a scene does with the changes made while playing it
    #[serde(default)]
    pub scene_edits: SceneEdits,
    /// Changing preset lets the delays and reverbs of the last one ring out
    #[serde(default = "yes")]
    pub spillover: bool,
}

impl Default for LiveSettings {
    fn default() -> Self {
        Self {
            mode: FootswitchMode::default(),
            tap_switch: true,
            scene_edits: SceneEdits::default(),
            spillover: true,
        }
    }
}

/// Edits not saved yet
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EditStatus {
    /// Saving would change the current preset (always, with none)
    pub preset_modified: bool,
    /// The scene played differs from the one the preset saved
    pub scene_edited: bool,
}

fn yes() -> bool {
    true
}

/// Chain saved on exit and restored at startup
#[derive(serde::Serialize, serde::Deserialize)]
struct Session {
    chain: PresetChain,
    stereo_mode: bool,
    preset_id: Option<String>,
    /// The open setlist (named from before setlists were called so)
    scene_id: Option<String>,
    #[serde(default)]
    live: LiveSettings,
    #[serde(default)]
    midi: MidiSettings,
    /// Light theme instead of the dark one
    #[serde(default)]
    light_theme: bool,
    /// Cores for the effect chain, 0 for all
    #[serde(default)]
    dsp_cores: usize,
    /// Level (dBu) at which the audio interface input reaches 0 dBFS, if
    /// the user set it
    #[serde(default)]
    interface_input_level: Option<f32>,
    /// What older versions saved instead: always written, +12 dBu when
    /// never changed. Read once to carry over a level the user chose.
    #[serde(default, rename = "interface_input_dbu", skip_serializing)]
    legacy_interface_input_dbu: Option<f32>,
    /// Count-in and bar quantization of the looper
    #[serde(default)]
    looper: LooperSettings,
    /// Author of exported rigs
    #[serde(default, skip_serializing_if = "String::is_empty")]
    rig_author: String,
}

impl AppState {
    /// Create the state with presets and scenes stored in `data_dir()`
    pub fn new() -> Result<Self> {
        Self::with_host(Arc::new(Lv2Host::new()?), data_dir())
    }

    pub fn with_host(lv2_host: Arc<Lv2Host>, data_dir: PathBuf) -> Result<Self> {
        info!(dir = %data_dir.display(), "Initializing application state");
        let param_layouts = Mutex::new(super::param_layout::Layouts::load(&data_dir));
        let block_presets = Mutex::new(BlockPresets::load(&data_dir));
        let favorites = Mutex::new(super::favorites::Favorites::load(&data_dir));
        let looper = Looper::new(48000.0);
        let looper_monitor = looper.monitor();
        Ok(Self {
            lv2_host,
            effect_chain: Arc::new(Mutex::new(EffectChainState::new())),
            // Replaced with the JACK sample rate when the audio engine starts
            tuner: Arc::new(Mutex::new(Tuner::new(48000.0))),
            looper: Arc::new(Mutex::new(looper)),
            looper_monitor,
            preset_manager: Arc::new(Mutex::new(PresetManager::new(data_dir.join("presets"))?)),
            setlist_manager: Arc::new(Mutex::new(SetlistManager::new(data_dir.join("scenes"))?)),
            audio: Mutex::new(AudioLink::default()),
            session_file: crate::presets::BackgroundWriter::new(data_dir.join(SESSION_FILE)),
            data_dir,
            changes: AtomicU64::new(0),
            autosave: Mutex::default(),
            removed: Mutex::default(),
            loads: AtomicU64::new(0),
            saved: Mutex::default(),
            edits: Mutex::default(),
            packs: Default::default(),
            live: Mutex::default(),
            midi: Mutex::default(),
            tap: Mutex::default(),
            param_layouts,
            block_presets,
            favorites,
            light_theme: AtomicBool::new(false),
            dsp_cores: AtomicUsize::new(0),
            interface_input_level: AtomicU32::new(f32::NAN.to_bits()),
            rig_author: Mutex::default(),
        })
    }

    /// How the editor and the knob strip show the parameters of `uri`
    pub fn param_layout(&self, uri: &str) -> super::param_layout::Layout {
        self.param_layouts.locked().get(uri)
    }

    /// Sets and saves it (every instance of the plugin)
    pub fn set_param_layout(&self, uri: &str, layout: super::param_layout::Layout) -> Result<()> {
        let mut layouts = self.param_layouts.locked();
        layouts.set(uri, layout);
        layouts.save(&self.data_dir)
    }

    /// Whether the effect `uri` is starred on the Add effect page
    pub fn is_favorite(&self, uri: &str) -> bool {
        self.favorites.locked().contains(uri)
    }

    /// Star or unstar the effect `uri` and save; true when it is now a
    /// favorite. Left unchanged when it cannot be saved.
    pub fn toggle_favorite(&self, uri: &str) -> Result<bool> {
        let mut favorites = self.favorites.locked();
        let mut changed = favorites.clone();
        let favorite = changed.toggle(uri);
        changed.save(&self.data_dir)?;
        *favorites = changed;
        Ok(favorite)
    }

    /// Where the files loaded by blocks (NAM models, impulse responses) are
    /// looked for
    pub fn models_dir(&self) -> PathBuf {
        self.data_dir.join("models")
    }

    /// Saved loops of the looper
    pub fn loops_dir(&self) -> PathBuf {
        crate::audio::loop_files::dir(&self.data_dir)
    }

    /// Files the block `uri` can load from the models directory
    /// (subdirectories included), as paths relative to it, sorted
    pub fn list_files(&self, uri: &str) -> Vec<String> {
        self.list_files_where(|path| crate::plugins::scanner::accepts_file(uri, path))
    }

    /// Files of the models directory (subdirectories included) that
    /// `accepts` takes, as paths relative to it, sorted
    fn list_files_where(&self, accepts: impl Fn(&Path) -> bool) -> Vec<String> {
        /// Deeper folders are left out (a symbolic link to a parent folder
        /// would otherwise recurse until the stack overflows)
        const MAX_DEPTH: usize = 16;
        fn walk(
            dir: &Path,
            root: &Path,
            depth: usize,
            accepts: &dyn Fn(&Path) -> bool,
            out: &mut Vec<String>,
        ) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if depth < MAX_DEPTH {
                        walk(&path, root, depth + 1, accepts, out);
                    }
                } else if accepts(&path) {
                    if let Ok(relative) = path.strip_prefix(root) {
                        out.push(portable(relative));
                    }
                }
            }
        }
        let root = self.models_dir();
        let mut models = Vec::new();
        walk(&root, &root, 0, &accepts, &mut models);
        models.sort_by_key(|m| m.to_lowercase());
        models
    }

    /// Models the block `uri` can load, grouped by tone (folder): the tones
    /// of the block's own gears first, then the others of the same kind
    /// (an outboard spring tank IR in a Space block), each sorted by title
    pub fn list_packs(&self, uri: &str) -> Vec<ModelPack> {
        let gears = crate::plugins::scanner::file_block(uri).map_or(&[][..], |b| b.gears);
        let mut packs = self.packs_of(self.list_files(uri));
        // Stable: the titles stay sorted within each group
        packs.sort_by_key(|p| p.gear.as_deref().is_some_and(|g| !gears.contains(&g)));
        packs
    }

    /// `files` grouped by tone (folder), sorted by title
    fn packs_of(&self, files: Vec<String>) -> Vec<ModelPack> {
        let mut by_dir: Vec<(PathBuf, Vec<String>)> = Vec::new();
        for file in files {
            let dir = Path::new(&file)
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            match by_dir
                .iter_mut()
                .find(|(d, _)| *d == dir && !dir.as_os_str().is_empty())
            {
                Some((_, files)) => files.push(file),
                None => by_dir.push((dir, vec![file])),
            }
        }
        let root = self.models_dir();
        let mut packs: Vec<ModelPack> = by_dir
            .into_iter()
            .map(|(dir, files)| ModelPack::new(&root, &dir, files))
            .collect();
        packs.sort_by_key(|p| p.title.to_lowercase());
        packs
    }

    /// The tone `file` belongs to, with its other presets
    pub fn model_pack(&self, uri: &str, file: &str) -> Option<ModelPack> {
        let dir = Path::new(file)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let files = if dir.as_os_str().is_empty() {
            vec![file.to_string()]
        } else {
            let root = self.models_dir();
            // A file added or removed, or tone.json rewritten, changes one
            // of these times
            let modified = crate::sync::modified;
            let changed =
                modified(&root.join(&dir)).max(modified(&root.join(&dir).join("tone.json")));
            return self
                .packs
                .get_or((uri.to_string(), dir.clone()), changed, || {
                    let mut files: Vec<String> = std::fs::read_dir(root.join(&dir))
                        .ok()?
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| p.is_file() && crate::plugins::scanner::accepts_file(uri, p))
                        .filter_map(|p| Some(portable(&dir.join(p.file_name()?))))
                        .collect();
                    files.sort_by_key(|f| f.to_lowercase());
                    Some(ModelPack::new(&root, &dir, files))
                });
        };
        Some(ModelPack::new(&self.models_dir(), &dir, files))
    }

    fn session_path(&self) -> PathBuf {
        self.data_dir.join(SESSION_FILE)
    }

    /// Save the current chain so it comes back at the next start
    /// Save the session now (when quitting)
    pub fn save_session(&self) -> Result<()> {
        let changes = self.changes.load(Ordering::Relaxed);
        self.session_file.queue(self.session_json()?);
        self.session_file.flush()?;
        self.autosave.locked().saved = changes;
        Ok(())
    }

    fn session_json(&self) -> Result<Vec<u8>> {
        let chain = self.chain();
        let session = Session {
            chain: chain.to_session_chain(&self.lv2_host),
            stereo_mode: chain.stereo_mode,
            preset_id: self
                .preset_manager
                .locked()
                .current_preset()
                .map(|p| p.id.clone()),
            scene_id: self.current_setlist_id(),
            live: self.live_settings(),
            midi: self.midi_settings(),
            light_theme: self.light_theme(),
            dsp_cores: self.dsp_cores(),
            interface_input_level: self.interface_input_level(),
            legacy_interface_input_dbu: None,
            looper: self.looper_settings(),
            rig_author: self.rig_author(),
        };
        std::fs::create_dir_all(&self.data_dir)?;
        Ok(serde_json::to_vec_pretty(&session)?)
    }

    /// Save the session in the background once changes settle (the
    /// pedalboard is usually switched off without quitting the app): a
    /// moment after the last one, and regularly while they go on (an
    /// expression pedal, a MIDI clock), sparing the SD card. Call it often.
    pub fn autosave(&self) -> Result<()> {
        let changes = self.changes.load(Ordering::Relaxed);
        let now = std::time::Instant::now();
        let mut autosave = self.autosave.locked();
        if changes == autosave.saved {
            autosave.waiting_since = None;
            return Ok(());
        }
        if autosave.seen != changes {
            autosave.seen = changes;
            autosave.last_change = Some(now);
        }
        let since = |t: Option<std::time::Instant>| {
            t.map_or(Duration::ZERO, |t| now.saturating_duration_since(t))
        };
        let waiting = since(Some(*autosave.waiting_since.get_or_insert(now)));
        if since(autosave.last_change) < AUTOSAVE_QUIET && waiting < AUTOSAVE_MAX_DELAY {
            return Ok(());
        }
        autosave.saved = changes;
        autosave.waiting_since = None;
        drop(autosave);
        self.session_file.queue(self.session_json()?);
        Ok(())
    }

    /// Restore the chain of the last session, if any
    pub fn restore_session(&self) -> Result<bool> {
        let path = self.session_path();
        if !path.exists() {
            return Ok(false);
        }
        let session: Session = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        *self.live.locked() = session.live;
        self.send_spillover();
        self.light_theme
            .store(session.light_theme, Ordering::Relaxed);
        self.dsp_cores.store(session.dsp_cores, Ordering::Relaxed);
        // An older session's +12 dBu is the default it always wrote, not
        // a level the user set
        let level = session.interface_input_level.or(session
            .legacy_interface_input_dbu
            .filter(|&dbu| dbu != crate::plugins::interface_level::DEFAULT));
        self.store_interface_input_level(level);
        self.looper.locked().set_settings(session.looper);
        *self.rig_author.locked() = session.rig_author;
        let mut midi = session.midi;
        if midi.channel > 16 {
            midi.channel = crate::midi::OMNI;
        }
        *self.midi.locked() = midi;
        if let Some(scene_id) = &session.scene_id {
            if let Err(e) = self.load_setlist(scene_id) {
                warn!(
                    id = %scene_id,
                    error = format_args!("{e:#}"),
                    "Setlist of the last session not restored"
                );
            }
        }
        if let Some(preset_id) = &session.preset_id {
            // Only marks it as current; the chain below may contain unsaved edits
            if let Err(e) = self.preset_manager.locked().load_preset(preset_id) {
                warn!(
                    id = %preset_id,
                    error = format_args!("{e:#}"),
                    "Preset of the last session not found"
                );
            }
        }
        let state = EffectChainState::from_preset_chain(
            &session.chain,
            &self.lv2_host,
            session.stereo_mode,
        );
        self.load_chain(state)?;
        // Unsaved edits of the last session are told from the preset saved
        let preset = self.preset_manager.locked().current_preset().cloned();
        if let Some(preset) = preset {
            self.set_saved(self.chain_of(&preset));
        }
        self.autosave.locked().saved = self.changes.load(Ordering::Relaxed);
        Ok(true)
    }

    /// Connect to the audio engine and send it the current chain
    pub fn set_audio_control(&self, control: ChainControl) {
        self.audio.locked().control = Some(control);
        self.send_spillover();
        let chain = self.effect_chain.locked();
        self.send_spec(&chain);
    }

    /// Tell the audio engine whether a preset change spills over
    fn send_spillover(&self) {
        let on = self.live_settings().spillover;
        if let Some(control) = &self.audio.locked().control {
            control.spillover.store(on, Ordering::Relaxed);
        }
    }

    /// Next error reported by the audio side (plugin failing to load...)
    pub fn poll_audio_error(&self) -> Option<String> {
        let audio = self.audio.locked();
        audio.control.as_ref()?.error_rx.try_recv().ok()
    }

    /// Measure a plugin's response on the chain builder (see
    /// plugins::response); false when the audio engine is not running
    pub fn measure_response(&self, probe: crate::plugins::response::Probe) -> bool {
        let audio = self.audio.locked();
        audio
            .control
            .as_ref()
            .is_some_and(|control| control.probe_tx.send(probe).is_ok())
    }

    /// Send the whole chain to be rebuilt. Called with the chain locked so
    /// that specs and commands are sent in the order they were made.
    fn send_spec(&self, chain: &EffectChainState) {
        let mut audio = self.audio.locked();
        audio.generation += 1;
        let spec = self.spec(chain, audio.generation);
        if let Some(control) = &audio.control {
            if control.spec_tx.send(spec).is_err() {
                warn!("Audio engine stopped; chain not sent");
            }
        }
    }

    fn spec(&self, chain: &EffectChainState, generation: u64) -> ChainSpec {
        ChainSpec {
            generation,
            nodes: chain.nodes.clone(),
            params: chain.params.clone(),
            files: chain
                .files
                .iter()
                .map(|(id, file)| (*id, self.models_dir().join(file)))
                .collect(),
            param_files: chain
                .param_files
                .iter()
                .map(|(id, files)| {
                    let files = files
                        .iter()
                        .map(|(param, file)| (param.clone(), self.models_dir().join(file)))
                        .collect();
                    (*id, files)
                })
                .collect(),
            stereo: chain.stereo_mode,
            bpm: chain.bpm,
            trails: chain.trails.clone(),
        }
    }

    /// Mono or stereo signal around each block of `chain`, as the audio
    /// chain routes it
    pub fn signal_map(&self, chain: &EffectChainState) -> SignalMap {
        SignalMap::new(&self.spec(chain, 0), &self.lv2_host)
    }

    /// Hand a MIDI message to the plugins that take MIDI, if it is for them
    /// (MIDI threads; never blocks)
    pub fn forward_midi(&self, bytes: &[u8]) {
        let settings = *self.midi.locked();
        let Some(message) = crate::midi::for_plugins(bytes, &settings) else {
            return;
        };
        if let Some(control) = &self.audio.locked().control {
            // Dropped if the queue is full: the audio callback has stopped
            let _ = control.midi_tx.try_send(message);
        }
    }

    fn send_command(&self, command: ChainCommand) {
        let audio = self.audio.locked();
        if let Some(control) = &audio.control {
            // Never block the UI: the queue only fills up if the audio
            // callback has stopped
            let _ = control.command_tx.try_send((audio.generation, command));
        }
    }

    /// Apply a structural edit and rebuild the audio chain
    fn edit<T>(&self, f: impl FnOnce(&mut EffectChainState) -> Result<T>) -> Result<T> {
        let mut chain = self.effect_chain.locked();
        let result = f(&mut chain)?;
        self.send_spec(&chain);
        self.mark_dirty();
        Ok(result)
    }

    /// Apply a live edit and send the matching command
    fn tweak<T>(
        &self,
        f: impl FnOnce(&mut EffectChainState) -> Result<(T, ChainCommand)>,
    ) -> Result<T> {
        let mut chain = self.effect_chain.locked();
        let (result, command) = f(&mut chain)?;
        self.send_command(command);
        self.mark_dirty();
        Ok(result)
    }

    /// The session changed: save it at a next autosave
    fn mark_dirty(&self) {
        self.changes.fetch_add(1, Ordering::Relaxed);
    }

    /// Parameter values of a new block: its defaults, at the current tempo
    fn defaults_for(&self, uri: &str) -> Result<Vec<f32>> {
        let scanner = self.lv2_host.scanner();
        let info = scanner
            .find_by_uri(uri)
            .ok_or_else(|| anyhow!("Plugin not found: {}", uri))?;
        let mut values = info.default_parameters();
        let bpm = self.effect_chain.locked().bpm;
        for (index, tempo) in info.tempo_values(bpm) {
            if let Some(value) = values.get_mut(index) {
                *value = tempo;
            }
        }
        Ok(values)
    }

    /// Positions and values at `bpm` of the parameters of `uri` that
    /// follow the tempo
    fn tempo_values(&self, uri: &str, bpm: f32) -> Vec<(usize, f32)> {
        self.lv2_host
            .scanner()
            .find_by_uri(uri)
            .map(|info| info.tempo_values(bpm))
            .unwrap_or_default()
    }

    /// Snapshot of the chain for display
    pub fn chain(&self) -> EffectChainState {
        self.effect_chain.locked().clone()
    }

    pub fn plugin_name(&self, uri: &str) -> String {
        crate::plugins::lv2_host::plugin_name(&self.lv2_host, uri)
    }

    pub fn plugin_category(&self, uri: &str) -> Option<crate::plugins::scanner::PluginCategory> {
        self.lv2_host
            .scanner()
            .find_by_uri(uri)
            .map(|info| info.category.clone())
    }

    /// The OpenRig FX look of plugin `uri`; `None`: the generic look
    pub fn plugin_faceplate(&self, uri: &str) -> Option<crate::plugins::faceplate::Faceplate> {
        self.lv2_host
            .scanner()
            .find_by_uri(uri)
            .and_then(|info| info.faceplate.clone())
    }

    // === Chain editing ===

    /// Append a block at the end of the main chain
    pub fn add_plugin(&self, uri: &str) -> Result<usize> {
        self.insert_plugin(None, uri)
    }

    /// Add a block right after node `after` (in its split branch when it
    /// is in one), or at the end of the main chain (`None`, or a node no
    /// longer in the chain)
    pub fn insert_plugin(&self, after: Option<usize>, uri: &str) -> Result<usize> {
        let defaults = self.defaults_for(uri)?;
        let id = self.edit(|c| c.insert_plugin(c.place_after(after), uri, defaults))?;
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
        self.edit(|c| c.add_to_split(split_id, top, uri, defaults))
    }

    pub fn remove_node(&self, instance_id: usize) -> Result<()> {
        let before = self.effect_chain.locked().clone();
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
            self.send_spec(&chain);
        } else {
            self.send_command(ChainCommand::SetSplitPan {
                instance_id: split_id,
                pan,
            });
        }
        self.mark_dirty();
        Ok((pan, rebuild))
    }

    /// Choose the model of a block (None to unload it); rebuilds the chain
    /// since loading a model is not real-time safe
    pub fn set_plugin_file(&self, instance_id: usize, file: Option<String>) -> Result<()> {
        self.edit(|c| {
            match c.find(instance_id) {
                Some(ChainNode::Plugin { .. }) => {}
                _ => return Err(anyhow!("Plugin {} not found", instance_id)),
            }
            match file {
                Some(file) => c.files.insert(instance_id, file),
                None => c.files.remove(&instance_id),
            };
            Ok(())
        })
    }

    /// Files chosen for the LV2 file parameters of a block, by parameter URI
    pub fn param_files(&self, instance_id: usize) -> BTreeMap<String, String> {
        self.effect_chain
            .locked()
            .param_files
            .get(&instance_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Choose the file of an LV2 file parameter (None to clear it, which
    /// only takes effect on a new instance); rebuilds the chain, whose new
    /// instance loads it before it plays
    pub fn set_param_file(
        &self,
        instance_id: usize,
        param: &str,
        file: Option<String>,
    ) -> Result<()> {
        self.edit(|c| {
            match c.find(instance_id) {
                Some(ChainNode::Plugin { .. }) => {}
                _ => return Err(anyhow!("Plugin {} not found", instance_id)),
            }
            let files = c.param_files.entry(instance_id).or_default();
            match file {
                Some(file) => files.insert(param.to_string(), file),
                None => files.remove(param),
            };
            if files.is_empty() {
                c.param_files.remove(&instance_id);
            }
            Ok(())
        })
    }

    /// Files a block's LV2 file parameter `param` can load from the models
    /// directory, grouped by folder like the models of the built-in blocks
    pub fn list_param_packs(&self, uri: &str, param: &str) -> Vec<ModelPack> {
        let Some(file_param) = self
            .lv2_host
            .scanner()
            .find_by_uri(uri)
            .and_then(|info| info.file_params.iter().find(|p| p.uri == param).cloned())
        else {
            return Vec::new();
        };
        self.packs_of(self.list_files_where(|path| file_param.accepts(path)))
    }

    // === Block settings: saved by the user, or shipped by the plugin ===

    /// URI of the plugin of block `instance_id`
    /// URI of the plugin block `instance_id`, without cloning the chain
    pub fn plugin_uri(&self, instance_id: usize) -> Option<String> {
        match self.effect_chain.locked().find(instance_id)? {
            ChainNode::Plugin { uri, .. } => Some(uri.clone()),
            ChainNode::Split { .. } => None,
        }
    }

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
    /// name as saved. Values that follow the tempo are left out.
    pub fn save_block_setting(&self, instance_id: usize, name: &str) -> Result<String> {
        let name = crate::presets::block::clean_name(name)?;
        let (uri, preset) = {
            let c = self.effect_chain.locked();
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
        )
    }

    /// Set the values `value_of` gives by port symbol (clamped to the
    /// port's range) and the files of block `instance_id`. What it leaves
    /// out keeps its value, as do the values following the tempo. Live
    /// commands when only values change (tails ring on), a rebuild when a
    /// file does, since loading one is not real-time safe.
    fn load_block_values(
        &self,
        instance_id: usize,
        uri: &str,
        value_of: impl Fn(&str) -> Option<f32>,
        file: Option<String>,
        files: Vec<(String, String)>,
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
        let saved_files = c.param_files.get(&instance_id);
        let new_file = file
            .as_ref()
            .is_some_and(|f| c.files.get(&instance_id) != Some(f))
            || files
                .iter()
                .any(|(param, f)| saved_files.and_then(|s| s.get(param)) != Some(f));
        let changed: Vec<(usize, f32)> = values
            .iter()
            .enumerate()
            .filter(|&(i, v)| c.parameters(instance_id).get(i) != Some(v))
            .map(|(i, &v)| (i, v))
            .collect();
        let live = !new_file
            && c.parameters(instance_id).len() == values.len()
            && changed.len() <= super::scenes::MAX_COMMANDS;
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
            if !files.is_empty() {
                c.param_files.entry(instance_id).or_default().extend(files);
            }
            self.send_spec(&c);
        }
        self.mark_dirty();
        Ok(())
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

    /// Recall scene `slot` of the preset, live (see `state::scenes`)
    pub fn select_scene(&self, slot: usize) -> Result<()> {
        let edits = self.live_settings().scene_edits;
        let mut chain = self.effect_chain.locked();
        let switch = chain.select_scene(slot, edits)?;
        if switch.rebuild {
            self.send_spec(&chain);
        } else {
            for command in switch.commands {
                self.send_command(command);
            }
        }
        self.mark_dirty();
        Ok(())
    }

    pub fn rename_scene(&self, slot: usize, name: &str) -> Result<()> {
        self.effect_chain.locked().rename_scene(slot, name)?;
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
    fn set_saved(&self, chain: EffectChainState) {
        *self.saved.locked() = chain;
        *self.edits.locked() = None;
    }

    // === Tempo ===

    pub fn tempo(&self) -> f32 {
        self.effect_chain.locked().bpm
    }

    /// Set the tempo of the preset; returns it clamped
    pub fn set_tempo(&self, bpm: f32) -> f32 {
        let bpm = super::tempo::clamp_bpm(bpm);
        let mut chain = self.effect_chain.locked();
        if chain.bpm != bpm {
            self.send_command(ChainCommand::SetTempo { bpm });
            for command in chain.apply_tempo(bpm, |uri| self.tempo_values(uri, bpm)) {
                self.send_command(command);
            }
            self.mark_dirty();
        }
        bpm
    }

    /// A tap of the tap tempo key or switch: the new tempo, once two taps
    /// are in
    pub fn tap_tempo(&self) -> Option<f32> {
        let bpm = self.tap.locked().tap(std::time::Instant::now());
        let bpm = bpm.map(|bpm| self.set_tempo(bpm.round()));
        // The tap lands on a beat: the beats of the transport move to it
        self.send_command(ChainCommand::Transport(TransportEvent::Beat));
        bpm
    }

    /// A MIDI Start: the transport goes back to the first beat of a bar
    pub fn transport_start(&self) {
        self.send_command(ChainCommand::Transport(TransportEvent::Start));
    }

    // === Looper ===

    /// Run a looper control (see [`Looper::control`]) at the current tempo
    pub fn looper_control<R>(&self, f: impl FnOnce(&mut Looper) -> R) -> R {
        let bpm = self.tempo();
        Looper::control(&self.looper, |looper| {
            looper.set_tempo(bpm);
            f(looper)
        })
    }

    pub fn looper_settings(&self) -> LooperSettings {
        self.looper.locked().settings()
    }

    pub fn set_looper_settings(&self, settings: LooperSettings) {
        self.looper.locked().set_settings(settings);
        self.mark_dirty();
    }

    // === Footswitches ===

    pub fn live_settings(&self) -> LiveSettings {
        *self.live.locked()
    }

    pub fn set_footswitch_mode(&self, mode: FootswitchMode) {
        self.live.locked().mode = mode;
        self.mark_dirty();
    }

    pub fn light_theme(&self) -> bool {
        self.light_theme.load(Ordering::Relaxed)
    }

    pub fn set_light_theme(&self, on: bool) {
        self.light_theme.store(on, Ordering::Relaxed);
        self.mark_dirty();
    }

    /// Name written as the author of exported rigs ("" when not set)
    pub fn rig_author(&self) -> String {
        self.rig_author.locked().clone()
    }

    /// Set the author of exported rigs, kept with the session
    pub fn set_rig_author(&self, name: &str) {
        let name: String = name
            .trim()
            .chars()
            .take(crate::rigs::format::limits::SHORT_TEXT)
            .collect();
        *self.rig_author.locked() = name;
        self.mark_dirty();
    }

    /// Cores the effect chain may use, 0 for all of them
    pub fn dsp_cores(&self) -> usize {
        self.dsp_cores.load(Ordering::Relaxed)
    }

    /// Use `cores` for the effect chain (0: all of them, up to the pool size)
    pub fn set_dsp_cores(&self, cores: usize) {
        self.dsp_cores.store(cores, Ordering::Relaxed);
        self.apply_dsp_cores();
        self.mark_dirty();
    }

    /// Level (dBu) at which the audio interface input reaches 0 dBFS, if
    /// set (see `plugins::interface_level`)
    pub fn interface_input_level(&self) -> Option<f32> {
        let level = f32::from_bits(self.interface_input_level.load(Ordering::Relaxed));
        level.is_finite().then_some(level)
    }

    /// Set the interface input level (dBu, kept in range), or clear it: the
    /// blocks playing follow it at once
    pub fn set_interface_input_level(&self, level: Option<f32>) {
        self.store_interface_input_level(level);
        self.apply_interface_input_level();
        self.mark_dirty();
    }

    fn store_interface_input_level(&self, level: Option<f32>) {
        let level = level.map(crate::plugins::interface_level::clamp);
        self.interface_input_level
            .store(level.unwrap_or(f32::NAN).to_bits(), Ordering::Relaxed);
    }

    /// Hand the saved interface input level to the blocks
    pub fn apply_interface_input_level(&self) {
        crate::plugins::interface_level::set(self.interface_input_level());
    }

    /// Start or resize the DSP workers to the saved core count
    pub fn apply_dsp_cores(&self) {
        let workers = match self.dsp_cores() {
            0 => crate::audio::dsp_pool::default_workers(),
            cores => cores - 1,
        };
        crate::audio::dsp_pool::start(workers);
    }

    pub fn set_tap_switch(&self, on: bool) {
        self.live.locked().tap_switch = on;
        self.mark_dirty();
    }

    /// Let the delays and reverbs of a preset ring out when another one
    /// is loaded, or cut them
    pub fn set_spillover(&self, on: bool) {
        self.live.locked().spillover = on;
        self.send_spillover();
        self.mark_dirty();
    }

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
        let chain = self.chain();
        // The flat list of the first versions is read, no longer written
        preset.plugins.clear();
        preset.stereo_mode = chain.stereo_mode;
        preset.chain = Some(chain.to_preset_chain(&self.lv2_host));
    }

    /// Replace the chain with a loaded one
    fn load_chain(&self, state: EffectChainState) -> Result<()> {
        self.loads.fetch_add(1, Ordering::Relaxed);
        self.set_saved(state.clone());
        self.edit(|c| {
            *c = state;
            Ok(())
        })
    }

    /// The chain of a saved preset
    fn chain_of(&self, preset: &Preset) -> EffectChainState {
        match &preset.chain {
            Some(chain) => {
                EffectChainState::from_preset_chain(chain, &self.lv2_host, preset.stereo_mode)
            }
            None => EffectChainState::from_plugin_configs(
                &preset.plugins,
                &self.lv2_host,
                preset.stereo_mode,
            ),
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    const OD: &str = "urn:pedalboard:demo:overdrive";
    const DELAY: &str = "urn:pedalboard:demo:delay";

    fn state() -> (AppState, PathBuf) {
        let dir = std::env::temp_dir().join(format!("pedalboard-test-{}", uuid::Uuid::new_v4()));
        let state = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
        (state, dir)
    }

    /// Empty the chain, keeping the stereo mode and the tempo
    fn clear_chain(state: &AppState) {
        let _ = state.edit(|c| {
            let (stereo_mode, bpm) = (c.stereo_mode, c.bpm);
            *c = EffectChainState {
                stereo_mode,
                bpm,
                ..Default::default()
            };
            Ok(())
        });
    }

    #[test]
    fn edits_nested_splits_by_id() {
        let mut chain = EffectChainState::new();
        let od = chain.add_plugin(OD, vec![0.5]);
        let split = chain.add_split(SplitType::Ab);
        let a = chain.add_to_split(split, true, DELAY, vec![]).unwrap();
        let b = chain.add_to_split(split, false, OD, vec![0.1]).unwrap();
        assert!(chain.add_to_split(od, true, DELAY, vec![]).is_err());

        let ids: Vec<usize> = chain
            .plugins()
            .into_iter()
            .map(ChainNode::instance_id)
            .collect();
        assert_eq!(ids, vec![od, a, b]);
        assert!(!chain.toggle_split_ab(split).unwrap());
        assert_eq!(chain.set_split_mix(split, 3.0).unwrap(), 1.0);

        chain.remove(split).unwrap();
        assert_eq!(chain.plugin_count(), 1);
        assert!(!chain.params.contains_key(&b));
    }

    #[test]
    fn spillover_is_on_by_default_and_reaches_the_audio_engine() {
        // Sessions from before the setting keep spilling over
        let live: LiveSettings = serde_json::from_str("{}").unwrap();
        assert!(live.spillover);

        let (state, _dir) = state();
        let spillover = Arc::new(AtomicBool::new(false));
        state.set_audio_control(ChainControl {
            spec_tx: crossbeam_channel::unbounded().0,
            command_tx: crossbeam_channel::unbounded().0,
            midi_tx: crossbeam_channel::unbounded().0,
            error_rx: crossbeam_channel::unbounded().1,
            probe_tx: crossbeam_channel::unbounded().0,
            spillover: spillover.clone(),
        });
        assert!(spillover.load(Ordering::Relaxed));
        state.set_spillover(false);
        assert!(!spillover.load(Ordering::Relaxed));
        assert!(!state.live_settings().spillover);
    }

    #[test]
    fn audio_receives_specs_and_commands() {
        let (state, dir) = state();
        let (spec_tx, spec_rx) = crossbeam_channel::unbounded();
        let (command_tx, command_rx) = crossbeam_channel::unbounded();
        let (_error_tx, error_rx) = crossbeam_channel::unbounded();
        let (midi_tx, _midi_rx) = crossbeam_channel::unbounded();
        state.set_audio_control(ChainControl {
            spec_tx,
            command_tx,
            midi_tx,
            error_rx,
            probe_tx: crossbeam_channel::unbounded().0,
            spillover: Default::default(),
        });
        assert_eq!(spec_rx.try_recv().unwrap().generation, 1);

        let id = state.add_plugin(OD).unwrap();
        let spec = spec_rx.try_recv().unwrap();
        assert_eq!((spec.generation, spec.nodes.len()), (2, 1));
        assert_eq!(spec.params[&id].len(), 5);

        // Clamped to the port range
        assert_eq!(state.set_parameter(id, 0, 9.0).unwrap(), 1.0);
        assert!(state.toggle_bypass(id).unwrap());
        assert_eq!(
            command_rx.try_iter().collect::<Vec<_>>(),
            vec![
                (
                    2,
                    ChainCommand::SetParameter {
                        instance_id: id,
                        index: 0,
                        value: 1.0
                    }
                ),
                (
                    2,
                    ChainCommand::SetEnabled {
                        instance_id: id,
                        enabled: false
                    }
                ),
            ]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn nodes_move_anywhere_in_the_tree() {
        let (state, _dir) = state();
        let uri = OD;
        let a = state.add_plugin(uri).unwrap();
        let b = state.add_plugin(uri).unwrap();
        let split = state.add_split(SplitType::Mix).unwrap();
        let c = state.add_plugin_to_split(split, true, uri).unwrap();
        let ids =
            |nodes: &[ChainNode]| nodes.iter().map(ChainNode::instance_id).collect::<Vec<_>>();
        let main = |index| ChainPlace {
            parent: None,
            index,
        };

        // Forward in the same chain: the index counts the node itself
        state.move_node_to(a, main(2)).unwrap();
        assert_eq!(ids(&state.chain().nodes), [b, a, split]);
        // Into the empty bottom branch, then back out
        state
            .move_node_to(
                b,
                ChainPlace {
                    parent: Some((split, false)),
                    index: 0,
                },
            )
            .unwrap();
        let chain = state.chain();
        assert_eq!(ids(&chain.nodes), [a, split]);
        assert_eq!(
            chain.place_of(b),
            Some(ChainPlace {
                parent: Some((split, false)),
                index: 0
            })
        );
        state.move_node_to(c, main(0)).unwrap();
        assert_eq!(ids(&state.chain().nodes), [c, a, split]);
        // A split never goes into itself
        assert!(state
            .move_node_to(
                split,
                ChainPlace {
                    parent: Some((split, true)),
                    index: 0
                }
            )
            .is_err());
        // Colours follow the block and go with it
        state.set_color(a, Some("red".into()));
        state.remove_node(a).unwrap();
        assert!(state.chain().colors.is_empty());
    }

    #[test]
    fn blocks_are_added_after_the_selected_one() {
        let (state, _dir) = state();
        let a = state.add_plugin(OD).unwrap();
        let b = state.add_plugin(OD).unwrap();
        let ids =
            |nodes: &[ChainNode]| nodes.iter().map(ChainNode::instance_id).collect::<Vec<_>>();

        // Between two blocks of the main chain
        let c = state.insert_plugin(Some(a), DELAY).unwrap();
        assert_eq!(ids(&state.chain().nodes), [a, c, b]);
        // Nothing selected, or a block that is gone: at the end
        let d = state.insert_plugin(None, DELAY).unwrap();
        let e = state.insert_plugin(Some(9999), DELAY).unwrap();
        assert_eq!(ids(&state.chain().nodes), [a, c, b, d, e]);

        // A split goes after the selected block too, and a block after a
        // split goes after the whole split
        let split = state.insert_split(Some(a), SplitType::Mix).unwrap();
        let f = state.insert_plugin(Some(split), OD).unwrap();
        assert_eq!(ids(&state.chain().nodes), [a, split, f, c, b, d, e]);

        // Inside a branch: right after the selected block of the branch
        let top = state.add_plugin_to_split(split, true, OD).unwrap();
        let bottom = state.add_plugin_to_split(split, false, OD).unwrap();
        let g = state.insert_plugin(Some(top), DELAY).unwrap();
        let h = state.insert_plugin(Some(bottom), DELAY).unwrap();
        let chain = state.chain();
        assert_eq!(
            chain.place_of(g),
            Some(ChainPlace {
                parent: Some((split, true)),
                index: 1
            })
        );
        assert_eq!(
            chain.place_of(h),
            Some(ChainPlace {
                parent: Some((split, false)),
                index: 1
            })
        );
        // The new block has its own default values
        assert!(chain.params.contains_key(&g));
    }

    #[test]
    fn a_refused_insert_leaves_nothing_behind() {
        let mut chain = EffectChainState::new();
        let a = chain.add_plugin(OD, vec![0.5]);
        let next = chain.next_instance_id;
        let far = ChainPlace {
            parent: None,
            index: 5,
        };
        assert!(chain.insert_plugin(far, OD, vec![0.1]).is_err());
        let inside_a_block = ChainPlace {
            parent: Some((a, true)),
            index: 0,
        };
        assert!(chain.insert_split(inside_a_block, SplitType::Ab).is_err());
        assert_eq!(chain.next_instance_id, next);
        assert_eq!(chain.params.len(), 1);
        assert_eq!(chain.nodes.len(), 1);
    }

    #[test]
    fn irs_of_any_gear_load_in_every_ir_block() {
        use crate::plugins::scanner::{IR_SPACE_URI, IR_URI, NAM_URI};
        let (state, _dir) = state();
        let models = state.models_dir();
        // Shared rig "Texas Two-Amp Blues": TONE3000 files the spring tank
        // under "outboard"
        let spring = "Tone3000/Outboard/Fender Spring Reverb Tank [36034]";
        let cab = "Tone3000/Cabs/Deluxe Oxford [27465]";
        for (dir, title, gear) in [
            (spring, "Fender Spring Reverb Tank", "outboard"),
            (cab, "Deluxe Oxford", "cab"),
        ] {
            std::fs::create_dir_all(models.join(dir)).unwrap();
            std::fs::write(
                models.join(dir).join("tone.json"),
                format!(
                    r#"{{"title":"{title}","gear":"{gear}","source":"Downloaded from TONE3000 (https://www.tone3000.com)"}}"#
                ),
            )
            .unwrap();
        }
        std::fs::write(models.join(spring).join("Dwell 05 [172680].wav"), "").unwrap();
        // Extension case does not matter
        std::fs::write(models.join(cab).join("LEAN.WAV"), "").unwrap();

        let titles =
            |uri| -> Vec<String> { state.list_packs(uri).into_iter().map(|p| p.title).collect() };
        assert_eq!(
            titles(IR_SPACE_URI),
            ["Fender Spring Reverb Tank", "Deluxe Oxford"]
        );
        assert_eq!(
            titles(IR_URI),
            ["Deluxe Oxford", "Fender Spring Reverb Tank"]
        );
        assert!(titles(NAM_URI).is_empty());
    }

    #[test]
    fn models_are_grouped_by_tone() {
        use crate::plugins::scanner::{NAM_AMP_CAB_URI, NAM_PEDAL_URI, NAM_URI};
        let (state, dir) = state();
        let models = state.models_dir();
        let boss = "Tone3000/Pedals/Boss MT-2 [96210]";
        let plexi = "Tone3000/Amps/Plexi [1]";
        let combo = "Tone3000/Amps + cabs/AC30 [2]";
        for d in [boss, plexi, combo, "MyRig"] {
            std::fs::create_dir_all(models.join(d)).unwrap();
        }
        let info = |title: &str, gear: &str| {
            format!(
                r#"{{"title":"{title}","creator":"bob","gear":"{gear}","source":"Downloaded from TONE3000 (https://www.tone3000.com)"}}"#
            )
        };
        std::fs::write(
            models.join(boss).join("tone.json"),
            info("Boss Metal Zone MT-2", "pedal"),
        )
        .unwrap();
        std::fs::write(models.join(plexi).join("tone.json"), info("Plexi", "amp")).unwrap();
        std::fs::write(models.join(plexi).join("picture.png"), "png").unwrap();
        std::fs::write(
            models.join(combo).join("tone.json"),
            info("AC30", "amp-cab"),
        )
        .unwrap();
        for file in [
            format!("{boss}/B.nam"),
            format!("{boss}/A.nam"),
            format!("{plexi}/Crunch.nam"),
            format!("{combo}/Top Boost.nam"),
            "mine.nam".into(),
            "MyRig/clean.nam".into(),
        ] {
            std::fs::write(models.join(file), "{}").unwrap();
        }

        let titles =
            |uri| -> Vec<String> { state.list_packs(uri).into_iter().map(|p| p.title).collect() };
        // Every NAM model loads in every NAM block: the tones of the
        // block's gear come first, the user's own files with them, then
        // the other gears
        assert_eq!(
            titles(NAM_URI),
            ["mine", "MyRig", "Plexi", "AC30", "Boss Metal Zone MT-2"]
        );
        assert_eq!(
            titles(NAM_AMP_CAB_URI),
            ["AC30", "mine", "MyRig", "Boss Metal Zone MT-2", "Plexi"]
        );
        assert_eq!(
            titles(NAM_PEDAL_URI),
            ["Boss Metal Zone MT-2", "mine", "MyRig", "AC30", "Plexi"]
        );

        let pack = state
            .model_pack(NAM_PEDAL_URI, &format!("{boss}/B.nam"))
            .unwrap();
        assert_eq!(pack.creator.as_deref(), Some("bob"));
        assert_eq!(pack.picture, None);
        let plexi_pack = state
            .model_pack(NAM_URI, &format!("{plexi}/Crunch.nam"))
            .unwrap();
        assert_eq!(
            plexi_pack.picture,
            Some(models.join(plexi).join("picture.png"))
        );
        // The picture is not a preset
        assert_eq!(plexi_pack.files, [format!("{plexi}/Crunch.nam")]);
        assert!(pack.tone3000);
        assert!(
            !state
                .model_pack(NAM_URI, "MyRig/clean.nam")
                .unwrap()
                .tone3000
        );
        assert_eq!(
            pack.files,
            [format!("{boss}/A.nam"), format!("{boss}/B.nam")]
        );
        assert_eq!(ModelPack::preset_name(&pack.files[0]), "A");
        assert_eq!(
            state.model_pack(NAM_URI, "MyRig/clean.nam").unwrap().title,
            "MyRig"
        );

        let labels = |files: &[&str]| {
            ModelPack {
                title: String::new(),
                creator: None,
                gear: None,
                picture: None,
                tone3000: false,
                files: files.iter().map(|f| f.to_string()).collect(),
            }
            .preset_labels()
        };
        assert_eq!(
            labels(&["a/Boss MT-2 - All Noon.nam", "a/Boss MT-2 - Doom Metal.nam"]),
            ["All Noon", "Doom Metal"]
        );
        assert_eq!(
            labels(&[
                "a/Peavey 5150 Blackletter Red.nam",
                "a/Peavey 5150 Blockletter Red.nam"
            ]),
            ["Blackletter Red", "Blockletter Red"]
        );
        assert_eq!(
            labels(&["a/TF V30 - 57.wav", "a/TF V30 545 3.wav"]),
            ["- 57", "545 3"].map(|l| l.trim_start_matches([' ', '-']))
        );
        let short = |title: &str| {
            ModelPack {
                title: title.into(),
                creator: None,
                gear: None,
                picture: None,
                tone3000: false,
                files: vec![],
            }
            .short_title()
        };
        assert_eq!(
            short("Mesa Boogie 2x12 V30 - XR IR PACK"),
            "Mesa Boogie 2x12 V30"
        );
        assert_eq!(short("Fortin 3.33 (2026)"), "Fortin 3.33");
        assert_eq!(short("Boss SD-1"), "Boss SD-1");
        // Nothing left once trimmed: keep the full names
        assert_eq!(labels(&["a/Red.nam", "a/Red 2.nam"]), ["Red", "Red 2"]);
        // A space of more than one byte is cut after, not inside
        assert_eq!(
            labels(&["a/Amp\u{a0}Clean.nam", "a/Amp\u{a0}Crunch.nam"]),
            ["Clean", "Crunch"]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn model_files_are_saved_and_cleaned() {
        let (state, dir) = state();
        std::fs::create_dir_all(state.models_dir().join("Tone3000")).unwrap();
        for name in ["Tone3000/Plexi.nam", "b.json", "cab.wav"] {
            std::fs::write(state.models_dir().join(name), "{}").unwrap();
        }
        assert_eq!(
            state.list_files(crate::plugins::scanner::NAM_URI),
            vec!["b.json", "Tone3000/Plexi.nam"]
        );
        assert_eq!(
            state.list_files(crate::plugins::scanner::IR_URI),
            vec!["cab.wav"]
        );

        let amp = state.add_plugin(OD).unwrap();
        state
            .set_plugin_file(amp, Some("Tone3000/Plexi.nam".into()))
            .unwrap();
        let id = state.save_preset("Amp".into()).unwrap();
        state.save_session().unwrap();

        clear_chain(&state);
        state.load_preset(&id).unwrap();
        assert_eq!(
            state.chain().files.get(&amp).map(String::as_str),
            Some("Tone3000/Plexi.nam")
        );
        clear_chain(&state);
        assert!(state.restore_session().unwrap());
        assert_eq!(
            state.chain().files.get(&amp).map(String::as_str),
            Some("Tone3000/Plexi.nam")
        );

        state.remove_node(amp).unwrap();
        assert!(state.chain().files.is_empty());
        assert!(state.set_plugin_file(amp, None).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn removing_a_block_can_be_undone() {
        let host = Lv2Host::with_scanner(crate::plugins::scanner::PluginScanner::from_plugins([
            fx_plugin(&[("gain", 0.0)]),
        ]));
        let dir = std::env::temp_dir().join(format!("pedalboard-test-{}", uuid::Uuid::new_v4()));
        let state = AppState::with_host(Arc::new(host), dir.clone()).unwrap();
        let first = state.add_plugin(FX).unwrap();
        let second = state.add_plugin(FX).unwrap();
        state.set_parameter(first, 0, 0.5).unwrap();
        state.set_color(first, Some("red".into()));

        assert!(!state.undo_remove().unwrap(), "nothing removed yet");
        state.remove_node(first).unwrap();
        assert!(state.chain().find(first).is_none());
        assert!(state.undo_remove().unwrap());
        let chain = state.chain();
        // Back in its place, with its settings
        assert_eq!(chain.nodes[0].instance_id(), first);
        assert_eq!(chain.nodes[1].instance_id(), second);
        assert_eq!(chain.params[&first], [0.5]);
        assert_eq!(chain.colors[&first], "red");
        assert!(!state.undo_remove().unwrap(), "undone once only");

        // Not after another change
        state.remove_node(second).unwrap();
        state.set_parameter(first, 0, 0.25).unwrap();
        assert!(!state.undo_remove().unwrap());
        assert!(state.chain().find(second).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lv2_file_params_are_saved_and_cleaned() {
        const MODEL: &str = "urn:test:fx#model";
        let mut info = fx_plugin(&[("gain", 0.0)]);
        info.file_params = vec![crate::plugins::scanner::FileParam {
            uri: MODEL.to_string(),
            label: "Model".to_string(),
            extensions: crate::plugins::scanner::file_type_extensions("nammodel"),
        }];
        let host =
            Lv2Host::with_scanner(crate::plugins::scanner::PluginScanner::from_plugins([info]));
        let dir = std::env::temp_dir().join(format!("pedalboard-test-{}", uuid::Uuid::new_v4()));
        let state = AppState::with_host(Arc::new(host), dir.clone()).unwrap();
        std::fs::create_dir_all(state.models_dir().join("Amps")).unwrap();
        for name in ["Amps/Plexi.nam", "Amps/tone.json", "cab.wav"] {
            std::fs::write(state.models_dir().join(name), "{}").unwrap();
        }
        let packs = state.list_param_packs(FX, MODEL);
        let files: Vec<&String> = packs.iter().flat_map(|p| &p.files).collect();
        assert_eq!(files, ["Amps/Plexi.nam"]);
        assert!(state.list_param_packs(FX, "urn:test:fx#other").is_empty());

        let fx = state.add_plugin(FX).unwrap();
        state
            .set_param_file(fx, MODEL, Some("Amps/Plexi.nam".into()))
            .unwrap();
        // The engine gets the absolute path
        let spec = state.spec(&state.chain(), 0);
        assert_eq!(
            spec.param_files[&fx],
            [(MODEL.to_string(), state.models_dir().join("Amps/Plexi.nam"))]
        );
        let id = state.save_preset("Amp".into()).unwrap();
        state.save_session().unwrap();

        clear_chain(&state);
        state.load_preset(&id).unwrap();
        assert_eq!(state.param_files(fx)[MODEL], "Amps/Plexi.nam");
        clear_chain(&state);
        assert!(state.restore_session().unwrap());
        assert_eq!(state.param_files(fx)[MODEL], "Amps/Plexi.nam");

        state.set_param_file(fx, MODEL, None).unwrap();
        assert!(state.chain().param_files.is_empty());
        state
            .set_param_file(fx, MODEL, Some("Amps/Plexi.nam".into()))
            .unwrap();
        state.remove_node(fx).unwrap();
        assert!(state.chain().param_files.is_empty());
        assert!(state.set_param_file(fx, MODEL, None).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn factory_presets_set_values_and_files() {
        const IR: &str = "urn:test:fx#ir";
        let mut info = fx_plugin(&[("gain", 0.0), ("tone", 0.5)]);
        info.file_params = vec![crate::plugins::scanner::FileParam {
            uri: IR.to_string(),
            label: "IR".to_string(),
            extensions: Vec::new(),
        }];
        let dir = std::env::temp_dir().join(format!("pedalboard-test-{}", uuid::Uuid::new_v4()));
        let models = dir.join("models");
        info.presets = vec![
            crate::plugins::scanner::FactoryPreset {
                label: "Loud".to_string(),
                // Clamped to the port range; "tone" is left as it is
                values: vec![("gain".to_string(), 3.0), ("gone".to_string(), 0.2)],
                files: Vec::new(),
            },
            crate::plugins::scanner::FactoryPreset {
                label: "Room".to_string(),
                values: vec![("tone".to_string(), 0.1)],
                files: vec![
                    (IR.to_string(), "/bundle/ir/room.wav".to_string()),
                    (
                        "urn:test:fx#other".to_string(),
                        models.join("cabs/v30.wav").display().to_string(),
                    ),
                ],
            },
        ];
        let host =
            Lv2Host::with_scanner(crate::plugins::scanner::PluginScanner::from_plugins([info]));
        let state = AppState::with_host(Arc::new(host), dir.clone()).unwrap();
        let fx = state.add_plugin(FX).unwrap();
        state.set_parameter(fx, 1, 0.7).unwrap();

        state.apply_block_setting(fx, 0).unwrap();
        assert_eq!(state.chain().parameters(fx), &[1.0, 0.7]);
        assert!(state.param_files(fx).is_empty());

        state.apply_block_setting(fx, 1).unwrap();
        assert_eq!(state.chain().parameters(fx), &[1.0, 0.1]);
        let files = state.param_files(fx);
        assert_eq!(files[IR], "/bundle/ir/room.wav");
        // A file in the models folder is kept relative to it
        assert_eq!(files["urn:test:fx#other"], "cabs/v30.wav");

        assert!(state.apply_block_setting(fx, 2).is_err());
        assert!(state.apply_block_setting(fx + 1, 0).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saved_block_settings_load_like_an_edit() {
        let mut info = fx_plugin(&[("gain", 0.0), ("tone", 0.5), ("bpm", 0.5)]);
        // "bpm" follows the tempo: never saved nor loaded
        for port in info.ports.iter_mut().filter(|p| p.symbol == "bpm") {
            port.tempo = true;
        }
        info.presets = vec![crate::plugins::scanner::FactoryPreset {
            label: "Factory".to_string(),
            values: vec![("gain".to_string(), 0.3)],
            files: Vec::new(),
        }];
        let dir = std::env::temp_dir().join(format!("pedalboard-test-{}", uuid::Uuid::new_v4()));
        let scanner = crate::plugins::scanner::PluginScanner::from_plugins([info]);
        let host = Arc::new(Lv2Host::with_scanner(scanner));
        let state = AppState::with_host(host.clone(), dir.clone()).unwrap();
        let fx = state.add_plugin(FX).unwrap();
        state.set_parameter(fx, 0, 0.9).unwrap();
        state.set_parameter(fx, 2, 0.2).unwrap();
        state
            .set_param_file(fx, "urn:test:fx#ir", Some("cabs/a.wav".into()))
            .unwrap();
        assert_eq!(state.save_block_setting(fx, "  Lead ").unwrap(), "Lead");
        assert!(state.save_block_setting(fx, " ").is_err());

        // Saved ones first, then the factory ones
        let names = |state: &AppState| -> Vec<(String, bool)> {
            let list = state.block_settings(fx);
            list.into_iter().map(|s| (s.name, s.user)).collect()
        };
        assert_eq!(
            names(&state),
            [("Lead".to_string(), true), ("Factory".to_string(), false)]
        );
        assert_eq!(state.block_settings(fx)[0].files, 1);

        // Another block of the plugin loads it; the tempo value stays
        let other = state.add_plugin(FX).unwrap();
        state.set_parameter(other, 2, 0.7).unwrap();
        state.apply_block_setting(other, 0).unwrap();
        assert_eq!(state.chain().parameters(other), &[0.9, 0.5, 0.7]);
        assert_eq!(state.param_files(other)["urn:test:fx#ir"], "cabs/a.wav");
        state.apply_block_setting(other, 1).unwrap();
        assert_eq!(state.chain().parameters(other), &[0.3, 0.5, 0.7]);
        assert!(state.apply_block_setting(other, 2).is_err());

        // Part of the current scene's edits
        state.select_scene(1).unwrap();
        state.apply_block_setting(other, 0).unwrap();
        state.select_scene(0).unwrap();
        assert_eq!(state.chain().parameters(other), &[0.3, 0.5, 0.7]);
        state.select_scene(1).unwrap();
        assert_eq!(state.chain().parameters(other), &[0.9, 0.5, 0.7]);

        // Kept on disk, renamed, deleted
        let again = AppState::with_host(host, dir.clone()).unwrap();
        let fx2 = again.add_plugin(FX).unwrap();
        assert_eq!(again.block_settings(fx2).len(), 2);
        again.rename_block_setting(fx2, "lead", "Solo").unwrap();
        assert_eq!(again.block_settings(fx2)[0].name, "Solo");
        again.delete_block_setting(fx2, "Solo").unwrap();
        assert_eq!(again.block_settings(fx2).len(), 1);
        assert!(again.delete_block_setting(fx2 + 1, "Solo").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sends_and_returns_are_blocks_of_the_preset() {
        use crate::plugins::scanner::{ret, RETURN_URI};
        let (state, dir) = state();
        let id = state.add_plugin(RETURN_URI).unwrap();
        assert_eq!(state.chain().params[&id], vec![1.0, 0.0, 100.0]);
        state.set_parameter(id, ret::INPUT, 3.0).unwrap();
        let preset = state.save_preset("Bass".into()).unwrap();

        clear_chain(&state);
        state.load_preset(&preset).unwrap();
        assert_eq!(state.chain().params[&id][ret::INPUT], 3.0);
        assert_eq!(state.plugin_name(RETURN_URI), "Return");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn trails_turned_off_are_saved_with_the_preset() {
        let (state, dir) = state();
        let delay = state.add_plugin("urn:pedalboard:demo:delay").unwrap();
        let od = state.add_plugin(OD).unwrap();
        assert!(state.rings_out("urn:pedalboard:demo:delay"));
        assert!(!state.rings_out(OD));
        assert!(state.set_trails(od + 100, false).is_err());

        // On by default: nothing saved
        assert!(state
            .chain()
            .to_preset_chain(&Lv2Host::demo())
            .trails
            .is_empty());
        state.set_trails(delay, false).unwrap();
        let saved = state.chain().to_preset_chain(&Lv2Host::demo());
        assert_eq!(saved.trails, HashMap::from([(delay, false)]));
        assert_eq!(state.spec(&state.chain(), 0).trails, saved.trails);

        // Read back from JSON, and from a preset saved before trails
        let json = serde_json::to_value(&saved).unwrap();
        let back: PresetChain = serde_json::from_value(json.clone()).unwrap();
        let chain = EffectChainState::from_preset_chain(&back, &Lv2Host::demo(), false);
        assert_eq!(chain.trails, HashMap::from([(delay, false)]));
        let mut old = json;
        old.as_object_mut().unwrap().remove("trails");
        let back: PresetChain = serde_json::from_value(old).unwrap();
        assert!(back.trails.is_empty());

        // Back on: the default again, and a removed block takes it along
        state.set_trails(delay, true).unwrap();
        assert!(state.chain().trails.is_empty());
        state.set_trails(delay, false).unwrap();
        state.remove_node(delay).unwrap();
        assert!(state.chain().trails.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn presets_round_trip_the_whole_chain() {
        let (state, dir) = state();
        let split = state.add_split(SplitType::Mix).unwrap();
        let od = state.add_plugin_to_split(split, false, OD).unwrap();
        state.set_parameter(od, 0, 0.9).unwrap();
        state.set_split_mix(split, 0.25).unwrap();
        let id = state.save_preset("Lead".into()).unwrap();
        // The flat list of the first versions: still there for them, empty
        let file = std::fs::read_dir(dir.join("presets"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        assert_eq!(json["plugins"], serde_json::json!([]));
        assert!(json["chain"].is_object());

        clear_chain(&state);
        assert_eq!(state.chain().nodes.len(), 0);

        state.load_preset(&id).unwrap();
        let chain = state.chain();
        assert_eq!(chain.parameters(od)[0], 0.9);
        match chain.find(split) {
            Some(ChainNode::Split {
                mix_ratio,
                bottom_chain,
                ..
            }) => {
                assert_eq!(*mix_ratio, 0.25);
                assert_eq!(bottom_chain.len(), 1);
            }
            other => panic!("unexpected {:?}", other),
        }
        // New ids never collide with loaded ones
        assert!(state.add_plugin(DELAY).unwrap() > od);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn favorite_effects_are_kept_for_the_pedalboard() {
        let (state, dir) = state();
        assert!(!state.is_favorite(OD));
        assert!(state.toggle_favorite(OD).unwrap());
        assert!(state.is_favorite(OD));
        // Not part of the preset: a new state on the same folder has it
        let again = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
        assert!(again.is_favorite(OD));
        assert!(!again.toggle_favorite(OD).unwrap());
        assert!(!again.is_favorite(OD));
    }

    #[test]
    fn session_is_restored() {
        let (state, dir) = state();
        let id = state.add_plugin(OD).unwrap();
        state.set_parameter(id, 1, 0.3).unwrap();
        // Not right after a change: once changes settle
        state.autosave().unwrap();
        assert!(!dir.join("session.json").exists());
        state.save_session().unwrap();
        assert!(dir.join("session.json").exists());

        let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
        assert!(restored.restore_session().unwrap());
        assert_eq!(restored.chain().parameters(id)[1], 0.3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_presets_load_from_flat_list() {
        let host = Lv2Host::demo();
        let mut config = PluginConfig::new(OD.into(), "Overdrive".into());
        config.bypassed = true;
        config.set_parameter(1, 0.2);
        let chain = EffectChainState::from_plugin_configs(&[config], &host, false);
        assert_eq!(chain.is_enabled(0), Some(false));
        assert_eq!(chain.parameters(0)[1], 0.2);
        assert_eq!(chain.parameters(0)[0], 0.5);
    }

    #[test]
    fn session_keeps_pan_stereo_and_split_colours() {
        let (state, dir) = state();
        state.set_stereo_mode(true);
        let split = state.add_split(SplitType::Mix).unwrap();
        assert!(state.set_split_pan(split, [-1.0, 0.5]).unwrap().1);
        // Moving a pan that stays off centre is a live change
        assert!(!state.set_split_pan(split, [-0.5, 0.5]).unwrap().1);
        state.set_color(split, Some("red".into()));
        state.set_color(99, Some("red".into())); // no such block
        state.save_session().unwrap();

        let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
        assert!(restored.restore_session().unwrap());
        let chain = restored.chain();
        assert!(chain.stereo_mode);
        assert!(matches!(
            chain.find(split),
            Some(ChainNode::Split { pan, .. }) if *pan == [-0.5, 0.5]
        ));
        assert_eq!(chain.colors.get(&split).map(String::as_str), Some("red"));
        assert_eq!(chain.colors.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn session_keeps_the_rig_author() {
        let (state, dir) = state();
        assert_eq!(state.rig_author(), "");
        state.set_rig_author("  Siryu ");
        state.save_session().unwrap();
        let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
        assert!(restored.restore_session().unwrap());
        assert_eq!(restored.rig_author(), "Siryu");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn session_keeps_the_interface_input_level() {
        let (state, dir) = state();
        assert_eq!(state.interface_input_level(), None);
        state.save_session().unwrap();
        let path = state.session_path();
        let mut json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(json["interface_input_level"].is_null());
        assert!(json.get("interface_input_dbu").is_none());
        let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
        let restore = |json: &serde_json::Value| {
            std::fs::write(&path, json.to_string()).unwrap();
            assert!(restored.restore_session().unwrap());
            restored.interface_input_level()
        };
        // Set through the session file: the setter would change the level
        // the blocks of other tests read
        json["interface_input_level"] = 4.5.into();
        assert_eq!(restore(&json), Some(4.5));
        json["interface_input_level"] = 99.0.into();
        assert_eq!(restore(&json), Some(30.0));
        json["interface_input_level"] = serde_json::Value::Null;
        assert_eq!(restore(&json), None);

        // Older sessions: their +12 dBu was the default they always wrote,
        // another level was the user's
        let object = json.as_object_mut().unwrap();
        object.remove("interface_input_level");
        object.insert("interface_input_dbu".into(), 12.0.into());
        assert_eq!(restore(&json), None);
        json["interface_input_dbu"] = 8.5.into();
        assert_eq!(restore(&json), Some(8.5));
        // Written back in the new form only
        restored.save_session().unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["interface_input_level"], 8.5);
        assert!(saved.get("interface_input_dbu").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_plugins_keep_their_values() {
        let host = Lv2Host::demo();
        let mut chain = EffectChainState::new();
        let id = chain.add_plugin("urn:not-installed", vec![0.1, 0.2]);
        let restored =
            EffectChainState::from_preset_chain(&chain.to_preset_chain(&host), &host, false);
        assert_eq!(restored.parameters(id), &[0.1, 0.2]);

        let mut config = PluginConfig::new("urn:not-installed".into(), "Gone".into());
        config.set_parameter(2, 0.7);
        let chain = EffectChainState::from_plugin_configs(&[config], &host, false);
        assert_eq!(chain.parameters(0), &[0.0, 0.0, 0.7]);
    }

    /// A plugin with one audio input and output and the given controls
    /// (symbol, default)
    fn fx_plugin(controls: &[(&str, f32)]) -> PluginInfo {
        use crate::plugins::scanner::{PluginCategory, PortType};
        let audio = |index, symbol: &str, port_type| PortInfo {
            index,
            name: symbol.to_string(),
            symbol: symbol.to_string(),
            port_type,
            ..Default::default()
        };
        let mut ports = vec![
            audio(0, "in", PortType::AudioInput),
            audio(1, "out", PortType::AudioOutput),
        ];
        for &(symbol, default) in controls {
            ports.push(PortInfo {
                default,
                max: 1.0,
                // A plugin switch, as Hold on a glitch
                toggled: symbol == "hold",
                ..audio(ports.len(), symbol, PortType::ControlInput)
            });
        }
        PluginInfo {
            uri: FX.to_string(),
            name: "Fx".to_string(),
            author: String::new(),
            category: PluginCategory::Unknown,
            class: String::new(),
            num_audio_inputs: 1,
            num_audio_outputs: 1,
            num_control_ports: controls.len(),
            ports,
            file_params: Vec::new(),
            presets: Vec::new(),
            faceplate: None,
        }
    }

    const FX: &str = "urn:test:fx";

    fn fx_host(controls: &[(&str, f32)]) -> Lv2Host {
        Lv2Host::with_scanner(crate::plugins::scanner::PluginScanner::from_plugins([
            fx_plugin(controls),
        ]))
    }

    fn fx_state(controls: &[(&str, f32)]) -> (AppState, PathBuf) {
        let dir = std::env::temp_dir().join(format!("pedalboard-test-{}", uuid::Uuid::new_v4()));
        let state = AppState::with_host(Arc::new(fx_host(controls)), dir.clone()).unwrap();
        (state, dir)
    }

    #[test]
    fn stomp_switches_play_a_block_or_a_plugin_switch() {
        let (state, dir) = fx_state(&[("gain", 0.0), ("hold", 0.0)]);
        let first = state.add_plugin(FX).unwrap();
        let second = state.add_plugin(FX).unwrap();

        // Only a toggle can be played
        assert!(state.assign_stomp(0, Some(second), Some("gain")).is_err());
        assert!(state.assign_stomp(0, Some(second), Some("nope")).is_err());
        state.assign_stomp(0, Some(second), Some("hold")).unwrap();
        state.set_stomp_momentary(0, true).unwrap();
        let hold = StompMode {
            param: Some("hold".into()),
            momentary: true,
        };
        assert_eq!(state.stomp(0), Some((second, hold.clone())));
        // The next switch takes the free block, on and off
        assert_eq!(state.stomp(1), Some((first, StompMode::default())));

        // Back to automatic: the switch turns its block on and off
        state.assign_stomp(0, None, Some("hold")).unwrap();
        assert_eq!(state.chain().stomps[0].mode.param, None);
        assert!(state.chain().stomps[0].mode.momentary);
        state.set_stomp_momentary(0, false).unwrap();
        assert!(state.chain().stomps.is_empty(), "nothing left to save");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn latching_stomps_flip_on_each_press() {
        let (state, dir) = fx_state(&[("gain", 0.0), ("hold", 0.0)]);
        let id = state.add_plugin(FX).unwrap();
        let pressed = state.press_stomp(0).unwrap();
        assert_eq!((pressed.instance_id, pressed.on), (id, false));
        assert_eq!(pressed.held, None);
        assert_eq!(state.chain().is_enabled(id), Some(false));
        assert!(state.press_stomp(0).unwrap().on);
        assert_eq!(state.chain().is_enabled(id), Some(true));

        state.assign_stomp(0, Some(id), Some("hold")).unwrap();
        let pressed = state.press_stomp(0).unwrap();
        assert_eq!(pressed.target, MidiTarget::Parameter(1));
        assert!(pressed.on);
        assert_eq!(state.chain().params[&id], [0.0, 1.0]);
        assert!(!state.press_stomp(0).unwrap().on);
        assert_eq!(state.chain().params[&id], [0.0, 0.0]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn momentary_stomps_flip_back_on_release() {
        let (state, dir) = fx_state(&[("gain", 0.0), ("hold", 0.0)]);
        let id = state.add_plugin(FX).unwrap();
        state.assign_stomp(0, Some(id), Some("hold")).unwrap();
        state.set_stomp_momentary(0, true).unwrap();

        let held = state.press_stomp(0).unwrap().held.unwrap();
        assert_eq!(state.chain().params[&id], [0.0, 1.0]);
        assert_eq!(state.release_stomp(held).unwrap(), Some(held));
        assert_eq!(state.chain().params[&id], [0.0, 0.0]);

        // A change while held wins: the release leaves it
        let held = state.press_stomp(0).unwrap().held.unwrap();
        state.set_parameter(id, 1, 0.0).unwrap();
        state.set_parameter(id, 1, 1.0).unwrap();
        state.set_parameter(id, 1, 0.0).unwrap();
        assert_eq!(state.release_stomp(held).unwrap(), None);
        assert_eq!(state.chain().params[&id], [0.0, 0.0]);

        // Another preset loaded while held keeps its own value
        let held = state.press_stomp(0).unwrap().held.unwrap();
        let preset = state.save_preset("Held".into()).unwrap();
        state.load_preset(&preset).unwrap();
        assert_eq!(state.release_stomp(held).unwrap(), None);
        assert_eq!(state.chain().params[&id], [0.0, 1.0]);
        state.set_parameter(id, 1, 0.0).unwrap();

        // The block on and off, held off
        state.assign_stomp(0, Some(id), None).unwrap();
        let held = state.press_stomp(0).unwrap().held.unwrap();
        assert_eq!(state.chain().is_enabled(id), Some(false));
        assert!(state.release_stomp(held).unwrap().is_some());
        assert_eq!(state.chain().is_enabled(id), Some(true));
        // Gone: nothing to put back
        let held = state.press_stomp(0).unwrap().held.unwrap();
        state.remove_node(id).unwrap();
        assert_eq!(state.release_stomp(held).unwrap(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stomp_modes_load_and_save_with_presets() {
        // A preset saved before stomp modes: block ids only
        let json = r#"{"nodes": [], "params": {}, "stomps": [null, 4]}"#;
        let chain: PresetChain = serde_json::from_str(json).unwrap();
        let state = EffectChainState::from_preset_chain(&chain, &fx_host(&[]), false);
        assert_eq!(state.stomps[1].block, Some(4));
        assert!(state.stomps.iter().all(|s| s.mode.is_default()));
        let host = fx_host(&[]);
        let saved = serde_json::to_value(state.to_preset_chain(&host)).unwrap();
        assert_eq!(saved["stomps"], serde_json::json!([null, 4]));
        assert!(saved.get("stomp_modes").is_none(), "left out when unused");

        let mut state = state;
        state.stomps[1].mode = StompMode {
            param: Some("hold".into()),
            momentary: true,
        };
        let saved = state.to_preset_chain(&host);
        let json = serde_json::to_string(&saved).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        // Old apps still read the blocks
        assert_eq!(value["stomps"], serde_json::json!([null, 4]));
        let back: PresetChain = serde_json::from_str(&json).unwrap();
        let back = EffectChainState::from_preset_chain(&back, &host, false);
        assert_eq!(back.stomps, state.stomps);
    }

    #[test]
    fn positional_presets_load_as_before() {
        // A preset saved before parameters were saved by symbol
        let json = format!(
            r#"{{"nodes": [{{"Plugin": {{"instance_id": 3, "uri": "{OD}", "enabled": true,
                "num_inputs": 1, "num_outputs": 1}}}}],
              "params": {{"3": [0.1, 0.2, 3.0]}},
              "scenes": [{{"name": "A", "enabled": {{"3": true}}, "params": {{"3": [0.9]}}}}],
              "midi": [{{"controller": 1, "instance_id": 3, "target": {{"parameter": 2}}}}]}}"#
        );
        let chain: PresetChain = serde_json::from_str(&json).unwrap();
        let state = EffectChainState::from_preset_chain(&chain, &Lv2Host::demo(), false);
        // Saved positions, then the defaults of the ports not saved
        assert_eq!(state.parameters(3), &[0.1, 0.2, 3.0, 0.0, 0.0]);
        assert_eq!(state.scenes[0].as_ref().unwrap().params[&3], vec![0.9]);
        assert_eq!(state.midi[0].target, MidiTarget::Parameter(2));
    }

    #[test]
    fn presets_save_parameters_by_symbol_and_position() {
        let host = Lv2Host::demo();
        let mut chain = EffectChainState::new();
        let id = chain.add_plugin(
            OD,
            host.scanner().find_by_uri(OD).unwrap().default_parameters(),
        );
        chain.set_parameter(id, 1, 0.8).unwrap();
        chain.learn_midi(1, id, MidiTarget::Parameter(2)).unwrap();
        chain.learn_midi(2, id, MidiTarget::Bypass).unwrap();
        chain.select_scene(1, SceneEdits::Keep).unwrap();
        chain.set_parameter(id, 0, 0.3).unwrap();

        let saved = chain.to_preset_chain(&host);
        let json = serde_json::to_string(&saved).unwrap();
        // Older versions of the app read the positions
        assert_eq!(saved.params[&id], vec![0.3, 0.8, 0.0, 0.0, 0.0]);
        let by_symbol = &saved.params_by_symbol[&id];
        assert_eq!((by_symbol["drive"], by_symbol["tone"]), (0.3, 0.8));
        assert_eq!(
            saved.scenes[0].as_ref().unwrap().params_by_symbol[&id]["drive"],
            0.5
        );
        assert_eq!(saved.midi[0].symbol.as_deref(), Some("level"));
        assert_eq!(saved.midi[1].symbol, None);
        assert!(json.contains(r#""symbol":"level""#), "{json}");

        let back: PresetChain = serde_json::from_str(&json).unwrap();
        let restored = EffectChainState::from_preset_chain(&back, &host, false);
        assert_eq!(restored.params, chain.params);
        assert_eq!(restored.midi, chain.midi);
        assert_eq!(restored.saved_scenes(), chain.saved_scenes());
        assert!(restored.held_values.is_empty());
    }

    #[test]
    fn updated_plugins_keep_values_by_symbol() {
        let v1 = fx_host(&[("gain", 0.0), ("tone", 0.0), ("level", 0.0)]);
        let mut chain = EffectChainState::new();
        let id = chain.add_plugin(FX, vec![0.3, 0.7, 0.9]);
        chain.learn_midi(1, id, MidiTarget::Parameter(1)).unwrap();
        chain.learn_midi(2, id, MidiTarget::Parameter(2)).unwrap();
        chain.select_scene(1, SceneEdits::Keep).unwrap();
        chain.set_parameter(id, 0, 0.1).unwrap();
        let saved = chain.to_preset_chain(&v1);

        // The update reorders the ports, adds "mix" and drops "level"
        let v2 = fx_host(&[("tone", 0.0), ("mix", 0.5), ("gain", 0.0)]);
        let mut state = EffectChainState::from_preset_chain(&saved, &v2, false);
        assert_eq!(state.parameters(id), &[0.7, 0.5, 0.1]);
        // The CC on "tone" follows it; the one on "level" is gone
        assert_eq!(state.midi.len(), 1);
        assert_eq!(state.midi[0].target, MidiTarget::Parameter(0));
        assert!(
            state
                .select_scene(0, SceneEdits::Keep)
                .unwrap()
                .commands
                .len()
                == 1
        );
        assert_eq!(state.parameters(id), &[0.7, 0.5, 0.3]);
    }

    #[test]
    fn missing_plugins_keep_their_values_by_symbol() {
        let host = fx_host(&[("gain", 0.0), ("tone", 0.0)]);
        let mut chain = EffectChainState::new();
        let id = chain.add_plugin(FX, vec![0.3, 0.7]);
        chain.learn_midi(1, id, MidiTarget::Parameter(1)).unwrap();
        chain.select_scene(1, SceneEdits::Keep).unwrap();
        chain.set_parameter(id, 0, 0.1).unwrap();
        let saved = chain.to_preset_chain(&host);

        // Loaded and saved again where the plugin is not installed
        let state = EffectChainState::from_preset_chain(&saved, &Lv2Host::demo(), false);
        assert_eq!(state.parameters(id), &[0.1, 0.7]);
        let again = state.to_preset_chain(&Lv2Host::demo());
        assert_eq!(again.params, saved.params);
        assert_eq!(again.params_by_symbol, saved.params_by_symbol);
        assert_eq!(again.scenes, saved.scenes);
        assert_eq!(again.midi, saved.midi);

        // Back where it is installed: nothing was lost
        let back = EffectChainState::from_preset_chain(&again, &host, false);
        assert_eq!(back.params, chain.params);
        assert_eq!(back.midi, chain.midi);
    }

    #[test]
    fn presets_with_the_same_name_are_kept_apart() {
        let (state, dir) = state();
        let a = state.save_preset("Untitled".into()).unwrap();
        state.add_plugin(OD).unwrap();
        let b = state.save_preset("Untitled".into()).unwrap();
        state.delete_preset(&a).unwrap();

        let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
        let ids: Vec<_> = restored.list_presets().into_iter().map(|p| p.id).collect();
        assert_eq!(ids, vec![b]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scene_switch_makes_the_preset_current() {
        let (state, dir) = state();
        state.add_plugin(OD).unwrap();
        let clean = state.save_preset("Clean".into()).unwrap();
        state.add_plugin(DELAY).unwrap();
        state.save_preset("Lead".into()).unwrap();
        let scene = state.create_setlist("Gig".into()).unwrap();
        state.load_setlist(&scene).unwrap();
        state.set_current_setlist_slot(0, Some(clean)).unwrap();

        assert!(state.switch_to_setlist_slot(0).unwrap());
        assert_eq!(state.current_preset_name(), "Clean");
        assert_eq!(state.chain().plugins().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saving_updates_the_current_preset_and_its_setlist_slot() {
        let (state, dir) = state();
        let clean = state.save_preset("Clean".into()).unwrap();
        let scene = state.create_setlist("Gig".into()).unwrap();
        state.load_setlist(&scene).unwrap();
        state
            .set_current_setlist_slot(0, Some(clean.clone()))
            .unwrap();

        state.add_plugin(OD).unwrap();
        assert_eq!(state.update_preset().unwrap(), clean);
        assert_eq!(state.list_presets().len(), 1);
        // The setlist plays the new version, without reloading it
        state.add_plugin(DELAY).unwrap();
        assert!(state.switch_to_setlist_slot(0).unwrap());
        assert_eq!(state.chain().plugins().len(), 1);

        let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
        restored.load_preset(&clean).unwrap();
        assert_eq!(restored.chain().plugins().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deleted_presets_leave_their_setlists() {
        let (state, dir) = state();
        let clean = state.save_preset("Clean".into()).unwrap();
        let lead = state.save_preset("Lead".into()).unwrap();
        let scene = state.create_setlist("Gig".into()).unwrap();
        state.load_setlist(&scene).unwrap();
        state
            .set_current_setlist_slot(0, Some(clean.clone()))
            .unwrap();
        state.set_current_setlist_slot(1, Some(lead)).unwrap();
        assert!(state.switch_to_setlist_slot(1).unwrap());

        state.delete_preset(&clean).unwrap();
        for step in [Step::Next, Step::Previous] {
            assert!(matches!(state.preset_step(step), Some(PresetStep::Slot(1))));
        }
        let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
        let slots = &restored.list_setlists()[0].preset_slots;
        assert_eq!(slots[0], None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tone3000_ids_are_not_shown() {
        assert_eq!(
            ModelPack::preset_name("Amps/Twin [42]/Clean [7].nam"),
            "Clean"
        );
        assert_eq!(
            ModelPack::preset_name("Amps/Clean [bright].nam"),
            "Clean [bright]"
        );
        assert_eq!(without_id("Boss MT-2 [96210]"), "Boss MT-2");
        assert_eq!(without_id("Mix []"), "Mix []");
    }
}
