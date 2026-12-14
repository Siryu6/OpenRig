use crate::sync::MutexExt;
use anyhow::{anyhow, Result};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tracing::{debug, info, warn};

use super::scenes::{SceneEdits, SceneSwitch};
use super::stomp::{Held, Pressed, Stomp, StompMode};
use super::tempo::TapTempo;
use crate::audio::transport::TransportEvent;
use crate::audio::{ChainControl, ChainNode, Looper, LooperSettings, SplitType, Tuner};
use crate::midi::{MidiAssign, MidiSettings, MidiTarget, Step};
use crate::plugins::scanner::PortInfo;
use crate::plugins::view_infer;
use crate::plugins::{ChainCommand, ChainSpec, Lv2Host, SignalMap};
use crate::presets::{
    BlockPreset, BlockPresets, Preset, PresetChain, PresetManager, SetlistManager,
};

use super::chain_state::EffectChainState;
use super::model_pack::{portable, ModelPack};

mod block_settings;
mod chain_edit;
mod files;
mod midi_learn;
mod presets;
mod session;
mod settings;
mod stomps;
#[cfg(test)]
mod tests;

/// A setting a block can load (see [`AppState::block_settings`])
#[derive(Clone, Debug, PartialEq)]
pub struct BlockSetting {
    pub name: String,
    /// Saved by the user (else shipped with the plugin)
    pub user: bool,
    /// Files it loads
    pub files: usize,
}

/// Where presets and scenes are stored: `$PEDALBOARD_DATA_DIR`, else the
/// platform data directory (`~/.local/share/pedalboard` on Linux).
pub fn data_dir() -> PathBuf {
    std::env::var_os("PEDALBOARD_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::data_dir().map(|d| d.join("pedalboard")))
        .unwrap_or_else(|| PathBuf::from("pedalboard-data"))
}

/// The chain and settings in use, restored at start-up
const SESSION_FILE: &str = "session.json";

/// Changes of the session saved, and when they happened
#[derive(Default)]
struct Autosave {
    saved: u64,
    seen: u64,
    last_change: Option<std::time::Instant>,
    waiting_since: Option<std::time::Instant>,
}

/// Link to the audio thread
#[derive(Default)]
struct AudioLink {
    control: Option<ChainControl>,
    /// Generation of the last spec sent
    generation: u64,
    /// First spec of the chain loaded last (a preset, the session): plugin
    /// states are only taken from instances built for it or later, never
    /// from those of the chain it replaced
    states_from: u64,
    /// The same for single blocks given a state of their own (a block
    /// setting loaded): the first spec whose instance holds it
    block_states_from: HashMap<usize, u64>,
}

/// Global application state, shared by the UI callbacks
pub struct AppState {
    pub lv2_host: Arc<Lv2Host>,
    pub effect_chain: Arc<Mutex<EffectChainState>>,
    pub tuner: Arc<Mutex<Tuner>>,
    pub looper: Arc<Mutex<Looper>>,
    /// What the looper shows, read without its lock (see [`LooperMonitor`])
    pub looper_monitor: Arc<crate::audio::LooperMonitor>,
    /// The metronome, set without a lock (see [`MetronomeControl`])
    pub metronome: Arc<crate::audio::MetronomeControl>,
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
    /// The preset a switch to another one left with unsaved edits, to undo
    /// the switch
    left: Mutex<Option<LeftEdits>>,
    session_file: crate::presets::BackgroundWriter,
    /// Tones already read, by block and directory, with the time their
    /// folder last changed (the rack shows them at every refresh)
    packs: crate::sync::MtimeCache<(String, PathBuf), ModelPack>,
    live: Mutex<LiveSettings>,
    midi: Mutex<MidiSettings>,
    /// Auto on / off of the blocks whose pedal moved
    auto_engages: Mutex<super::expression::AutoEngages>,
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
    /// The Live page shows switches 1-4 on the bottom row and 5-8 on top,
    /// for controllers numbered from the player's side (FCB1010 style).
    /// Only the screen changes: switch numbers and MIDI stay the same
    #[serde(default)]
    pub bottom_row_first: bool,
}

impl LiveSettings {
    /// Footswitch tiles (scenes, stomps, setlist slots) in the order the
    /// screen shows them, rows of four from the top: the rows reversed
    /// when switch 1 is on the bottom row
    pub fn on_screen<T>(&self, items: Vec<T>) -> Vec<T> {
        if !self.bottom_row_first {
            return items;
        }
        let mut rows: Vec<Vec<T>> = Vec::new();
        let mut items = items.into_iter().peekable();
        while items.peek().is_some() {
            rows.push(items.by_ref().take(4).collect());
        }
        rows.into_iter().rev().flatten().collect()
    }
}

impl Default for LiveSettings {
    fn default() -> Self {
        Self {
            mode: FootswitchMode::default(),
            tap_switch: true,
            scene_edits: SceneEdits::default(),
            spillover: true,
            bottom_row_first: false,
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

/// A preset left with unsaved edits by a switch to another one (or a chain
/// never saved): what undoing the switch brings back
pub(super) struct LeftEdits {
    /// None (and no name) for a chain never saved
    preset_id: Option<String>,
    name: String,
    /// The chain as played, plugin states included
    chain: EffectChainState,
    /// The setlist open then, and the slot it was playing
    setlist: Option<(String, Option<usize>)>,
    /// Chains loaded once the switch was done: one more and the switch is
    /// no longer the last one
    loads: u64,
}

fn yes() -> bool {
    true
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
            metronome: Arc::default(),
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
            left: Mutex::default(),
            packs: Default::default(),
            live: Mutex::default(),
            midi: Mutex::default(),
            auto_engages: Mutex::default(),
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

    /// Connect to the audio engine and send it the current chain
    pub fn set_audio_control(&self, control: ChainControl) {
        self.audio.locked().control = Some(control);
        self.send_spillover();
        let mut chain = self.effect_chain.locked();
        self.send_spec(&mut chain);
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
    /// that specs and commands are sent in the order they were made. The
    /// plugin states are taken from the running instances first: the new
    /// ones start where those are.
    fn send_spec(&self, chain: &mut EffectChainState) {
        self.take_states(chain);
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
            states: chain.states.clone(),
        }
    }

    /// Save the state of the running LV2 plugins that have one into
    /// `chain` (the locked live chain), for the blocks still there with the
    /// same plugin. Plugins may change what they keep at any time (a file
    /// loaded, something learned), so this runs before a rebuild or a save.
    fn take_states(&self, chain: &mut EffectChainState) {
        let (since, block_since) = {
            let audio = self.audio.locked();
            (audio.states_from, audio.block_states_from.clone())
        };
        for (id, saved) in self.lv2_host.save_states(since) {
            let same =
                matches!(chain.find(id), Some(ChainNode::Plugin { uri, .. }) if *uri == saved.uri);
            let current = block_since
                .get(&id)
                .is_none_or(|&from| saved.generation >= from);
            if !same || !current {
                continue;
            }
            match saved.state {
                Some(state) => chain.states.insert(id, state),
                None => chain.states.remove(&id),
            };
        }
    }

    /// Rebuild the chain with block `instance_id` given `state` (a block
    /// setting loaded): the state of its running instance is not taken
    /// again, neither now nor until its new instance runs
    fn send_spec_with_state(
        &self,
        chain: &mut EffectChainState,
        instance_id: usize,
        state: String,
    ) {
        {
            let mut audio = self.audio.locked();
            let next = audio.generation + 1;
            audio.block_states_from.insert(instance_id, next);
        }
        chain.states.insert(instance_id, state);
        self.send_spec(chain);
    }

    /// The live chain with the plugin states as they are now: what a
    /// preset, a session or a rig saves
    pub(super) fn chain_with_states(&self) -> EffectChainState {
        let mut chain = self.effect_chain.locked();
        self.take_states(&mut chain);
        chain.clone()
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
        self.send_spec(&mut chain);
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

    /// URI of the plugin of block `instance_id`
    /// URI of the plugin block `instance_id`, without cloning the chain
    pub fn plugin_uri(&self, instance_id: usize) -> Option<String> {
        match self.effect_chain.locked().find(instance_id)? {
            ChainNode::Plugin { uri, .. } => Some(uri.clone()),
            ChainNode::Split { .. } => None,
        }
    }
}
