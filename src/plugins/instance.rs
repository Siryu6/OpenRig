#[cfg_attr(not(any(feature = "lv2", feature = "nam")), allow(unused_imports))]
use tracing::{debug, warn};

use super::atom::{self, AtomUrids};
use super::chain::ramp;
use super::dsp::Cuts;
#[cfg(feature = "nam")]
use super::dsp::{NoiseGate, ToneStack};
use super::interface_level::{self, CalibrationPort};
use super::scanner::{PluginInfo, PortType, DEMO_LOOKAHEAD_URI};
use super::view_infer;
use crate::audio::latency::{self, DelayLine};
use crate::audio::transport::Position;
use crate::midi::RawMidi;

// Control port indices of the built-in blocks (ports 0 and 1 are audio).
// New controls go at the end: presets store values by position.
mod port {
    pub const IR_LEVEL: usize = 2;
    pub const IR_MIX: usize = 3;
    pub const IR_NORMALIZE: usize = 4;
    pub const IR_LOW_CUT: usize = 5;
    pub const IR_HIGH_CUT: usize = 6;

    #[cfg(feature = "nam")]
    pub const NAM_INPUT: usize = 2;
    #[cfg(feature = "nam")]
    pub const NAM_OUTPUT: usize = 3;
    #[cfg(feature = "nam")]
    pub const NAM_NORMALIZE: usize = 4;
    #[cfg(feature = "nam")]
    pub const NAM_GATE: usize = 5;
    #[cfg(feature = "nam")]
    pub const NAM_THRESHOLD: usize = 6;
    #[cfg(feature = "nam")]
    pub const NAM_BASS: usize = 7;
    #[cfg(feature = "nam")]
    pub const NAM_MIDDLE: usize = 8;
    #[cfg(feature = "nam")]
    pub const NAM_TREBLE: usize = 9;
}

/// Bypass crossfade duration, long enough to avoid clicks
const BYPASS_RAMP_SECONDS: f32 = 0.01;
/// A bypassed block with trails stops running after this much silence
const TAIL_SILENCE_SECONDS: f32 = 0.5;
/// Below this level (about -100 dB) a tail is over
const TAIL_FLOOR: f32 = 1e-5;
/// A tail that never dies out (a frozen reverb, a delay feeding back on
/// itself) is faded out after this long, like OpenRig FX plugins do; so
/// is a chain spilling over after a preset change
pub const TAIL_LIMIT_SECONDS: f32 = 30.0;
/// Byte capacity of each atom port buffer
const ATOM_CAPACITY: usize = 8192;
/// MIDI messages kept for the next run of a plugin
const MIDI_QUEUE: usize = 64;
/// How long a new LV2 instance may take to apply its saved state
#[cfg(feature = "lv2")]
const STATE_RESTORE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Buffer of an atom port (u64 for 8-byte alignment)
struct AtomPort {
    buffer: Box<[u64]>,
    input: bool,
    /// Takes MIDI events / the transport / patch messages
    midi: bool,
    time: bool,
    #[cfg_attr(not(feature = "lv2"), allow(dead_code))]
    patch: bool,
    /// Output sending frames for a view (`openrig:stream`)
    stream: bool,
}

enum Backend {
    /// Copies input to output (demo plugins)
    Passthrough,
    /// Delays its input by its first control, in frames, and reports it as
    /// its latency (the demo lookahead plugin)
    DemoDelay(Box<DelayLine>),
    #[cfg(feature = "lv2")]
    Lv2 {
        // Declared first: a save of the state from the UI thread must end
        // before anything below goes
        live: Option<(
            std::sync::Arc<super::lv2_state::Live>,
            super::lv2_state::LiveGuard,
        )>,
        // Declared before the instance: its thread must stop before the
        // plugin is freed
        worker: Option<super::lv2_worker::Worker>,
        // Declared before `features`: the instance must be dropped first
        // because the plugin may hold pointers into the feature data.
        instance: LilvDrop<lilv::instance::ActiveInstance>,
        features: Box<super::lv2_features::FeatureSet>,
    },
    /// Built-in neural amp; passes audio through until a model is chosen
    #[cfg(feature = "nam")]
    Nam(Box<NamBlock>),
    /// Built-in impulse response loader (cabinets, spaces)
    Ir(Box<IrBlock>),
}

/// A lilv instance freed under the lilv lock (freeing it touches the
/// world, which the UI thread may be using to save a state)
#[cfg(feature = "lv2")]
struct LilvDrop<T>(std::mem::ManuallyDrop<T>);

#[cfg(feature = "lv2")]
impl<T> LilvDrop<T> {
    fn new(value: T) -> Self {
        Self(std::mem::ManuallyDrop::new(value))
    }

    fn into_inner(mut self) -> T {
        // SAFETY: taken once, `self` forgotten right after: never dropped
        let value = unsafe { std::mem::ManuallyDrop::take(&mut self.0) };
        std::mem::forget(self);
        value
    }
}

#[cfg(feature = "lv2")]
impl<T> std::ops::Deref for LilvDrop<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

#[cfg(feature = "lv2")]
impl<T> std::ops::DerefMut for LilvDrop<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

#[cfg(feature = "lv2")]
impl<T> Drop for LilvDrop<T> {
    fn drop(&mut self) {
        let _lilv = super::lv2_state::lock();
        // SAFETY: dropped once, here
        unsafe { std::mem::ManuallyDrop::drop(&mut self.0) }
    }
}

/// Convolution with an impulse response. Controls: level dB, mix %,
/// normalize, low cut Hz, high cut Hz (on the wet signal).
struct IrBlock {
    convolver: Option<super::ir::Convolver>,
    cuts: Cuts,
    normalize_gain: f32,
    /// Gains applied on the previous block, ramped to avoid zipper noise
    wet_gain: f32,
    dry_gain: f32,
}

impl IrBlock {
    /// Linear (wet, dry) gains for the current controls
    fn target_gains(&self, controls: &[f32]) -> (f32, f32) {
        let control = |port: usize, default: f32| controls.get(port).copied().unwrap_or(default);
        let mix = (control(port::IR_MIX, 100.0) / 100.0).clamp(0.0, 1.0);
        let mut wet = 10f32.powf(control(port::IR_LEVEL, 0.0) / 20.0) * mix;
        if control(port::IR_NORMALIZE, 0.0) >= 0.5 && self.convolver.is_some() {
            wet *= self.normalize_gain;
        }
        (wet, 1.0 - mix)
    }
}

/// Model plus the gains around it. Controls: input dB, output dB,
/// normalize, gate on/off, gate threshold dB, then bass / middle / treble on
/// the amp blocks only, then the quality, then the EQ position (amp blocks),
/// then calibrate input.
#[cfg(feature = "nam")]
struct NamBlock {
    model: Option<super::nam::NamModel>,
    /// Port of the Calibrate input control
    calibrate_port: Option<usize>,
    /// Port of the Quality control, and the quality the model runs at
    quality_port: Option<usize>,
    quality: f32,
    gate: NoiseGate,
    tone_stack: Option<ToneStack>,
    /// Port of the EQ position (tone stack before or after the model), the
    /// last position seen, and the dry input kept for the gate in Pre mode
    eq_position_port: Option<usize>,
    eq_pre: Option<bool>,
    dry: Vec<f32>,
    /// Gains applied on the previous block, ramped to avoid zipper noise
    input_gain: f32,
    output_gain: f32,
}

#[cfg(feature = "nam")]
impl NamBlock {
    /// Linear (input, output) gains for the current controls
    fn target_gains(&self, controls: &[f32]) -> (f32, f32) {
        let control = |port: usize| controls.get(port).copied().unwrap_or(0.0);
        let (mut input_db, mut output_db) = (control(port::NAM_INPUT), control(port::NAM_OUTPUT));
        if let Some(model) = &self.model {
            // Normalize: the output to a standard loudness. Calibrate: the
            // input as hard as the captured gear was hit, given the level
            // of the audio interface
            if control(port::NAM_NORMALIZE) >= 0.5 {
                output_db += model.output_adjustment_db();
            }
            if self.calibrate_port.is_some_and(|port| control(port) >= 0.5) {
                input_db += model.input_adjustment_db(interface_level::for_neural_blocks());
            }
        }
        let gain = |db: f32| 10f32.powf(db / 20.0);
        (gain(input_db), gain(output_db))
    }
}

/// Multiply `buffer` by a gain ramping linearly from `from` to `to`
#[cfg(feature = "nam")]
fn apply_gain_ramp(buffer: &mut [f32], from: f32, to: f32) {
    let step = (to - from) / buffer.len().max(1) as f32;
    for (i, sample) in buffer.iter_mut().enumerate() {
        *sample *= from + step * (i + 1) as f32;
    }
}

/// A mono signal (`stereo_in` false) goes on unchanged on the right side
#[inline]
fn copy_mono(left: &[f32], right: Option<&mut [f32]>, stereo_in: bool) {
    if let (Some(right), false) = (right, stereo_in) {
        right.copy_from_slice(left);
    }
}

/// A running plugin with every port connected to buffers it owns.
///
/// Buffers are allocated once and connected at construction, so `process`
/// does no allocation and no `connect_port` calls (real-time safe).
pub struct PluginInstance {
    pub info: PluginInfo,
    pub instance_id: usize,
    backend: Backend,
    max_block: usize,

    /// Control value per port index (inputs and outputs)
    controls: Box<[f32]>,
    /// Port index and range of each parameter (control inputs, in order).
    /// Port indexes are not positions in `info.ports`, which skips optional
    /// ports of unknown type
    param_ports: Vec<(usize, f32, f32)>,
    audio_in: Vec<Box<[f32]>>,
    audio_out: Vec<Box<[f32]>>,
    /// CV inputs are fed silence, CV outputs are ignored
    _cv: Vec<Box<[f32]>>,
    atoms: Vec<AtomPort>,
    urids: AtomUrids,
    atom_chunk_urid: u32,
    /// Where the music is at the start of the next run, sent to plugins
    /// taking the transport (time:Position)
    position: Option<Position>,
    /// MIDI messages for the next run
    midi: [RawMidi; MIDI_QUEUE],
    midi_len: usize,

    bypassed: bool,
    /// 1.0 = fully processed, 0.0 = fully bypassed
    wet: f32,
    wet_step: f32,
    /// Bypassed, the block lets what it holds ring out (spillover): the
    /// crossfade mutes its input instead of its output. On by default for
    /// delays and reverbs ([`view_infer::rings_out`]), and for plugins that
    /// bypass themselves; the user can turn it off per block.
    trails: bool,
    /// A delay or reverb ([`view_infer::rings_out`]): what a chain left
    /// behind by a preset change keeps playing (spillover)
    rings_out: bool,
    /// A trails setting changed while the block was not fully on: taken
    /// once it is (or stopped), so a tail is never cut short
    pending_trails: Option<bool>,
    /// Input gain of each frame of the current chunk, with trails
    ramp: Box<[f32]>,
    /// Frames of silence out of a bypassed block with trails
    quiet: usize,
    quiet_limit: usize,
    /// Frames a bypassed block has been ringing for, and the gain fading
    /// its tail out once that passes `ring_limit`
    ringing: usize,
    ring_limit: usize,
    tail_gain: f32,
    /// The plugin's lv2:enabled port: bypassed, it keeps running with
    /// that port at 0 and plays its own tail, without a crossfade to dry
    enabled_port: Option<usize>,
    /// The control taking the interface input level, set before each run
    calibration: Option<CalibrationPort>,

    /// Control output the plugin reports its latency on, and that latency
    /// in frames as of its last run
    latency_port: Option<usize>,
    latency: usize,
    max_latency: usize,
    /// A late block delays the dry signal of its bypass crossfade and of
    /// its bypass as much (left, right): switching it does not move the
    /// sound in time, and the crossfade does not comb
    dry: Option<Box<[DelayLine; 2]>>,
}

// SAFETY: LV2 instances have no thread affinity (the plugin's threading
// classes allow moving them between threads); every call goes through
// `&mut self`, so one thread at a time.
unsafe impl Send for PluginInstance {}

impl PluginInstance {
    fn with_buffers(
        info: PluginInfo,
        instance_id: usize,
        sample_rate: f32,
        max_block: usize,
    ) -> Self {
        // A zero block size would never move `process` forward
        let max_block = max_block.max(1);
        let block = || vec![0.0f32; max_block].into_boxed_slice();
        let count = |t: PortType| info.ports.iter().filter(|p| p.port_type == t).count();
        let port_count = info.ports.iter().map(|p| p.index + 1).max().unwrap_or(0);

        let rings_out = view_infer::rings_out(&info);
        let mut controls = vec![0.0f32; port_count].into_boxed_slice();
        for port in &info.ports {
            controls[port.index] = port.default;
        }
        let enabled_port = info.enabled_port();
        if let Some(port) = enabled_port {
            controls[port] = 1.0;
        }
        let calibration = info.calibration_port();
        if let Some(port) = calibration {
            controls[port.index] = port.value(interface_level::current());
        }
        // A plugin with no audio output has no latency to compensate
        let latency_port = info
            .ports
            .iter()
            .find(|p| p.latency && p.port_type == PortType::ControlOutput)
            .map(|p| p.index)
            .filter(|_| count(PortType::AudioOutput) > 0);
        let dry = latency_port
            .map(|_| Box::new([DelayLine::new(sample_rate), DelayLine::new(sample_rate)]));

        Self {
            param_ports: info
                .control_inputs()
                .map(|p| (p.index, p.min.min(p.max), p.max.max(p.min)))
                .collect(),
            audio_in: (0..count(PortType::AudioInput)).map(|_| block()).collect(),
            audio_out: (0..count(PortType::AudioOutput)).map(|_| block()).collect(),
            _cv: (0..count(PortType::CVInput) + count(PortType::CVOutput))
                .map(|_| block())
                .collect(),
            atoms: Vec::new(),
            urids: AtomUrids::default(),
            atom_chunk_urid: 0,
            position: None,
            midi: [RawMidi::default(); MIDI_QUEUE],
            midi_len: 0,
            controls,
            info,
            instance_id,
            backend: Backend::Passthrough,
            max_block,
            bypassed: false,
            wet: 1.0,
            wet_step: 1.0 / (sample_rate * BYPASS_RAMP_SECONDS).max(1.0),
            trails: rings_out || enabled_port.is_some(),
            rings_out,
            pending_trails: None,
            ramp: block(),
            quiet: 0,
            quiet_limit: (sample_rate * TAIL_SILENCE_SECONDS) as usize,
            ringing: 0,
            ring_limit: (sample_rate * TAIL_LIMIT_SECONDS) as usize,
            tail_gain: 1.0,
            enabled_port,
            calibration,
            latency_port,
            latency: 0,
            max_latency: latency::max_latency(sample_rate),
            dry,
        }
    }

    /// Plugin that passes audio through unchanged (demo catalogue); the
    /// demo lookahead plugin delays it
    pub fn passthrough(
        info: PluginInfo,
        instance_id: usize,
        sample_rate: f32,
        max_block: usize,
    ) -> Self {
        let demo_delay = info.uri == DEMO_LOOKAHEAD_URI;
        let mut this = Self::with_buffers(info, instance_id, sample_rate, max_block);
        if demo_delay {
            this.backend = Backend::DemoDelay(Box::new(DelayLine::new(sample_rate)));
        }
        this
    }

    /// Run the plugin once on silence, off the audio thread, so that it
    /// gives its latency before it plays (LV2 only reports it from a run).
    /// Call it once its parameters, files and bypass are set: the latency
    /// is the one of those settings (a mode can change it), and the plugin
    /// starts on them instead of moving to them from its defaults while it
    /// plays. Its dry delay lines start at that latency, and a change
    /// from there fades along with the plugin's own.
    pub fn settle_latency(&mut self) {
        if self.latency_port.is_some() {
            for input in &mut self.audio_in {
                input.fill(0.0);
            }
            self.reset_atoms();
            self.run(self.max_block);
            for line in self.dry.iter_mut().flat_map(|dry| dry.iter_mut()) {
                line.start_at(self.latency);
            }
        }
    }

    /// Instantiate, connect and activate a real LV2 plugin of `world`, and
    /// give it `state` (made by [`super::lv2_state::Live::save`]) if any;
    /// the files of its state are kept in `data_dir`
    #[cfg(feature = "lv2")]
    #[allow(clippy::too_many_arguments)]
    pub fn lv2(
        world: &lilv::World,
        info: PluginInfo,
        instance_id: usize,
        sample_rate: f32,
        max_block: usize,
        data_dir: &std::path::Path,
        state: Option<&str>,
    ) -> anyhow::Result<Self> {
        use super::lv2_features::{map_uri, FeatureSet, ATOM_CHUNK, ATOM_SEQUENCE};

        debug!(uri = %info.uri, sample_rate, "Instantiating LV2 plugin");
        let features = Box::new(FeatureSet::new(sample_rate, max_block, data_dir));
        let (plugin, instance) = {
            let _lilv = super::lv2_state::lock();
            let plugin = world
                .plugins()
                .plugin(&world.new_uri(&info.uri))
                .ok_or_else(|| anyhow::anyhow!("Plugin not in LV2 world: {}", info.uri))?;
            // SAFETY: the features (and what they point to) outlive the
            // instance: both are kept in `Backend::Lv2`, the instance
            // dropped first
            let instance = unsafe { plugin.instantiate(sample_rate as f64, features.features()) }
                .ok_or_else(|| anyhow::anyhow!("Failed to instantiate {}", info.name))?;
            (plugin, instance)
        };
        let mut instance = LilvDrop::new(instance);

        let uri = info.uri.clone();
        let mut this = Self::with_buffers(info, instance_id, sample_rate, max_block);
        this.urids = AtomUrids::new(map_uri(ATOM_SEQUENCE), map_uri);
        this.atom_chunk_urid = map_uri(ATOM_CHUNK);

        let (mut audio_in, mut audio_out, mut cv) = (0, 0, 0);
        let missing = |what: &str| anyhow::anyhow!("{uri}: no buffer for {what}");
        for port in this.info.ports.clone() {
            let index = port.index;
            // Each port gets a buffer of its own, boxed: it never moves
            // while the instance lives (both belong to `this`)
            let buffer: *mut f32 = match port.port_type {
                PortType::ControlInput | PortType::ControlOutput => this
                    .controls
                    .get_mut(index)
                    .map(|c| c as *mut f32)
                    .ok_or_else(|| missing("a control"))?,
                PortType::AudioInput => {
                    audio_in += 1;
                    this.audio_in
                        .get_mut(audio_in - 1)
                        .map(|b| b.as_mut_ptr())
                        .ok_or_else(|| missing("an audio input"))?
                }
                PortType::AudioOutput => {
                    audio_out += 1;
                    this.audio_out
                        .get_mut(audio_out - 1)
                        .map(|b| b.as_mut_ptr())
                        .ok_or_else(|| missing("an audio output"))?
                }
                PortType::CVInput | PortType::CVOutput => {
                    cv += 1;
                    this._cv
                        .get_mut(cv - 1)
                        .map(|b| b.as_mut_ptr())
                        .ok_or_else(|| missing("a CV port"))?
                }
                PortType::AtomInput | PortType::AtomOutput => {
                    let mut buffer = vec![0u64; ATOM_CAPACITY / 8].into_boxed_slice();
                    let pointer = buffer.as_mut_ptr().cast::<f32>();
                    this.atoms.push(AtomPort {
                        buffer,
                        input: port.port_type == PortType::AtomInput,
                        midi: port.midi,
                        time: port.time,
                        patch: port.patch,
                        stream: port.stream.is_some(),
                    });
                    pointer
                }
            };
            // SAFETY: a valid buffer of the port's type and size, alive as
            // long as the instance (see above)
            unsafe { instance.connect_port_mut(index, buffer) };
        }

        this.reset_atoms();
        // SAFETY: every port is connected
        let instance = LilvDrop::new(unsafe { instance.into_inner().activate() });
        // Plugins doing slow jobs (loading files, applying a state) off
        // the audio thread
        // (lilv returns None when the plugin has no extension_data)
        // SAFETY: the URI asks for the Worker interface, of the type given
        let interface = unsafe {
            instance
                .instance()
                .extension_data::<super::lv2_worker::Interface>(super::lv2_worker::INTERFACE)
        };
        let worker = match interface {
            // SAFETY: the interface is static plugin data; the instance
            // outlives the worker (dropped first in `Drop`)
            Some(interface) => Some(unsafe {
                super::lv2_worker::Worker::start(
                    features.worker(),
                    interface,
                    instance.instance().handle(),
                )
            }?),
            None => None,
        };
        // SAFETY: the URI asks for the State interface, only checked for
        let stateful = unsafe {
            instance
                .instance()
                .extension_data::<std::ffi::c_void>(super::lv2_state::INTERFACE)
                .is_some()
        };
        let live = if stateful {
            // SAFETY: an instance of `plugin` from `world`; it and its
            // features outlive the guard (dropped first in `Backend::Lv2`)
            unsafe {
                super::lv2_state::Live::new(
                    &uri,
                    world,
                    plugin,
                    instance.instance(),
                    features.save_features(),
                )
            }
        } else {
            None
        };
        this.backend = Backend::Lv2 {
            live,
            worker,
            instance,
            features,
        };
        if let Some(state) = state.filter(|_| stateful) {
            this.restore_state(world, state);
        }
        Ok(this)
    }

    /// Give a new instance its saved state, then run it on silence until
    /// it has applied it (its worker is idle)
    #[cfg(feature = "lv2")]
    fn restore_state(&mut self, world: &lilv::World, state: &str) {
        let Backend::Lv2 {
            instance, features, ..
        } = &self.backend
        else {
            return;
        };
        // SAFETY: a new instance, not running anywhere yet; the features
        // live as long as it
        let restored = unsafe {
            super::lv2_state::restore(
                world,
                &self.info.uri,
                instance.instance(),
                &features.restore_features(),
                state,
            )
        };
        match restored {
            Ok(()) => self.run_until_idle(STATE_RESTORE_TIMEOUT),
            Err(e) => warn!(
                plugin = %self.info.name,
                error = format_args!("{e:#}"),
                "Saved plugin state not restored"
            ),
        }
    }

    /// What saves the state of this instance from another thread, for
    /// plugins with the state interface
    #[cfg(feature = "lv2")]
    pub fn live_state(&self) -> Option<&std::sync::Arc<super::lv2_state::Live>> {
        match &self.backend {
            Backend::Lv2 { live, .. } => live.as_ref().map(|(live, _)| live),
            _ => None,
        }
    }

    /// Built-in neural amp block, loading the model at `file` if given
    #[cfg(feature = "nam")]
    pub fn nam(
        info: PluginInfo,
        instance_id: usize,
        sample_rate: f32,
        max_block: usize,
        file: Option<&std::path::Path>,
    ) -> anyhow::Result<Self> {
        let model = match file {
            Some(path) => {
                let model = super::nam::NamModel::load(path, sample_rate, max_block)?;
                if let Some(rate) = model.sample_rate() {
                    if (rate - sample_rate).abs() > 1.0 && sample_rate % rate != 0.0 {
                        warn!(
                            path = %path.display(),
                            model_rate = rate,
                            sample_rate,
                            "Model trained at another sample rate, its tone will be off"
                        );
                    }
                }
                Some(model)
            }
            None => None,
        };
        let mut this = Self::with_buffers(info, instance_id, sample_rate, max_block);
        let tone_stack =
            (this.controls.len() > port::NAM_TREBLE).then(|| ToneStack::new(sample_rate));
        let port_named = |name: &str| {
            this.info
                .ports
                .iter()
                .find(|p| p.name == name)
                .map(|p| p.index)
        };
        let calibrate_port = port_named(super::scanner::NAM_CALIBRATE);
        let quality_port = port_named(super::scanner::NAM_QUALITY);
        let eq_position_port = port_named(super::scanner::NAM_EQ_POSITION);
        let dry = if eq_position_port.is_some() {
            vec![0.0; max_block]
        } else {
            Vec::new()
        };
        let mut block = NamBlock {
            model,
            calibrate_port,
            quality_port,
            // Applied by the first process
            quality: f32::NAN,
            gate: NoiseGate::new(sample_rate),
            tone_stack,
            eq_position_port,
            eq_pre: None,
            dry,
            input_gain: 1.0,
            output_gain: 1.0,
        };
        (block.input_gain, block.output_gain) = block.target_gains(&this.controls);
        this.backend = Backend::Nam(Box::new(block));
        Ok(this)
    }

    /// Built-in impulse response loader, convolving with the WAV file at
    /// `file` if given: with its `channel` (one side of a stereo file), or
    /// with all its channels mixed to mono
    pub fn ir(
        info: PluginInfo,
        instance_id: usize,
        sample_rate: f32,
        max_block: usize,
        file: Option<&std::path::Path>,
        channel: Option<usize>,
    ) -> anyhow::Result<Self> {
        let (convolver, normalize_gain) = match file {
            Some(path) => {
                let response = super::ir::ImpulseResponse::load(path, sample_rate, channel)?;
                debug!(
                    path = %path.display(),
                    samples = response.samples.len(),
                    "Impulse response loaded"
                );
                (
                    Some(response.convolver(max_block)?),
                    response.normalize_gain,
                )
            }
            None => (None, 1.0),
        };
        let mut this = Self::with_buffers(info, instance_id, sample_rate, max_block);
        let mut block = IrBlock {
            convolver,
            cuts: Cuts::new(sample_rate),
            normalize_gain,
            wet_gain: 0.0,
            dry_gain: 0.0,
        };
        (block.wet_gain, block.dry_gain) = block.target_gains(&this.controls);
        this.backend = Backend::Ir(Box::new(block));
        Ok(this)
    }

    /// Prepare atom buffers before `run`: input sequences with the
    /// transport position and the pending MIDI events (once), and output
    /// buffers advertising their capacity as required by the atom spec.
    fn reset_atoms(&mut self) {
        let midi = &self.midi[..self.midi_len];
        for port in &mut self.atoms {
            if port.input {
                let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut port.buffer);
                let position = self.position.as_ref().filter(|_| port.time);
                let midi = if port.midi { midi } else { &[] };
                atom::write_input(bytes, &self.urids, position, midi);
            } else {
                // LV2_Atom header: { size, type }
                let header: &mut [u32] = bytemuck::cast_slice_mut(&mut port.buffer);
                if let [size, kind, ..] = header {
                    *size = (ATOM_CAPACITY - 8) as u32;
                    *kind = self.atom_chunk_urid;
                }
            }
        }
        self.midi_len = 0;
    }

    /// Give an LV2 plugin its files (`patch:Set` of each parameter URI to a
    /// path), then run it on silence until it has loaded them: until its
    /// worker is idle, at most `timeout`. Not real-time safe: for a new
    /// instance, before the audio thread gets it.
    pub fn load_files(
        &mut self,
        files: &[(String, std::path::PathBuf)],
        timeout: std::time::Duration,
    ) {
        #[cfg(feature = "lv2")]
        if let Backend::Lv2 { .. } = self.backend {
            use super::lv2_features::map_uri;
            let Some(port) = self
                .atoms
                .iter()
                .position(|p| p.input && p.patch)
                .or_else(|| self.atoms.iter().position(|p| p.input))
            else {
                debug!(uri = %self.info.uri, "No atom input to send the plugin its files");
                return;
            };
            let paths: Vec<(u32, String)> = files
                .iter()
                .filter_map(|(uri, path)| match path.to_str() {
                    Some(p) => Some((map_uri(uri), p.to_string())),
                    None => {
                        warn!(path = %path.display(), "File path is not UTF-8, not given to the plugin");
                        None
                    }
                })
                .collect();
            if paths.is_empty() {
                return;
            }
            let sets: Vec<(u32, &str)> = paths.iter().map(|(u, p)| (*u, p.as_str())).collect();
            let frames = self.max_block;
            let start = std::time::Instant::now();
            let mut sent = 0;
            loop {
                self.reset_atoms();
                if sent < sets.len() {
                    let Some(atoms) = self.atoms.get_mut(port) else {
                        break;
                    };
                    let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut atoms.buffer);
                    let rest = sets.get(sent..).unwrap_or_default();
                    let written = atom::write_patch_sets(bytes, &self.urids, rest);
                    if written == 0 {
                        // Larger than the atom buffer: skipped
                        if let Some((_, path)) = rest.first() {
                            warn!(path, "File path too long to give to the plugin");
                        }
                    }
                    sent += written.max(1);
                }
                let idle = self.run_silence(frames);
                if sent >= sets.len() && idle {
                    break;
                }
                if start.elapsed() > timeout {
                    warn!(plugin = %self.info.name, ?timeout, "Plugin still loading its files, going on");
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            self.reset_atoms();
        }
        let _ = (files, timeout);
    }

    /// Run once on silence; true when the plugin's worker has nothing
    /// left to do
    #[cfg(feature = "lv2")]
    fn run_silence(&mut self, frames: usize) -> bool {
        for input in &mut self.audio_in {
            input.fill(0.0);
        }
        self.run(frames);
        match &self.backend {
            Backend::Lv2 { worker, .. } => worker.as_ref().is_none_or(|w| w.is_idle()),
            _ => true,
        }
    }

    /// Run on silence until the plugin's worker is idle, at most `timeout`
    #[cfg(feature = "lv2")]
    fn run_until_idle(&mut self, timeout: std::time::Duration) {
        let start = std::time::Instant::now();
        self.reset_atoms();
        while !self.run_silence(self.max_block) {
            if start.elapsed() > timeout {
                warn!(plugin = %self.info.name, ?timeout, "Plugin still applying its state, going on");
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
            self.reset_atoms();
        }
        self.reset_atoms();
    }

    /// Where the music is at the start of the next block given to
    /// `process` (none: no transport sent). Real-time safe.
    pub fn set_position(&mut self, position: Option<Position>) {
        self.position = position;
    }

    /// Queue a MIDI message for the next run (plugins with a MIDI input);
    /// dropped when the queue is full
    pub fn send_midi(&mut self, message: RawMidi) {
        if self.midi_len < MIDI_QUEUE && self.atoms.iter().any(|p| p.midi) {
            self.midi[self.midi_len] = message;
            self.midi_len += 1;
        }
    }

    fn run(&mut self, frames: usize) {
        // The interface input level may have changed since the last run
        self.calibrate(interface_level::current());
        self.run_backend(frames);
        if let Some(port) = self.latency_port {
            let reported = self.controls.get(port).copied().unwrap_or(0.0);
            self.latency = if reported.is_finite() && reported >= 0.5 {
                (reported.round() as usize).min(self.max_latency)
            } else {
                0
            };
        }
    }

    /// Set the control taking the interface input level, if the plugin
    /// has one, for `level`
    fn calibrate(&mut self, level: Option<f32>) {
        if let Some(port) = self.calibration {
            if let Some(control) = self.controls.get_mut(port.index) {
                *control = port.value(level);
            }
        }
    }

    fn run_backend(&mut self, frames: usize) {
        match &mut self.backend {
            Backend::Passthrough => {
                // Each output copies the input of the same rank (or the last)
                if let Some(last) = self.audio_in.len().checked_sub(1) {
                    for (i, output) in self.audio_out.iter_mut().enumerate() {
                        if let (Some(output), Some(input)) = (
                            output.get_mut(..frames),
                            self.audio_in.get(i.min(last)).and_then(|b| b.get(..frames)),
                        ) {
                            output.copy_from_slice(input);
                        }
                    }
                }
            }
            Backend::DemoDelay(line) => {
                // First control: the delay; the latency port reports it
                let delay = self
                    .param_ports
                    .first()
                    .and_then(|&(port, ..)| self.controls.get(port))
                    .map_or(0, |&v| v.max(0.0).round() as usize);
                line.set(delay);
                if let (Some(input), Some(output)) = (
                    self.audio_in.first().and_then(|b| b.get(..frames)),
                    self.audio_out.first_mut().and_then(|b| b.get_mut(..frames)),
                ) {
                    output.copy_from_slice(input);
                    line.process(output);
                }
                if let Some(control) = self.latency_port.and_then(|p| self.controls.get_mut(p)) {
                    *control = line.target() as f32;
                }
            }
            #[cfg(feature = "lv2")]
            Backend::Lv2 {
                instance, worker, ..
            } => {
                // SAFETY: an active instance, every port connected to a
                // buffer of at least `max_block` frames, `frames` clamped to it
                unsafe { instance.run(frames) };
                if let Some(worker) = worker {
                    worker.end_run();
                }
            }
            Backend::Ir(block) => {
                let (wet_gain, dry_gain) = block.target_gains(&self.controls);
                let (Some(input), Some(output)) = (
                    self.audio_in.first().and_then(|b| b.get(..frames)),
                    self.audio_out.first_mut().and_then(|b| b.get_mut(..frames)),
                ) else {
                    return;
                };
                match &mut block.convolver {
                    Some(convolver) => convolver.process(input, output),
                    None => output.copy_from_slice(input),
                }
                if let (Some(&low), Some(&high)) = (
                    self.controls.get(port::IR_LOW_CUT),
                    self.controls.get(port::IR_HIGH_CUT),
                ) {
                    block.cuts.process(output, low, high);
                }
                let n = frames.max(1) as f32;
                let (wet_step, dry_step) = (
                    (wet_gain - block.wet_gain) / n,
                    (dry_gain - block.dry_gain) / n,
                );
                for (i, (out, dry)) in output.iter_mut().zip(input).enumerate() {
                    let k = (i + 1) as f32;
                    *out = *out * (block.wet_gain + wet_step * k)
                        + *dry * (block.dry_gain + dry_step * k);
                }
                block.wet_gain = wet_gain;
                block.dry_gain = dry_gain;
            }
            #[cfg(feature = "nam")]
            Backend::Nam(block) => {
                let (input_gain, output_gain) = block.target_gains(&self.controls);
                let (Some(input), Some(output)) = (
                    self.audio_in.first_mut().and_then(|b| b.get_mut(..frames)),
                    self.audio_out.first_mut().and_then(|b| b.get_mut(..frames)),
                ) else {
                    return;
                };
                apply_gain_ramp(input, block.input_gain, input_gain);
                if let (Some(model), Some(port)) = (&mut block.model, block.quality_port) {
                    let quality = self.controls.get(port).copied().unwrap_or(block.quality);
                    if quality != block.quality {
                        model.set_quality(quality);
                        block.quality = quality;
                    }
                }
                let controls = &self.controls;
                let control = |port: usize| controls.get(port).copied().unwrap_or(0.0);
                // Tone stack after the model (as in the NAM plugin), or before
                // it to shape what hits the amp
                let pre = block
                    .eq_position_port
                    .is_some_and(|port| control(port) < 0.5);
                if block.eq_pre != Some(pre) {
                    if let Some(tone_stack) = &mut block.tone_stack {
                        tone_stack.reset();
                    }
                    block.eq_pre = Some(pre);
                }
                let mut tone_stack = |buffer: &mut [f32]| {
                    if let Some(tone_stack) = &mut block.tone_stack {
                        tone_stack.process(
                            buffer,
                            control(port::NAM_BASS),
                            control(port::NAM_MIDDLE),
                            control(port::NAM_TREBLE),
                        );
                    }
                };
                // The gate listens to the input before the EQ
                // (`dry` holds a block when there is an EQ position: `pre`)
                let detector: &[f32] = match block.dry.get_mut(..frames).filter(|_| pre) {
                    Some(dry) => {
                        dry.copy_from_slice(input);
                        tone_stack(input);
                        dry
                    }
                    None => input,
                };
                match &mut block.model {
                    Some(model) => model.process(input, output),
                    None => output.copy_from_slice(input),
                }
                // Same order as the NAM plugin: gate, tone stack, output level
                if controls.get(port::NAM_GATE).is_some_and(|&on| on >= 0.5) {
                    block
                        .gate
                        .process(detector, output, control(port::NAM_THRESHOLD));
                } else {
                    block.gate.reset();
                }
                if !pre {
                    tone_stack(output);
                }
                apply_gain_ramp(output, block.output_gain, output_gain);
                block.input_gain = input_gain;
                block.output_gain = output_gain;
            }
        }
    }

    /// Process a mono signal in place. Multiple outputs are summed back to
    /// mono.
    pub fn process_in_place(&mut self, buffer: &mut [f32]) {
        self.process(buffer, None, false);
    }

    /// Process a block in place. `stereo_in` says whether `right` holds the
    /// right side of the input (else the input is mono, in `left`); with
    /// `right`, the output is stereo. A mono input feeds every audio input;
    /// a stereo one feeds the first two, or their mix a single input.
    pub fn process(&mut self, left: &mut [f32], right: Option<&mut [f32]>, stereo_in: bool) {
        // Both sides as long as each other
        let len = right
            .as_deref()
            .map_or(left.len(), |r| r.len().min(left.len()));
        let left = &mut left[..len];
        let mut right = right.map(|r| &mut r[..len]);
        let stereo_in = stereo_in && right.is_some();
        self.settle_trails();
        if self.is_idle() {
            // Not run: queued notes would play late
            self.midi_len = 0;
            // Still as late as when it runs
            self.delay_dry(left, right.as_deref_mut().filter(|_| stereo_in));
            copy_mono(left, right, stereo_in);
            return;
        }
        let mut start = 0;
        while start < left.len() {
            let end = (start + self.max_block).min(left.len());
            let right = right.as_deref_mut().map(|r| &mut r[start..end]);
            if self.host_trails() {
                self.process_trails_chunk(&mut left[start..end], right, stereo_in);
            } else {
                self.process_chunk(&mut left[start..end], right, stereo_in);
            }
            self.position = self.position.map(|p| p.after(end - start));
            start = end;
        }
    }

    fn process_chunk(&mut self, left: &mut [f32], mut right: Option<&mut [f32]>, stereo_in: bool) {
        let frames = left.len();
        let right_in = right.as_deref().filter(|_| stereo_in);
        fill_inputs(&mut self.audio_in, left, right_in, None);
        self.reset_atoms();
        self.run(frames);

        let outputs = self.audio_out.len().min(2);
        if outputs == 0 {
            // Nothing comes out (analysis plugin): the signal goes on
            copy_mono(left, right, stereo_in);
            return;
        }
        if self.bypassed && self.enabled_port.is_some() {
            // Bypassed through its port, it plays its own tail: count the
            // silence out of it (see `tail_over`)
            let peak = self.audio_out[..outputs]
                .iter()
                .flat_map(|b| &b[..frames])
                .fold(0.0f32, |m, s| m.max(s.abs()));
            self.quiet = if peak < TAIL_FLOOR {
                self.quiet + frames
            } else {
                0
            };
        }
        // From here `left` and `right` are the dry signal
        self.delay_dry(left, right.as_deref_mut().filter(|_| stereo_in));
        let target = self.wet_target();
        if self.wet == 1.0 && target == 1.0 {
            // Fully on, the common case: no ramp to mix in
            let (wet_l, wet_r) = (
                &self.audio_out[0][..frames],
                &self.audio_out[outputs - 1][..frames],
            );
            match right.as_deref_mut() {
                Some(r) => {
                    left.copy_from_slice(wet_l);
                    r.copy_from_slice(wet_r);
                }
                None => {
                    for ((l, a), b) in left.iter_mut().zip(wet_l).zip(wet_r) {
                        *l = (a + b) * 0.5;
                    }
                }
            }
            return;
        }
        for i in 0..frames {
            let wet_l = self.audio_out[0][i];
            let wet_r = self.audio_out[outputs - 1][i];
            ramp(&mut self.wet, target, self.wet_step);
            let (w, dry_l) = (self.wet, left[i]);
            match right.as_deref_mut() {
                Some(r) => {
                    let dry_r = if stereo_in { r[i] } else { dry_l };
                    left[i] = wet_l * w + dry_l * (1.0 - w);
                    r[i] = wet_r * w + dry_r * (1.0 - w);
                }
                None => left[i] = (wet_l + wet_r) * 0.5 * w + dry_l * (1.0 - w),
            }
        }
    }

    /// A chunk of a block with trails: the crossfade ramps its input, and
    /// the dry signal is added to its output while it fades out. Bypassed,
    /// it runs on silence until its tail dies out.
    fn process_trails_chunk(
        &mut self,
        left: &mut [f32],
        mut right: Option<&mut [f32]>,
        stereo_in: bool,
    ) {
        let frames = left.len();
        let target = self.wet_target();
        for gain in &mut self.ramp[..frames] {
            ramp(&mut self.wet, target, self.wet_step);
            *gain = self.wet;
        }
        let right_in = right.as_deref().filter(|_| stereo_in);
        fill_inputs(
            &mut self.audio_in,
            left,
            right_in,
            Some(&self.ramp[..frames]),
        );
        self.reset_atoms();
        self.run(frames);

        let outputs = self.audio_out.len().min(2);
        if outputs == 0 {
            copy_mono(left, right, stereo_in);
            return;
        }
        self.delay_dry(left, right.as_deref_mut().filter(|_| stereo_in));
        let gains = &self.ramp[..frames];
        let (wet_l, wet_r) = (
            &self.audio_out[0][..frames],
            &self.audio_out[outputs - 1][..frames],
        );
        let ringing = self.bypassed && self.wet <= 0.0;
        self.ringing = if ringing { self.ringing + frames } else { 0 };
        // Past the limit the tail fades out, then the block stops
        let tail_target = if self.ringing > self.ring_limit {
            0.0
        } else {
            1.0
        };
        let mut peak = 0.0f32;
        for i in 0..frames {
            let (dry, dry_l) = (1.0 - gains[i], left[i]);
            ramp(&mut self.tail_gain, tail_target, self.wet_step);
            let (wl, wr) = (wet_l[i] * self.tail_gain, wet_r[i] * self.tail_gain);
            peak = peak.max(wl.abs()).max(wr.abs());
            match right.as_deref_mut() {
                Some(r) => {
                    let dry_r = if stereo_in { r[i] } else { dry_l };
                    left[i] = wl + dry_l * dry;
                    r[i] = wr + dry_r * dry;
                }
                None => left[i] = (wl + wr) * 0.5 + dry_l * dry,
            }
        }
        self.quiet = if ringing && self.tail_gain <= 0.0 {
            self.quiet_limit
        } else if ringing && peak < TAIL_FLOOR {
            self.quiet + frames
        } else {
            0
        };
    }

    /// Delay the dry signal (`right` when stereo) as much as the plugin is
    /// late, so the dry and the processed sound line up
    fn delay_dry(&mut self, left: &mut [f32], right: Option<&mut [f32]>) {
        let Some(dry) = &mut self.dry else {
            return;
        };
        let [dry_l, dry_r] = &mut **dry;
        dry_l.set(self.latency);
        dry_l.process(left);
        dry_r.set(self.latency);
        if let Some(right) = right {
            dry_r.process(right);
        }
    }

    /// Frames the plugin is late by, as it reported on its last run (0 for
    /// a plugin that does not report it)
    pub fn latency(&self) -> usize {
        self.latency
    }

    /// True if the plugin reports a latency (it may change while it runs)
    pub fn reports_latency(&self) -> bool {
        self.latency_port.is_some()
    }

    /// True when the block's tail rings out once bypassed: its trails
    /// setting, a change not taken yet included
    pub fn has_trails(&self) -> bool {
        self.pending_trails.unwrap_or(self.trails)
    }

    /// Number of audio inputs and outputs
    pub fn audio_ports(&self) -> (usize, usize) {
        (self.audio_in.len(), self.audio_out.len())
    }

    /// Set a parameter value (clamped to its range)
    pub fn set_parameter(&mut self, index: usize, value: f32) {
        // Called from the audio thread: no logging
        if !value.is_finite() {
            return;
        }
        if let Some(&(port, lo, hi)) = self.param_ports.get(index) {
            if let Some(control) = self.controls.get_mut(port) {
                // `max(lo)`, not `clamp`: no panic on a range the plugin
                // got wrong
                *control = value.min(hi).max(lo);
            }
        }
    }

    /// Value of every control port, by port index (outputs too)
    pub fn controls(&self) -> &[f32] {
        &self.controls
    }

    /// The last frame the plugin sent on its stream output
    /// (`openrig:stream`) in its last run, if it sent one (real-time safe)
    pub fn stream_frame(&self) -> Option<atom::Frame<'_>> {
        let port = self.atoms.iter().find(|p| !p.input && p.stream)?;
        atom::last_frame(bytemuck::cast_slice(&port.buffer), &self.urids)
    }

    /// Current value of a parameter
    pub fn parameter(&self, index: usize) -> Option<f32> {
        self.param_ports
            .get(index)
            .and_then(|&(port, ..)| self.controls.get(port).copied())
    }

    /// Bypass with a short crossfade, or through the plugin's lv2:enabled
    /// port if it has one
    pub fn set_bypass(&mut self, bypassed: bool) {
        self.bypassed = bypassed;
        self.quiet = 0;
        self.ringing = 0;
        self.tail_gain = 1.0;
        self.set_enabled_port();
    }

    /// Let the tail ring out once bypassed, or not. Taken at once when the
    /// block is fully on or stopped; otherwise once it is, so a tail playing
    /// now is not cut short.
    pub fn set_trails(&mut self, trails: bool) {
        self.pending_trails = Some(trails);
        self.settle_trails();
    }

    fn settle_trails(&mut self) {
        let Some(trails) = self.pending_trails else {
            return;
        };
        let steady = (!self.bypassed && self.wet >= 1.0) || self.is_idle();
        if steady {
            self.trails = trails;
            self.pending_trails = None;
        }
    }

    /// The host plays the tail: the block has trails and no lv2:enabled
    /// port to play it by itself
    fn host_trails(&self) -> bool {
        self.trails && self.enabled_port.is_none()
    }

    fn set_enabled_port(&mut self) {
        if let Some(control) = self.enabled_port.and_then(|p| self.controls.get_mut(p)) {
            *control = if self.bypassed { 0.0 } else { 1.0 };
        }
    }

    /// Where the crossfade goes: to dry when bypassed, except for a plugin
    /// that bypasses itself (lv2:enabled) with its trails on, and still
    /// runs. One stopped at once (built bypassed, or by the guard) stays
    /// stopped.
    fn wet_target(&self) -> f32 {
        let runs_bypassed = self.enabled_port.is_some() && self.trails && self.wet > 0.0;
        if self.bypassed && !runs_bypassed {
            0.0
        } else {
            1.0
        }
    }

    /// True when bypassed
    pub fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    /// True when bypassed and not running: faded out, and its tail (if
    /// any) died out
    pub fn is_idle(&self) -> bool {
        self.bypassed && self.wet <= 0.0 && (!self.host_trails() || self.quiet >= self.quiet_limit)
    }

    /// True for a delay or reverb (see [`view_infer::rings_out`])
    pub fn rings_out(&self) -> bool {
        self.rings_out
    }

    /// True for a delay or reverb with its trails on that still plays:
    /// left behind, it has a tail to spill over
    pub fn holds_tail(&self) -> bool {
        self.rings_out && self.has_trails() && !self.is_idle()
    }

    /// True when bypassed and silent: stopped, or a plugin bypassing
    /// itself through its lv2:enabled port that has put out nothing for
    /// a while (it plays its own tail, so only its output tells)
    pub fn tail_over(&self) -> bool {
        self.bypassed
            && (self.is_idle() || (self.enabled_port.is_some() && self.quiet >= self.quiet_limit))
    }

    /// Bypass immediately, without crossfade (when building a chain, or
    /// when the guard switches the plugin off)
    pub fn set_bypass_immediate(&mut self, bypassed: bool) {
        self.bypassed = bypassed;
        self.wet = if bypassed { 0.0 } else { 1.0 };
        // Built bypassed: no tail to play
        self.quiet = if bypassed { self.quiet_limit } else { 0 };
        self.ringing = 0;
        self.tail_gain = 1.0;
        self.set_enabled_port();
    }
}

/// Copy a chunk to the audio inputs, scaled by `gain` per frame if given.
/// A mono input feeds every audio input; a stereo one (`right`) feeds the
/// first two, or their mix a single input.
fn fill_inputs(
    inputs: &mut [Box<[f32]>],
    left: &[f32],
    right: Option<&[f32]>,
    gain: Option<&[f32]>,
) {
    let frames = left.len();
    let count = inputs.len();
    for (i, input) in inputs.iter_mut().enumerate() {
        let input = &mut input[..frames];
        match right {
            Some(r) if count == 1 => {
                for ((s, l), r) in input.iter_mut().zip(left).zip(r) {
                    *s = (l + r) * 0.5;
                }
            }
            Some(r) if i == 1 => input.copy_from_slice(r),
            _ => input.copy_from_slice(left),
        }
        if let Some(gain) = gain {
            for (s, g) in input.iter_mut().zip(gain) {
                *s *= g;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::scanner::PluginScanner;

    fn demo_instance() -> PluginInstance {
        let scanner = PluginScanner::demo();
        let info = scanner
            .find_by_uri("urn:pedalboard:demo:overdrive")
            .unwrap()
            .clone();
        PluginInstance::passthrough(info, 7, 48000.0, 64)
    }

    /// A built-in block
    fn builtin(uri: &str) -> PluginInfo {
        crate::plugins::scanner::builtin_plugins()
            .into_iter()
            .find(|p| p.uri == uri)
            .unwrap()
    }

    /// A mono impulse response of `samples` at 48 kHz, in a new directory
    /// named after `prefix`: (directory, file)
    fn echo_file(prefix: &str, samples: &[f32]) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("echo.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for &s in samples {
            writer.write_sample(s).unwrap();
        }
        writer.finalize().unwrap();
        (dir, path)
    }

    #[test]
    fn passthrough_handles_blocks_larger_than_max_block() {
        let mut plugin = demo_instance();
        let mut buffer: Vec<f32> = (0..200).map(|i| i as f32).collect();
        let expected = buffer.clone();
        plugin.process_in_place(&mut buffer);
        assert_eq!(buffer, expected);
    }

    #[test]
    fn ir_block_convolves_and_mixes() {
        let info = builtin(crate::plugins::scanner::IR_URI);
        let (dir, path) = echo_file("pedalboard-ir", &[1.0, 0.0, 0.0, 0.5]);

        let mut plugin =
            PluginInstance::ir(info.clone(), 1, 48000.0, 64, Some(&path), None).unwrap();
        plugin.set_parameter(2, 0.0); // normalize off
        let mut buffer = vec![0.0f32; 64];
        buffer[0] = 1.0;
        plugin.process_in_place(&mut buffer);
        // Gains settle after the first block: check the second one
        let mut buffer = vec![0.0f32; 64];
        buffer[0] = 1.0;
        plugin.process_in_place(&mut buffer);
        assert!((buffer[0] - 1.0).abs() < 1e-5);
        assert!((buffer[3] - 0.5).abs() < 1e-5);

        // 50 % mix: half dry, half wet
        plugin.set_parameter(1, 50.0);
        for _ in 0..2 {
            buffer = vec![0.0f32; 64];
            buffer[0] = 1.0;
            plugin.process_in_place(&mut buffer);
        }
        assert!((buffer[0] - 1.0).abs() < 1e-5);
        assert!((buffer[3] - 0.25).abs() < 1e-5);

        // Without a file the block is transparent
        let mut empty = PluginInstance::ir(info, 2, 48000.0, 64, None, None).unwrap();
        let mut buffer = vec![0.3f32; 64];
        empty.process_in_place(&mut buffer);
        assert!(buffer.iter().all(|s| (s - 0.3).abs() < 1e-6));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn space_keeps_ringing_once_bypassed() {
        let info = builtin(crate::plugins::scanner::IR_SPACE_URI);
        // An echo 1000 frames late, well after the 10 ms crossfade
        let mut samples = vec![0.0; 1001];
        samples[1000] = 0.5;
        let (dir, path) = echo_file("pedalboard-tail", &samples);

        let mut plugin = PluginInstance::ir(info, 1, 48000.0, 64, Some(&path), None).unwrap();
        assert!(plugin.has_trails());
        plugin.set_parameter(2, 0.0); // normalize off
        plugin.process_in_place(&mut vec![0.0f32; 64]);
        let mut buffer = vec![0.0f32; 64];
        buffer[0] = 1.0;
        plugin.process_in_place(&mut buffer);

        // Bypassed: the input is muted, the echo still comes out
        plugin.set_bypass(true);
        let mut echo = 0.0f32;
        for _ in 0..20 {
            let mut buffer = vec![0.0f32; 64];
            plugin.process_in_place(&mut buffer);
            echo = buffer.iter().fold(echo, |m, s| m.max(s.abs()));
        }
        assert!(echo > 0.05, "echo {echo}");

        // New notes pass dry, without reaching the reverb
        let mut buffer = vec![0.25f32; 64];
        plugin.process_in_place(&mut buffer);
        assert!(buffer.iter().all(|s| (s - 0.25).abs() < 1e-5));

        // Once the tail has died out the block stops running
        for _ in 0..800 {
            plugin.process_in_place(&mut vec![0.0f32; 64]);
        }
        assert!(plugin.quiet >= plugin.quiet_limit);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A Space block holding a long tail: an echo 1000 frames late, then a
    /// quiet hum that lasts a second
    fn ringing_space(prefix: &str) -> (std::path::PathBuf, PluginInstance) {
        let mut samples = vec![0.0; 48_000];
        samples[1000] = 0.5;
        for s in &mut samples[1001..] {
            *s = 0.01;
        }
        let (dir, path) = echo_file(prefix, &samples);
        let info = builtin(crate::plugins::scanner::IR_SPACE_URI);
        let mut plugin = PluginInstance::ir(info, 1, 48000.0, 64, Some(&path), None).unwrap();
        plugin.set_parameter(2, 0.0); // normalize off
        (dir, plugin)
    }

    /// Play an impulse into `plugin`, then `blocks` blocks of silence;
    /// the loudest sample that came out of the silence
    fn ring(plugin: &mut PluginInstance, blocks: usize) -> f32 {
        let mut loudest = 0.0f32;
        for _ in 0..blocks {
            let mut buffer = vec![0.0f32; 64];
            plugin.process_in_place(&mut buffer);
            loudest = buffer.iter().fold(loudest, |m, s| m.max(s.abs()));
        }
        loudest
    }

    #[test]
    fn trails_turned_off_cut_the_tail_at_the_bypass() {
        let (dir, mut plugin) = ringing_space("pedalboard-no-trails");
        plugin.set_trails(false);
        assert!(!plugin.has_trails());
        let mut buffer = vec![0.0f32; 64];
        buffer[0] = 1.0;
        plugin.process_in_place(&mut buffer);

        // Bypassed: crossfaded to dry, the echo never comes out
        plugin.set_bypass(true);
        assert!(ring(&mut plugin, 20) < 1e-3);
        assert!(plugin.is_idle());
        // New notes pass dry
        let mut buffer = vec![0.25f32; 64];
        plugin.process_in_place(&mut buffer);
        assert!(buffer.iter().all(|s| (s - 0.25).abs() < 1e-6));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_trails_change_never_cuts_a_tail_playing() {
        let (dir, mut plugin) = ringing_space("pedalboard-trails-change");
        let mut buffer = vec![0.0f32; 64];
        buffer[0] = 1.0;
        plugin.process_in_place(&mut buffer);
        plugin.set_bypass(true);
        ring(&mut plugin, 4);

        // Turned off while it rings: the tail plays on
        plugin.set_trails(false);
        assert!(ring(&mut plugin, 20) > 0.05);
        assert!(!plugin.is_idle());

        // Switched on again, fully on: the change is taken, and the next
        // bypass goes quiet
        plugin.set_bypass(false);
        ring(&mut plugin, 10);
        assert!(!plugin.trails && plugin.pending_trails.is_none());
        plugin.set_bypass(true);
        ring(&mut plugin, 10);
        assert!(plugin.is_idle());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_endless_tail_fades_out_after_the_limit() {
        let (dir, mut plugin) = ringing_space("pedalboard-tail-limit");
        // A short limit stands for the 30 s: the hum lasts a second
        plugin.ring_limit = 2000;
        let mut buffer = vec![0.0f32; 64];
        buffer[0] = 1.0;
        plugin.process_in_place(&mut buffer);
        plugin.set_bypass(true);
        // The hum still rings past the limit, then fades in 10 ms (480
        // frames) and the block stops, long before the hum would end
        let mut levels = Vec::new();
        for _ in 0..60 {
            let mut buffer = vec![0.0f32; 64];
            plugin.process_in_place(&mut buffer);
            levels.push(buffer.iter().fold(0.0f32, |m, s| m.max(s.abs())));
        }
        assert!(levels[20] > 1e-3, "rings before the limit");
        assert!(levels[50..].iter().all(|&l| l == 0.0), "{levels:?}");
        assert!(plugin.is_idle());
        // Past the limit (31 blocks in) the hum only goes down
        assert!(
            levels[31..].windows(2).all(|w| w[1] <= w[0] + 1e-6),
            "{levels:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_interface_level_drives_a_hidden_control() {
        use crate::plugins::interface_level::ROLE;
        use crate::plugins::scanner::PortInfo;
        let port = |index, port_type, symbol: &str| PortInfo {
            index,
            port_type,
            name: symbol.into(),
            symbol: symbol.into(),
            min: -10.0,
            max: 24.0,
            default: -0.79,
            ..PortInfo::default()
        };
        let info = PluginInfo {
            uri: "urn:test:circuit".into(),
            name: "Circuit".into(),
            category: crate::plugins::scanner::PluginCategory::Distortion,
            ports: vec![
                port(0, PortType::AudioInput, "in"),
                port(1, PortType::AudioOutput, "out"),
                port(2, PortType::ControlInput, "drive"),
                PortInfo {
                    role: Some(ROLE.into()),
                    ..port(3, PortType::ControlInput, "input_level")
                },
                port(4, PortType::ControlInput, "level"),
            ],
            ..PluginInfo::default()
        };
        // Not a parameter: not shown, saved, learned or loaded from a preset
        let symbols: Vec<_> = info.control_inputs().map(|p| p.symbol.as_str()).collect();
        assert_eq!(symbols, ["drive", "level"]);
        let values = info.values_by_symbol(&[0.25, 0.5]);
        assert!(!values.contains_key("input_level"));
        let mut saved = values.clone();
        saved.insert("input_level".into(), 20.0);
        assert_eq!(info.values_from_saved(None, Some(&saved)), [0.25, 0.5]);

        let mut plugin = PluginInstance::passthrough(info, 1, 48000.0, 64);
        assert_eq!(plugin.param_ports.len(), 2);
        // Not set (the level tests start with): the factory voicing
        let mut buffer = [0.0f32; 64];
        plugin.process_in_place(&mut buffer);
        assert_eq!(plugin.controls()[3], -0.79);
        // Set, as each run does from the shared level, in the control's range
        plugin.calibrate(Some(8.5));
        assert_eq!(plugin.controls()[3], 8.5);
        plugin.calibrate(Some(30.0));
        assert_eq!(plugin.controls()[3], 24.0);
        plugin.calibrate(None);
        assert_eq!(plugin.controls()[3], -0.79);
        // Parameters still land on their own ports
        plugin.set_parameter(1, 0.75);
        assert_eq!(plugin.controls()[4], 0.75);
    }

    #[test]
    fn a_plugin_bypassing_itself_obeys_its_trails() {
        use crate::plugins::scanner::PortInfo;
        let port = |index, port_type, enabled| PortInfo {
            index,
            port_type,
            enabled,
            name: format!("p{index}"),
            symbol: format!("p{index}"),
            max: 1.0,
            default: 1.0,
            ..PortInfo::default()
        };
        let info = PluginInfo {
            uri: "urn:test:self-bypass".into(),
            name: "Self Bypass".into(),
            category: crate::plugins::scanner::PluginCategory::Delay,
            ports: vec![
                port(0, PortType::AudioInput, false),
                port(1, PortType::AudioOutput, false),
                port(2, PortType::ControlInput, true),
            ],
            ..PluginInfo::default()
        };
        // Trails on (the default): bypassed through its port, it runs on
        let mut plugin = PluginInstance::passthrough(info.clone(), 1, 48000.0, 64);
        plugin.set_bypass(true);
        ring(&mut plugin, 20);
        assert_eq!(plugin.controls()[2], 0.0);
        assert!(!plugin.is_idle());
        // Its tail is over once nothing has come out of it for a while
        assert!(!plugin.tail_over());
        ring(&mut plugin, 48000 / 2 / 64 + 1);
        assert!(plugin.tail_over());
        plugin.set_bypass(false);
        assert!(!plugin.tail_over());

        // Trails off: its port says bypassed and the host fades it to dry
        let mut plugin = PluginInstance::passthrough(info, 1, 48000.0, 64);
        plugin.set_trails(false);
        plugin.set_bypass(true);
        ring(&mut plugin, 20);
        assert_eq!(plugin.controls()[2], 0.0);
        assert!(plugin.is_idle() && plugin.tail_over());
        plugin.set_bypass(false);
        assert_eq!(plugin.controls()[2], 1.0);
        assert!(!plugin.is_idle());
    }

    #[cfg(feature = "nam")]
    #[test]
    fn nam_block_without_model_applies_gains() {
        let info = builtin(crate::plugins::scanner::NAM_URI);
        let mut plugin = PluginInstance::nam(info, 1, 48000.0, 64, None).unwrap();
        let mut buffer = vec![0.5f32; 64];
        plugin.process_in_place(&mut buffer);
        assert_eq!(buffer, vec![0.5; 64]);

        plugin.set_parameter(1, -6.0); // output -6 dB, ramped over one block
        let mut buffer = vec![0.5f32; 128];
        plugin.process_in_place(&mut buffer);
        assert!((buffer[127] - 0.5 * 10f32.powf(-6.0 / 20.0)).abs() < 1e-4);
    }

    #[cfg(feature = "nam")]
    #[test]
    fn nam_normalize_and_calibrate_are_separate() {
        // Captured at +18.3 dBu, loudness -20 dB; the interface level is
        // the default +12 dBu (tests never change it)
        let model = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("third_party/NeuralAudio/deps/NeuralAmpModelerCore/example_models/wavenet.nam");
        let info = builtin(crate::plugins::scanner::NAM_URI);
        let normalize = info.parameter_index("normalize").unwrap();
        let calibrate = info.parameter_index("calibrate").unwrap();
        let mut plugin = PluginInstance::nam(info, 1, 48000.0, 64, Some(&model)).unwrap();
        let mut gains_db = |normalize_on: bool, calibrate_on: bool| {
            plugin.set_parameter(normalize, f32::from(u8::from(normalize_on)));
            plugin.set_parameter(calibrate, f32::from(u8::from(calibrate_on)));
            let Backend::Nam(block) = &plugin.backend else {
                panic!("not a neural block")
            };
            let (input, output) = block.target_gains(&plugin.controls);
            (20.0 * input.log10(), 20.0 * output.log10())
        };
        let close = |(a, b): (f32, f32), (c, d): (f32, f32)| {
            assert!((a - c).abs() < 1e-3 && (b - d).abs() < 1e-3, "{a} {b}");
        };
        // Both on by default: what the single Normalize did
        close(gains_db(true, true), (12.0 - 18.3, -18.0 + 20.0207));
        close(gains_db(true, false), (0.0, -18.0 + 20.0207));
        close(gains_db(false, true), (12.0 - 18.3, 0.0));
        close(gains_db(false, false), (0.0, 0.0));
    }

    #[cfg(feature = "nam")]
    #[test]
    fn nam_tone_stack_runs_before_or_after_the_model() {
        let info = builtin(crate::plugins::scanner::NAM_URI);
        // A low tone: the bass shelf boosts it in both positions
        let tone: Vec<f32> = (0..4800)
            .map(|i| 0.1 * (i as f32 * 2.0 * std::f32::consts::PI * 80.0 / 48000.0).sin())
            .collect();
        let peak = |eq_position: f32| {
            let mut plugin = PluginInstance::nam(info.clone(), 1, 48000.0, 64, None).unwrap();
            plugin.set_parameter(5, 10.0); // bass up
            plugin.set_parameter(9, eq_position);
            let mut peak = 0.0f32;
            for chunk in tone.chunks(64) {
                let mut buffer = chunk.to_vec();
                plugin.process_in_place(&mut buffer);
                peak = buffer.iter().fold(peak, |p, s| p.max(s.abs()));
            }
            peak
        };
        let (pre, post) = (peak(0.0), peak(1.0));
        assert!(pre > 0.15 && post > 0.15, "pre {pre}, post {post}");
        // Without a model both orders sound the same
        assert!((pre - post).abs() < 1e-3);
    }

    #[test]
    fn parameters_are_clamped() {
        let mut plugin = demo_instance();
        assert_eq!(plugin.parameter(0), Some(0.5));
        plugin.set_parameter(0, 5.0);
        assert_eq!(plugin.parameter(0), Some(1.0));
        plugin.set_parameter(99, 1.0); // ignored
        assert_eq!(plugin.parameter(99), None);
    }
}
