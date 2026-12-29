//! Real-time effect chain: a tree of plugins and splits (A/B, Mix, L/R),
//! built off the audio thread from a `ChainSpec` and processed in place.
//!
//! The guitar comes in mono. In stereo mode the signal becomes stereo where
//! something makes it so: an L/R split (top branch to the left output,
//! bottom branch to the right one), a plugin with two outputs, or a stereo
//! impulse response. Whether each point of the chain is mono or stereo is
//! known when the chain is built (`SignalMap` gives it to the UI): mono
//! points only process the left buffer. A Mix split can also place each
//! branch between left and right (pan).
//! On a stereo signal, impulse responses and mono LV2 plugins run twice
//! (one instance per side); neural models, too costly to double, play the
//! mix of both sides on both. In mono mode everything stays mono and L/R
//! splits are summed.
//!
//! Send and return blocks (`scanner::SEND_URI`, `RETURN_URI`) are run by
//! the chain itself: a return brings an input of the interface into the
//! signal, a send adds the signal to a send bus (`ChainIo`).
//!
//! Blocks can be late (an LV2 plugin reporting its latency). The branches
//! of a split are delayed to the latest of them before they meet, a return
//! delays its input to meet the signal at its place, and a late block
//! delays its own dry signal: see `crate::audio::latency`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tracing::warn;

use super::guard::Guard;
use super::instance::PluginInstance;
use super::lv2_host::Lv2Host;
use super::scanner::{self, FileKind};
use crate::audio::dsp_pool;
use crate::audio::latency::{BlockLatency, DelayLine, EffectsLatency};
use crate::audio::routing::MAX_SENDS;
use crate::audio::spectrum::BlockTap;
use crate::audio::split_chain::{ChainNode, SplitType};
use crate::audio::transport::{Position, TransportEvent};
use crate::midi::RawMidi;
use crate::monitor::BlockMeter;
use crate::sync::MutexExt;

mod route;
mod signal_map;
mod split;
mod wave;

use route::RouteProc;
use signal_map::plugin_routing;
pub use signal_map::SignalMap;
use split::{has_send, may_be_late, nodes_latency, SplitProc, SplitSettings};
use wave::{partition, Wave, COST_WEIGHT, PEAK_CORES, STAGE_LOAD, WAVE_MIN, WAVE_PARTS};
pub use wave::{set_stage_load, take_peak_cores};
#[cfg(test)]
mod tests;

/// How long a new LV2 instance may take to load its files before its
/// chain goes to the audio thread anyway
const FILE_LOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Split gain ramp duration (A/B switching and mix changes)
const SPLIT_RAMP_SECONDS: f32 = 0.01;

/// Everything needed to build a chain: structure plus parameter values.
#[derive(Debug, Clone, Default)]
pub struct ChainSpec {
    /// Incremented by the UI side on every structural change; commands sent
    /// after this spec carry the same generation so they can be replayed on
    /// the chain once it is built.
    pub generation: u64,
    pub nodes: Vec<ChainNode>,
    /// Parameter values per plugin instance_id
    pub params: HashMap<usize, Vec<f32>>,
    /// File loaded by a block (NAM model), as an absolute path
    pub files: HashMap<usize, PathBuf>,
    /// Files of the LV2 plugins that load some: (parameter URI, absolute
    /// path) per instance_id
    pub param_files: HashMap<usize, Vec<(String, PathBuf)>>,
    /// Two outputs (L/R splits and stereo blocks); otherwise mono
    pub stereo: bool,
    /// Tempo sent to plugins taking the transport (0: none)
    pub bpm: f32,
    /// Trails turned on or off by the user, per plugin instance_id; the
    /// others keep the plugin's default
    pub trails: HashMap<usize, bool>,
    /// Saved LV2 plugin state (Turtle, see `lv2_state`) per instance_id,
    /// given to the new instance before its parameters and files
    pub states: HashMap<usize, String>,
}

/// What the chain reads and writes besides its own signal, for one audio
/// period: the inputs of the interface (returns), the send buses (sends)
/// and where the music is (plugins following the transport)
pub struct ChainIo<'a> {
    /// Buffer of each input, for the whole period
    inputs: &'a [&'a [f32]],
    /// Send buses (left, right), for the whole period; sends add to them,
    /// so the caller clears them every period
    sends: &'a mut [[Vec<f32>; 2]],
    /// Start of the part of the period being processed
    offset: usize,
    /// Level of the sends over that part (a chain fading out of a switch
    /// fades its sends too): at its start, and its change per sample
    gain: f32,
    gain_step: f32,
    /// Frames the signal is late by at the block being processed, and
    /// where the last send before it took the signal (a return meets the
    /// signal coming back from an effect loop there)
    latency: usize,
    send_mark: Option<usize>,
    /// Where the music is at the start of the period (none: no transport
    /// is sent to the plugins)
    start: Option<Position>,
}

impl<'a> ChainIo<'a> {
    pub fn new(inputs: &'a [&'a [f32]], sends: &'a mut [[Vec<f32>; 2]]) -> Self {
        Self {
            inputs,
            sends,
            offset: 0,
            gain: 1.0,
            gain_step: 0.0,
            latency: 0,
            send_mark: None,
            start: None,
        }
    }

    /// Set where the music is at the start of the period
    pub fn set_start(&mut self, start: Option<Position>) {
        self.start = start;
    }

    /// Where the music is at the start of the period
    pub fn start(&self) -> Option<Position> {
        self.start
    }

    /// Where the music is at the part being processed
    fn position(&self) -> Option<Position> {
        self.start.map(|p| p.after(self.offset))
    }

    /// The part of the period starting at `offset`, with the sends going
    /// from `from` to `to` over its `len` samples
    pub fn part(&mut self, offset: usize, len: usize, from: f32, to: f32) {
        self.offset = offset;
        self.gain = from;
        self.gain_step = (to - from) / len.max(1) as f32;
    }

    /// The same inputs and part, without the sends: for a branch run on
    /// another core, which must not add to the buses at the same time
    pub fn without_sends(&self) -> ChainIo<'a> {
        ChainIo {
            inputs: self.inputs,
            sends: &mut [],
            offset: self.offset,
            gain: self.gain,
            gain_step: self.gain_step,
            latency: self.latency,
            send_mark: self.send_mark,
            start: self.start,
        }
    }
}

impl ChainIo<'_> {
    /// The same sends and part, without the inputs: returns play silence
    /// (a chain left behind by a preset change, whose tails ring out)
    pub fn without_inputs(&mut self) -> ChainIo<'_> {
        ChainIo {
            inputs: &[],
            sends: &mut *self.sends,
            offset: self.offset,
            gain: self.gain,
            gain_step: self.gain_step,
            latency: self.latency,
            send_mark: self.send_mark,
            start: self.start,
        }
    }
}

/// No inputs and no sends: returns play silence, sends go nowhere
pub fn no_io<R>(f: impl FnOnce(&mut ChainIo) -> R) -> R {
    let mut sends: [[Vec<f32>; 2]; 0] = [];
    f(&mut ChainIo::new(&[], &mut sends))
}

/// Live change applied to the running chain without rebuilding it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChainCommand {
    SetParameter {
        instance_id: usize,
        index: usize,
        value: f32,
    },
    /// Bypass a plugin or a whole split
    SetEnabled {
        instance_id: usize,
        enabled: bool,
    },
    SetSplitAb {
        instance_id: usize,
        select_a: bool,
    },
    SetSplitMix {
        instance_id: usize,
        ratio: f32,
    },
    /// Mix split: position of the top and bottom branches (-1 left … 1 right)
    SetSplitPan {
        instance_id: usize,
        pan: [f32; 2],
    },
    /// What feeds a branch of a split (0 top, 1 bottom): the signal
    /// reaching the split (None) or an input of the interface
    SetSplitInput {
        instance_id: usize,
        branch: usize,
        input: Option<usize>,
    },
    /// Bypassed, a block lets its tail ring out, or not
    SetTrails {
        instance_id: usize,
        trails: bool,
    },
    /// Tempo of the transport (plugins taking time:Position)
    SetTempo {
        bpm: f32,
    },
    /// A beat or a bar starts now (a tap, a MIDI Start): for the transport
    /// clock of the audio thread, nothing in the chain changes
    Transport(TransportEvent),
}

impl ChainCommand {
    /// Instance the command is for; None when it is for all of them
    fn target(&self) -> Option<usize> {
        Some(match *self {
            ChainCommand::SetParameter { instance_id, .. }
            | ChainCommand::SetEnabled { instance_id, .. }
            | ChainCommand::SetTrails { instance_id, .. }
            | ChainCommand::SetSplitAb { instance_id, .. }
            | ChainCommand::SetSplitMix { instance_id, .. }
            | ChainCommand::SetSplitPan { instance_id, .. }
            | ChainCommand::SetSplitInput { instance_id, .. } => instance_id,
            ChainCommand::SetTempo { .. } | ChainCommand::Transport(_) => return None,
        })
    }
}

/// Left and right gains placing a branch at `pan` (-1 left … 1 right). The
/// centre keeps both sides at full level, so a centred mix sounds as in
/// mono; hard left and right make an L/R split.
pub(crate) fn pan_gains(pan: f32) -> (f32, f32) {
    let pan = pan.clamp(-1.0, 1.0);
    ((1.0 - pan).min(1.0), (1.0 + pan).min(1.0))
}

/// True for a Mix split that places a branch off centre (stereo output)
pub fn is_panned(split_type: SplitType, pan: [f32; 2]) -> bool {
    split_type == SplitType::Mix && pan.iter().any(|&p| p != 0.0)
}

/// Move `current` towards `target` by at most `step`
#[inline]
pub(crate) fn ramp(current: &mut f32, target: f32, step: f32) {
    if *current < target {
        *current = (*current + step).min(target);
    } else if *current > target {
        *current = (*current - step).max(target);
    }
}

/// A plugin, with a second instance for the right side when a mono block
/// processes a stereo signal (dual mono)
struct PluginProc {
    left: Box<PluginInstance>,
    right: Option<Box<PluginInstance>>,
    stereo_in: bool,
    stereo_out: bool,
    /// Nanoseconds spent processing (see `BlockMeter`)
    spent: Arc<AtomicU64>,
    /// Records the sound in and out while the block's view is shown
    tap: &'static BlockTap,
    /// Silences a non-finite output, and switches the plugin off when it
    /// takes too much of the period or keeps putting out non-finite
    /// samples (see `guard`)
    guard: Guard,
    /// Where its latency is shown, for a plugin that reports one
    latency_slot: Option<Arc<AtomicU32>>,
    /// Test only: what each run costs, as the guard sees it (see
    /// [`PluginProc::run_nanos`])
    #[cfg(test)]
    cost: std::time::Duration,
}

impl PluginProc {
    /// Process the block at `position` of the music
    fn process(&mut self, l: &mut [f32], r: &mut [f32], position: Option<Position>) {
        let start = Instant::now();
        for instance in self.instances() {
            instance.set_position(position);
        }
        if self.tap.watches(self.left.instance_id) {
            self.tap.record_input(l, r, self.stereo_in);
            self.run(l, r);
            self.tap.record_output(l, r, self.stereo_out);
            self.tap.record_controls(self.left.controls());
            if let Some(frame) = self.left.stream_frame() {
                self.tap.record_stream(
                    self.left.instance_id,
                    frame.channels,
                    frame.position,
                    frame.values(),
                );
            }
        } else {
            self.run(l, r);
        }
        if let Some(slot) = &self.latency_slot {
            slot.store(self.latency() as u32, Ordering::Relaxed);
        }
        let nanos = self.run_nanos(start);
        self.spent.fetch_add(nanos, Ordering::Relaxed);
        let outputs: &mut [&mut [f32]] = if self.stereo_out {
            &mut [l, r]
        } else {
            &mut [l]
        };
        if self.guard.check(nanos, outputs) {
            // Off at once: it stops running, without a tail
            for instance in self.instances() {
                instance.set_bypass_immediate(true);
            }
        }
    }

    /// Nanoseconds the run started at `start` took
    #[cfg(not(test))]
    fn run_nanos(&self, start: Instant) -> u64 {
        start.elapsed().as_nanos() as u64
    }

    /// A test gives the cost of a run (a slow plugin) instead of reading
    /// the clock: its thread is not real time, and the system pausing it
    /// in the middle of a run would make any plugin look slow to the guard
    #[cfg(test)]
    fn run_nanos(&self, _start: Instant) -> u64 {
        self.cost.as_nanos() as u64
    }

    /// Bypass or not, from the user. Switching the plugin on re-arms the
    /// guard. Switched off by the guard, it already is: the UI confirming
    /// it must not let the plugin play its tail again.
    fn set_enabled(&mut self, enabled: bool) {
        if self.guard.tripped() {
            if !enabled {
                return;
            }
            self.guard.rearm();
        }
        for instance in self.instances() {
            instance.set_bypass(!enabled);
        }
    }

    fn run(&mut self, l: &mut [f32], r: &mut [f32]) {
        match &mut self.right {
            Some(right) => {
                if !self.stereo_in {
                    r.copy_from_slice(l);
                }
                self.left.process_in_place(l);
                right.process_in_place(r);
            }
            None => self
                .left
                .process(l, self.stereo_out.then_some(r), self.stereo_in),
        }
    }

    fn instances(&mut self) -> impl Iterator<Item = &mut PluginInstance> {
        std::iter::once(&mut *self.left).chain(self.right.as_deref_mut())
    }

    /// Frames the block is late by (both sides of a dual mono block are
    /// the same plugin)
    fn latency(&self) -> usize {
        self.left
            .latency()
            .max(self.right.as_ref().map_or(0, |r| r.latency()))
    }
}

enum ProcNode {
    Plugin(Box<PluginProc>),
    Split(Box<SplitProc>),
    Route(Box<RouteProc>),
}

/// Process `l` (and `r` where the signal is stereo) through `nodes`
fn process_nodes(nodes: &mut [ProcNode], l: &mut [f32], r: &mut [f32], io: &mut ChainIo) {
    for node in nodes {
        node.process(l, r, io);
    }
}

/// Give the returns of `nodes` a delay for their input
fn add_return_delays(nodes: &mut [ProcNode], sample_rate: f32) {
    for node in nodes {
        match node {
            ProcNode::Route(route) if !route.send => {
                route.delay = Some(Box::new(DelayLine::new(sample_rate)));
            }
            ProcNode::Split(split) => {
                add_return_delays(&mut split.top, sample_rate);
                add_return_delays(&mut split.bottom, sample_rate);
            }
            _ => {}
        }
    }
}

/// Shortest and longest latency of the sends to each bus in `nodes`
fn send_latencies(nodes: &[ProcNode], buses: &mut [Option<(usize, usize)>; MAX_SENDS]) {
    for node in nodes {
        match node {
            ProcNode::Route(route) if route.send => {
                if let Some(bus) = buses.get_mut(route.port) {
                    let (min, max) = bus.unwrap_or((route.at, route.at));
                    *bus = Some((min.min(route.at), max.max(route.at)));
                }
            }
            ProcNode::Split(split) => {
                send_latencies(&split.top, buses);
                send_latencies(&split.bottom, buses);
            }
            _ => {}
        }
    }
}

impl ProcNode {
    /// Frames the block is late by, as last reported
    fn latency(&self) -> usize {
        match self {
            ProcNode::Plugin(plugin) => plugin.latency(),
            ProcNode::Split(split) => split.latency(),
            ProcNode::Route(_) => 0,
        }
    }

    /// Process the block, and move `io` past it: the signal after it is
    /// as late as the block makes it
    fn process(&mut self, l: &mut [f32], r: &mut [f32], io: &mut ChainIo) {
        let at = io.latency;
        match self {
            ProcNode::Plugin(plugin) => plugin.process(l, r, io.position()),
            ProcNode::Split(split) => split.process(l, r, io),
            ProcNode::Route(route) => route.process(l, r, io),
        }
        io.latency = at + self.latency();
    }
}

fn for_each_instance(nodes: &mut [ProcNode], f: &mut impl FnMut(&mut PluginInstance)) {
    for node in nodes {
        match node {
            ProcNode::Plugin(plugin) => plugin.instances().for_each(&mut *f),
            ProcNode::Split(split) => {
                for_each_instance(&mut split.top, f);
                for_each_instance(&mut split.bottom, f);
            }
            ProcNode::Route(_) => {}
        }
    }
}

/// True if `f` holds for any plugin instance in `nodes`
fn any_instance(nodes: &[ProcNode], f: &impl Fn(&PluginInstance) -> bool) -> bool {
    nodes.iter().any(|node| match node {
        ProcNode::Plugin(plugin) => f(&plugin.left) || plugin.right.as_deref().is_some_and(f),
        ProcNode::Split(split) => any_instance(&split.top, f) || any_instance(&split.bottom, f),
        ProcNode::Route(_) => false,
    })
}

/// Set `nodes` to spill over (see [`EffectChain::spill`]), the signal
/// entering them holding a tail if `ringing`; returns whether the signal
/// out of them does
fn spill_nodes(nodes: &mut [ProcNode], mut ringing: bool) -> bool {
    for node in nodes {
        match node {
            ProcNode::Plugin(plugin) => {
                let tail = plugin.left.holds_tail();
                // A delay or reverb rings out (or, its trails off, stops);
                // a block before any of them only gets silence: off. A
                // block after one keeps shaping its tail.
                if plugin.left.rings_out() || !ringing {
                    for instance in plugin.instances().filter(|i| !i.is_bypassed()) {
                        instance.set_bypass(true);
                    }
                }
                ringing |= tail;
            }
            ProcNode::Split(split) => {
                // A branch fed by an input gets silence from now on
                let [top_in, bottom_in] = split.feeds.each_ref().map(|feed| ringing && !feed.own());
                let top = spill_nodes(&mut split.top, top_in);
                let bottom = spill_nodes(&mut split.bottom, bottom_in);
                ringing = top || bottom;
            }
            // A return brings in its input instead: silence from now on
            ProcNode::Route(route) if !route.send => ringing = false,
            ProcNode::Route(_) => {}
        }
    }
    ringing
}

/// Apply a command to the node it targets; returns true if found
fn apply_to(nodes: &mut [ProcNode], command: &ChainCommand) -> bool {
    let Some(target) = command.target() else {
        return false;
    };
    for node in nodes {
        match node {
            ProcNode::Plugin(plugin) if plugin.left.instance_id == target => {
                match *command {
                    ChainCommand::SetParameter { index, value, .. } => {
                        for instance in plugin.instances() {
                            instance.set_parameter(index, value)
                        }
                    }
                    ChainCommand::SetEnabled { enabled, .. } => plugin.set_enabled(enabled),
                    ChainCommand::SetTrails { trails, .. } => {
                        for instance in plugin.instances() {
                            instance.set_trails(trails)
                        }
                    }
                    _ => {}
                }
                return true;
            }
            ProcNode::Route(route) if route.instance_id == target => {
                match *command {
                    ChainCommand::SetParameter { index, value, .. } => {
                        route.set_parameter(index, value)
                    }
                    ChainCommand::SetEnabled { enabled, .. } => route.enabled = enabled,
                    _ => {}
                }
                return true;
            }
            ProcNode::Split(split) => {
                if split.instance_id == target {
                    match *command {
                        ChainCommand::SetEnabled { enabled, .. } => split.enabled = enabled,
                        ChainCommand::SetSplitAb { select_a, .. } => split.select_a = select_a,
                        ChainCommand::SetSplitMix { ratio, .. } => {
                            split.mix = ratio.clamp(0.0, 1.0)
                        }
                        ChainCommand::SetSplitPan { pan, .. } => {
                            split.pan = pan.map(|p| p.clamp(-1.0, 1.0))
                        }
                        ChainCommand::SetSplitInput { branch, input, .. } => {
                            if let Some(feed) = split.feeds.get_mut(branch) {
                                feed.set(input);
                            }
                        }
                        ChainCommand::SetParameter { .. }
                        | ChainCommand::SetTrails { .. }
                        | ChainCommand::SetTempo { .. }
                        | ChainCommand::Transport(_) => {}
                    }
                    return true;
                }
                if apply_to(&mut split.top, command) || apply_to(&mut split.bottom, command) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Effect chain processed by the audio thread
pub struct EffectChain {
    nodes: Vec<ProcNode>,
    max_block: usize,
    plugin_count: usize,
    /// The output is stereo (else the right side copies the left one)
    stereo_out: bool,
    sample_rate: f32,
    /// Time each node takes per period, in seconds (moving average), and
    /// the time it took in the period being processed
    costs: Vec<f32>,
    spent: Vec<f32>,
    /// A send somewhere: the chain stays on the audio thread, which owns
    /// the send buses
    has_send: bool,
    /// Tempo of its preset, for the transport (0: none)
    bpm: f32,
}

impl EffectChain {
    /// Empty chain (passthrough)
    pub fn empty(max_block: usize) -> Self {
        Self {
            nodes: Vec::new(),
            max_block: max_block.max(1),
            plugin_count: 0,
            stereo_out: false,
            sample_rate: 48000.0,
            costs: Vec::new(),
            spent: Vec::new(),
            has_send: false,
            bpm: 0.0,
        }
    }

    /// Instantiate every plugin of `spec`. Plugins that fail to load are
    /// skipped (and reported) so the rest of the chain still works.
    pub fn build(
        spec: &ChainSpec,
        host: &Lv2Host,
        sample_rate: f32,
        max_block: usize,
    ) -> (Self, Vec<String>) {
        let mut chain = Self::empty(max_block);
        let mut errors = Vec::new();
        BlockTap::global().set_rate(sample_rate);
        let (nodes, stereo_out) =
            chain.build_nodes(&spec.nodes, false, spec, host, sample_rate, &mut errors);
        chain.nodes = nodes;
        chain.stereo_out = stereo_out;
        chain.sample_rate = sample_rate;
        chain.costs = vec![0.0; chain.nodes.len()];
        chain.spent = vec![0.0; chain.nodes.len()];
        chain.has_send = has_send(&chain.nodes);
        if may_be_late(&chain.nodes) {
            add_return_delays(&mut chain.nodes, sample_rate);
        }
        chain.bpm = spec.bpm;
        (chain, errors)
    }

    /// Build `nodes` for an input that is stereo or not; returns them with
    /// the stereo-ness of their output
    fn build_nodes(
        &mut self,
        nodes: &[ChainNode],
        mut stereo: bool,
        spec: &ChainSpec,
        host: &Lv2Host,
        sample_rate: f32,
        errors: &mut Vec<String>,
    ) -> (Vec<ProcNode>, bool) {
        let mut built = Vec::with_capacity(nodes.len());
        for node in nodes {
            match node {
                ChainNode::Plugin {
                    instance_id,
                    uri,
                    enabled,
                    ..
                } if scanner::is_routing(uri) => {
                    let values = spec.params.get(instance_id).map_or(&[][..], Vec::as_slice);
                    let send = uri == scanner::SEND_URI;
                    let route =
                        RouteProc::new(*instance_id, send, values, *enabled, stereo, sample_rate);
                    self.plugin_count += 1;
                    built.push(ProcNode::Route(Box::new(route)));
                }
                ChainNode::Plugin {
                    instance_id,
                    uri,
                    enabled,
                    ..
                } => {
                    let file = spec.files.get(instance_id).map(PathBuf::as_path);
                    let kind = scanner::file_block(uri).map(|b| b.kind);
                    let state = spec.states.get(instance_id).map(String::as_str);
                    let instantiate = |channel| {
                        host.instantiate_channel(
                            uri,
                            *instance_id,
                            sample_rate,
                            self.max_block,
                            file,
                            channel,
                            state,
                        )
                        .map(|mut plugin| {
                            if let Some(values) = spec.params.get(instance_id) {
                                for (index, value) in values.iter().enumerate() {
                                    plugin.set_parameter(index, *value);
                                }
                            }
                            if let Some(files) = spec.param_files.get(instance_id) {
                                plugin.load_files(files, FILE_LOAD_TIMEOUT);
                            }
                            plugin.set_bypass_immediate(!enabled);
                            if let Some(&trails) = spec.trails.get(instance_id) {
                                plugin.set_trails(trails);
                            }
                            plugin.settle_latency();
                            Box::new(plugin)
                        })
                    };
                    let (dual, _) = plugin_routing(spec, host, uri, *instance_id, stereo);
                    let ir = kind == Some(FileKind::ImpulseResponse);
                    let left = instantiate((dual && ir).then_some(0));
                    match left {
                        Ok(left) => {
                            // The left instance stands for the block when
                            // its state is saved
                            host.register_state(*instance_id, spec.generation, &left);
                            let right = if dual {
                                match instantiate(ir.then_some(1)) {
                                    Ok(right) => Some(right),
                                    Err(e) => {
                                        warn!(
                                            uri = %uri,
                                            error = format_args!("{e:#}"),
                                            "No right-side instance, the block plays in mono"
                                        );
                                        None
                                    }
                                }
                            } else {
                                None
                            };
                            let stereo_out = right.is_some()
                                || stereo
                                || (spec.stereo && left.audio_ports().1 >= 2);
                            let latency_slot = left.reports_latency().then(|| {
                                let slot = BlockLatency::global().slot(*instance_id);
                                slot.store(left.latency() as u32, Ordering::Relaxed);
                                slot
                            });
                            self.plugin_count += 1;
                            built.push(ProcNode::Plugin(Box::new(PluginProc {
                                left,
                                right,
                                stereo_in: stereo,
                                stereo_out,
                                spent: BlockMeter::global().counter(*instance_id),
                                tap: BlockTap::global(),
                                guard: Guard::new(*instance_id, sample_rate, self.max_block),
                                latency_slot,
                                #[cfg(test)]
                                cost: std::time::Duration::ZERO,
                            })));
                            stereo = stereo_out;
                        }
                        Err(e) => {
                            warn!(
                                uri = %uri,
                                error = format_args!("{e:#}"),
                                "Plugin skipped from the chain"
                            );
                            errors.push(format!("{}: {}", uri, e));
                        }
                    }
                }
                ChainNode::Split {
                    instance_id,
                    split_type,
                    enabled,
                    top_chain,
                    bottom_chain,
                    ab_select_a,
                    mix_ratio,
                    pan,
                    branch_inputs,
                    ..
                } => {
                    // Each side of an L/R split gets a mono signal
                    let sides = spec.stereo && *split_type == SplitType::Lr;
                    let branch_in = stereo && !sides;
                    let (top, top_stereo) =
                        self.build_nodes(top_chain, branch_in, spec, host, sample_rate, errors);
                    let (bottom, bottom_stereo) =
                        self.build_nodes(bottom_chain, branch_in, spec, host, sample_rate, errors);
                    let panned = spec.stereo && is_panned(*split_type, *pan);
                    let stereo_out = sides || panned || stereo || top_stereo || bottom_stereo;
                    let settings = SplitSettings {
                        instance_id: *instance_id,
                        split_type: *split_type,
                        enabled: *enabled,
                        select_a: *ab_select_a,
                        mix: *mix_ratio,
                        pan: *pan,
                        inputs: *branch_inputs,
                    };
                    let split = SplitProc::new(
                        settings,
                        (top, top_stereo),
                        (bottom, bottom_stereo),
                        stereo,
                        stereo_out,
                        self.max_block,
                        sample_rate,
                    );
                    built.push(ProcNode::Split(Box::new(split)));
                    stereo = stereo_out;
                }
            }
        }
        (built, stereo)
    }

    /// Process the mono input in `left` (any length): the left and right
    /// outputs are written in place to `left` and `right` (same length)
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let len = left.len().min(right.len());
        let (left, right) = (&mut left[..len], &mut right[..len]);
        no_io(|io| {
            for (k, (l, r)) in left
                .chunks_mut(self.max_block)
                .zip(right.chunks_mut(self.max_block))
                .enumerate()
            {
                io.part(k * self.max_block, l.len(), 1.0, 1.0);
                self.process_io(l, r, io);
            }
        })
    }

    /// Process one part of a period (at most `max_block` samples, at the
    /// offset set in `io`), with the inputs and sends of `io`
    pub fn process_io(&mut self, l: &mut [f32], r: &mut [f32], io: &mut ChainIo) {
        let len = l.len().min(r.len());
        let (l, r) = (&mut l[..len], &mut r[..len]);
        if len > self.max_block {
            // Longer than the chain's buffers: in parts that fit them
            let (offset, gain) = (io.offset, io.gain);
            for (k, (l, r)) in l
                .chunks_mut(self.max_block)
                .zip(r.chunks_mut(self.max_block))
                .enumerate()
            {
                let start = k * self.max_block;
                io.offset = offset + start;
                io.gain = gain + io.gain_step * start as f32;
                self.process_part(l, r, io);
            }
            (io.offset, io.gain) = (offset, gain);
            return;
        }
        self.process_part(l, r, io);
    }

    /// `process_io` on at most `max_block` samples, `l` and `r` as long
    fn process_part(&mut self, l: &mut [f32], r: &mut [f32], io: &mut ChainIo) {
        io.latency = 0;
        io.send_mark = None;
        let stages = self.stages(l.len());
        let crew = (stages > 1).then(|| dsp_pool::crew(stages - 1));
        match crew {
            Some(crew) if !crew.is_empty() => {
                PEAK_CORES.fetch_max(crew.len() + 1, Ordering::Relaxed);
                self.process_wave(l, r, io, crew)
            }
            _ => {
                for ((node, cost), spent) in self
                    .nodes
                    .iter_mut()
                    .zip(&mut self.costs)
                    .zip(&mut self.spent)
                {
                    let start = Instant::now();
                    node.process(l, r, io);
                    *spent = start.elapsed().as_secs_f32();
                    *cost += (*spent - *cost) * COST_WEIGHT;
                    *spent = 0.0;
                }
            }
        }
        if !self.stereo_out {
            r.copy_from_slice(l);
        }
    }

    /// Frames the output is late by (the blocks' latency, with the
    /// compensation of the splits), as of the last period (real-time safe)
    pub fn latency(&self) -> usize {
        nodes_latency(&self.nodes)
    }

    /// Frames the main mix and each send bus are late by, as of the last
    /// period (real-time safe)
    pub fn effects_latency(&self) -> EffectsLatency {
        let mut sends = [None; MAX_SENDS];
        send_latencies(&self.nodes, &mut sends);
        EffectsLatency {
            chain: self.latency(),
            sends,
        }
    }

    /// The chain feeds a send bus: it must run on the audio thread
    pub fn has_send(&self) -> bool {
        self.has_send
    }

    /// True if a delay or reverb with its trails on is playing: left
    /// behind by a preset change, the chain would have a tail to spill
    /// over
    pub fn can_spill(&self) -> bool {
        any_instance(&self.nodes, &PluginInstance::holds_tail)
    }

    /// Left behind by a preset change, its input faded out: every delay
    /// and reverb is bypassed, so it rings out with its trails (or stops
    /// without them), the blocks after them keep shaping the tails, and
    /// the blocks before them, which only get silence, stop (audio thread)
    pub fn spill(&mut self) {
        spill_nodes(&mut self.nodes, false);
    }

    /// True once every delay and reverb is bypassed and silent: what the
    /// chain spilled over is over
    pub fn tails_over(&self) -> bool {
        !any_instance(&self.nodes, &|i| i.rings_out() && !i.tail_over())
    }

    /// Cores to run a period of `len` samples on: one more for each
    /// `set_stage_load` share of the period the chain takes, as many as there are
    /// workers and nodes
    fn stages(&self, len: usize) -> usize {
        let workers = dsp_pool::workers();
        if workers == 0 || self.has_send || len < 2 * WAVE_MIN || self.nodes.len() < 2 {
            return 1;
        }
        let load = self.costs.iter().sum::<f32>() * self.sample_rate / len as f32;
        let share = f32::from_bits(STAGE_LOAD.load(Ordering::Relaxed)).max(1e-3);
        ((load / share).ceil() as usize).clamp(1, (workers + 1).min(self.nodes.len()))
    }

    /// Run the nodes as a pipeline over the cores of `crew` and this one:
    /// stage k runs its share of the nodes on each sub-block of the period
    /// once stage k - 1 is done with it, so the stages work at the same
    /// time on successive sub-blocks, and the period ends with no added
    /// latency
    fn process_wave(
        &mut self,
        l: &mut [f32],
        r: &mut [f32],
        io: &mut ChainIo,
        crew: dsp_pool::Crew,
    ) {
        let len = l.len();
        let stages = crew.len() + 1;
        let part = (len / WAVE_PARTS).max(WAVE_MIN);
        let bounds = partition(&self.costs, stages);
        let wave = Wave::new(
            &mut self.nodes,
            &mut self.spent,
            &bounds[..=stages.min(bounds.len() - 1)],
            (l, r),
            part,
            (io.inputs, io.offset, io.start),
        );
        crew.run(&|k| wave.stage(k));

        for (cost, spent) in self.costs.iter_mut().zip(&mut self.spent) {
            *cost += (*spent - *cost) * COST_WEIGHT;
            *spent = 0.0;
        }
    }

    /// True if the two outputs can differ
    pub fn is_stereo(&self) -> bool {
        self.stereo_out
    }

    /// Apply a live change; returns false if no node has that instance_id
    pub fn apply(&mut self, command: &ChainCommand) -> bool {
        match *command {
            ChainCommand::SetTempo { bpm } => {
                self.bpm = bpm;
                true
            }
            ChainCommand::Transport(_) => true,
            _ => apply_to(&mut self.nodes, command),
        }
    }

    /// Tempo of its preset, with the tempo changes applied since (0: none)
    pub fn bpm(&self) -> f32 {
        self.bpm
    }

    /// Hand a MIDI message to every plugin with a MIDI input
    pub fn send_midi(&mut self, message: RawMidi) {
        for_each_instance(&mut self.nodes, &mut |i| i.send_midi(message));
    }

    /// Number of instantiated plugins
    pub fn len(&self) -> usize {
        self.plugin_count
    }

    pub fn is_empty(&self) -> bool {
        self.plugin_count == 0
    }
}
