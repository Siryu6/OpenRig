//! Glitch-free chain switching.
//!
//! The UI sends a `ChainSpec` whenever the chain structure changes (preset
//! load, plugin added, split inserted…). A background thread instantiates the
//! plugins and hands the finished chain to the audio thread, which crossfades
//! from the old chain to the new one. Old chains are sent back to the
//! background thread to be dropped, so the audio thread never frees memory or
//! calls plugin cleanup code.
//!
//! Live changes (parameters, bypass, split controls) are `ChainCommand`s
//! applied directly on the audio thread. Each carries the generation of the
//! latest spec sent before it; commands newer than a chain being built are
//! replayed on it when it arrives, so no change is lost during a rebuild.
//!
//! On a switch, the delays and reverbs of the old chain can spill over:
//! its input fades out instead of its output, then it keeps running on
//! silence, with only those blocks and the ones after them, until their
//! tails die out (see `Spill`). At most two chains spill at once: the
//! latest, and the one before fading out quickly.
//!
//! A chain that panics (a plugin or a model gone wrong) is dropped by the
//! audio thread, which plays the dry signal and asks the builder for the
//! same chain again; a chain that keeps failing stays out and the user is
//! told. The audio never stops.

use anyhow::Result;
use crossbeam_channel::{bounded, select, unbounded, Receiver, Sender, TrySendError};
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, error, info, warn};

use super::dsp_pool;
use super::latency::EffectsLatency;
use super::transport::{Position, Transport};
use crate::midi::RawMidi;
use crate::plugins::chain::{ChainCommand, ChainIo, ChainSpec, EffectChain};
use crate::plugins::instance::TAIL_LIMIT_SECONDS;
use crate::plugins::response::{self, Probe};
use crate::plugins::Lv2Host;

/// Number of recent commands kept for replay
const COMMAND_LOG_CAPACITY: usize = 1024;
/// MIDI messages waiting for the audio thread (an audio period at most)
const MIDI_CAPACITY: usize = 256;
/// Rebuilds of a chain that panicked, at most, within `REBUILD_WINDOW`
const MAX_REBUILDS: usize = 3;
const REBUILD_WINDOW: Duration = Duration::from_secs(60);
/// Fade of a chain that stops spilling over
const SPILL_FADE_SECONDS: f32 = 0.01;

/// Crossfade state tracking
#[derive(Debug, Clone, Copy, PartialEq)]
enum CrossfadeState {
    Idle,
    Active {
        current_sample: usize,
        duration_samples: usize,
    },
}

impl CrossfadeState {
    fn new() -> Self {
        Self::Idle
    }

    fn is_active(&self) -> bool {
        matches!(self, CrossfadeState::Active { .. })
    }

    fn start(&mut self, duration_samples: usize) {
        *self = CrossfadeState::Active {
            current_sample: 0,
            duration_samples: duration_samples.max(1),
        };
    }

    /// Advance by `samples`; returns true once the crossfade is complete
    fn advance(&mut self, samples: usize) -> bool {
        match self {
            CrossfadeState::Active {
                current_sample,
                duration_samples,
            } => {
                *current_sample += samples;
                if *current_sample >= *duration_samples {
                    *self = CrossfadeState::Idle;
                    true
                } else {
                    false
                }
            }
            CrossfadeState::Idle => true,
        }
    }

    fn progress(&self) -> f32 {
        self.progress_after(0)
    }

    /// Progress `ahead` samples from now, up to 1
    fn progress_after(&self, ahead: usize) -> f32 {
        match self {
            CrossfadeState::Active {
                current_sample,
                duration_samples,
            } => ((current_sample + ahead) as f32 / (*duration_samples as f32).max(1.0)).min(1.0),
            CrossfadeState::Idle => 1.0,
        }
    }
}

/// A chain built by the background thread, tagged with its spec generation
pub struct BuiltChain {
    generation: u64,
    chain: EffectChain,
}

/// Fixed-capacity ring of recent commands (allocation-free once created)
struct CommandLog {
    entries: Vec<(u64, ChainCommand)>,
    next: usize,
}

impl CommandLog {
    fn new() -> Self {
        Self {
            entries: Vec::with_capacity(COMMAND_LOG_CAPACITY),
            next: 0,
        }
    }

    fn push(&mut self, generation: u64, command: ChainCommand) {
        if self.entries.len() < COMMAND_LOG_CAPACITY {
            self.entries.push((generation, command));
        } else {
            self.entries[self.next] = (generation, command);
        }
        self.next = (self.next + 1) % COMMAND_LOG_CAPACITY;
    }

    /// Commands with generation >= `generation`, oldest first
    fn since(&self, generation: u64) -> impl Iterator<Item = &ChainCommand> {
        let (newer, older) = if self.entries.len() < COMMAND_LOG_CAPACITY {
            (&self.entries[..], &self.entries[..0])
        } else {
            (&self.entries[self.next..], &self.entries[..self.next])
        };
        newer
            .iter()
            .chain(older)
            .filter(move |(g, _)| *g >= generation)
            .map(|(_, c)| c)
    }
}

/// Handles to talk to the chain switcher from outside the audio thread
#[derive(Clone)]
pub struct ChainControl {
    pub spec_tx: Sender<ChainSpec>,
    pub command_tx: Sender<(u64, ChainCommand)>,
    /// MIDI for plugins; not logged, so a stream of controller values never
    /// pushes commands out of the replay log
    pub midi_tx: Sender<RawMidi>,
    /// Plugin load errors reported by the background builder
    pub error_rx: Receiver<String>,
    /// Responses to measure on the builder thread (see plugins::response)
    pub probe_tx: Sender<Probe>,
    /// The tails of a chain left behind by a switch ring out (spillover)
    pub spillover: Arc<AtomicBool>,
}

/// A chain left behind by a switch, ringing out on silence
struct Spill {
    chain: EffectChain,
    /// Frames it has spilled over for
    frames: usize,
    /// Its level, ramped towards `target` (0: fading out, then dropped)
    /// by `step` per frame
    gain: f32,
    target: f32,
    step: f32,
    /// Frames after which it fades out
    limit: usize,
}

/// Double-buffered chain switcher with crossfading (owned by the audio thread)
pub struct ChainSwitcher {
    active: EffectChain,
    next: Option<EffectChain>,
    /// Chain that arrived during a crossfade: it waits for the crossfade to
    /// finish, so the chain fading in is never cut off
    pending: Option<EffectChain>,
    crossfade_state: CrossfadeState,
    crossfade_duration_samples: usize,
    max_block: usize,
    /// Output of the next chain during the crossfade (left, right)
    next_out: [Box<[f32]>; 2],
    ready_rx: Receiver<BuiltChain>,
    command_rx: Receiver<(u64, ChainCommand)>,
    midi_rx: Receiver<RawMidi>,
    garbage_tx: Sender<EffectChain>,
    /// Asks the builder for the latest chain again, after a panic
    rebuild_tx: Sender<()>,
    log: CommandLog,
    /// The musical clock: it keeps running across chain switches
    transport: Transport,
    /// Where the clock was at the start of the last period processed
    period_start: Position,
    /// The switch in progress lets the old chain spill over: its input
    /// fades out, not its output
    spills: bool,
    /// The chain spilling over, and the one before it fading out
    spill: Option<Spill>,
    leaving: Option<Spill>,
    /// Output of a spilling chain (left, right)
    spill_out: [Box<[f32]>; 2],
    spill_limit: usize,
    spill_step: f32,
    spillover: Arc<AtomicBool>,
}

impl ChainSwitcher {
    /// Create the switcher and its background builder thread
    pub fn new(
        host: Arc<Lv2Host>,
        sample_rate: f32,
        max_block: usize,
        crossfade_duration_ms: f32,
    ) -> Result<(Self, ChainControl)> {
        let max_block = max_block.max(1);
        let (spec_tx, spec_rx) = unbounded::<ChainSpec>();
        let (ready_tx, ready_rx) = bounded::<BuiltChain>(4);
        let (garbage_tx, garbage_rx) = bounded::<EffectChain>(16);
        let (command_tx, command_rx) = bounded(COMMAND_LOG_CAPACITY);
        let (midi_tx, midi_rx) = bounded(MIDI_CAPACITY);
        let (error_tx, error_rx) = unbounded();
        let (rebuild_tx, rebuild_rx) = bounded(1);
        let (probe_tx, probe_rx) = unbounded();
        let spillover = Arc::new(AtomicBool::new(true));

        std::thread::Builder::new()
            .name("chain-builder".to_string())
            .spawn(move || {
                builder_thread(
                    host,
                    Inbox {
                        specs: spec_rx,
                        garbage: garbage_rx,
                        rebuilds: rebuild_rx,
                        probes: probe_rx,
                    },
                    ready_tx,
                    error_tx,
                    sample_rate,
                    max_block,
                )
            })?;

        let transport = Transport::new(sample_rate);
        let switcher = Self {
            active: EffectChain::empty(max_block),
            next: None,
            pending: None,
            crossfade_state: CrossfadeState::new(),
            crossfade_duration_samples: (sample_rate * crossfade_duration_ms / 1000.0) as usize,
            max_block,
            next_out: [
                vec![0.0; max_block].into_boxed_slice(),
                vec![0.0; max_block].into_boxed_slice(),
            ],
            ready_rx,
            command_rx,
            midi_rx,
            garbage_tx,
            rebuild_tx,
            log: CommandLog::new(),
            period_start: transport.position(),
            transport,
            spills: false,
            spill: None,
            leaving: None,
            spill_out: [
                vec![0.0; max_block].into_boxed_slice(),
                vec![0.0; max_block].into_boxed_slice(),
            ],
            spill_limit: (sample_rate * TAIL_LIMIT_SECONDS) as usize,
            spill_step: 1.0 / (sample_rate * SPILL_FADE_SECONDS).max(1.0),
            spillover: spillover.clone(),
        };
        info!(
            sample_rate,
            max_block,
            crossfade_ms = crossfade_duration_ms,
            "Chain switcher ready"
        );
        Ok((
            switcher,
            ChainControl {
                spec_tx,
                command_tx,
                midi_tx,
                error_rx,
                probe_tx,
                spillover,
            },
        ))
    }

    fn discard(&self, chain: EffectChain) {
        discard(&self.garbage_tx, chain);
    }

    /// Apply pending commands and pick up freshly built chains (audio thread)
    fn poll(&mut self) {
        while let Ok((generation, command)) = self.command_rx.try_recv() {
            match command {
                ChainCommand::SetTempo { bpm } => self.transport.set_bpm(bpm),
                ChainCommand::Transport(event) => self.transport.event(event),
                _ => {}
            }
            self.log.push(generation, command);
            self.active.apply(&command);
            for chain in self.next.iter_mut().chain(self.pending.iter_mut()) {
                chain.apply(&command);
            }
        }
        while let Ok(message) = self.midi_rx.try_recv() {
            self.active.send_midi(message);
            for chain in self.next.iter_mut().chain(self.pending.iter_mut()) {
                chain.send_midi(message);
            }
        }

        while let Ok(built) = self.ready_rx.try_recv() {
            self.arrive(built);
        }
    }

    /// A chain the builder finished: brought up to date with the commands
    /// sent since its spec, it fades in now, or after the switch in
    /// progress (audio thread)
    fn arrive(
        &mut self,
        BuiltChain {
            generation,
            mut chain,
        }: BuiltChain,
    ) {
        for command in self.log.since(generation) {
            chain.apply(command);
        }
        // Its preset's tempo, with the changes since: the clock goes on
        // from where it is
        self.transport.set_bpm(chain.bpm());
        if self.next.is_some() {
            if let Some(previous) = self.pending.replace(chain) {
                self.discard(previous);
            }
        } else {
            self.next = Some(chain);
            self.start_switch();
        }
    }

    /// Start the crossfade to `next`; the chain playing now spills over if
    /// spillover is on and it has a tail to play
    fn start_switch(&mut self) {
        self.spills = self.spillover.load(Ordering::Relaxed) && self.active.can_spill();
        self.crossfade_state.start(self.crossfade_duration_samples);
    }

    /// `chain`, its switch over, spills over; the one spilling before
    /// fades out, and one still fading goes at once
    fn start_spill(&mut self, mut chain: EffectChain) {
        chain.spill();
        if let Some(mut previous) = self.spill.take() {
            previous.target = 0.0;
            if let Some(gone) = self.leaving.replace(previous) {
                self.discard(gone.chain);
            }
        }
        self.spill = Some(Spill {
            chain,
            frames: 0,
            gain: 1.0,
            target: 1.0,
            step: self.spill_step,
            limit: self.spill_limit,
        });
    }

    /// Where the musical clock was at the start of the last period
    /// processed, the tempo and taps sent before it applied
    pub fn period_start(&self) -> Position {
        self.period_start
    }

    /// `process_io` without inputs or sends
    #[cfg(test)]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) -> bool {
        crate::plugins::chain::no_io(|io| self.process_io(left, right, io))
    }

    /// Process the mono input in `left` into the `left` and `right`
    /// outputs, in place (audio thread), with the inputs of the interface
    /// for the returns and the send buses for the sends. Returns true if two
    /// chains ran (a crossfade to a new chain): a one-off load, not the
    /// chain's own.
    pub fn process_io(&mut self, left: &mut [f32], right: &mut [f32], io: &mut ChainIo) -> bool {
        self.poll();
        self.period_start = self.transport.position();
        io.set_start(Some(self.period_start));
        self.transport.advance(left.len());
        let max_block = self.max_block;
        let mut switching = false;
        // The panic itself is logged by the hook set in `main`
        let ran = catch_unwind(AssertUnwindSafe(|| {
            for (k, (l, r)) in left
                .chunks_mut(max_block)
                .zip(right.chunks_mut(max_block))
                .enumerate()
            {
                let offset = k * max_block;
                if self.crossfade_state.is_active() && self.next.is_some() {
                    self.process_crossfade(l, r, io, offset);
                    switching = true;
                } else {
                    io.part(offset, l.len(), 1.0, 1.0);
                    self.active.process_io(l, r, io);
                }
                self.process_spills(l, r, io, offset);
            }
        }));
        if ran.is_err() {
            left.fill(0.0);
            right.fill(0.0);
            self.drop_chains();
        }
        switching
    }

    /// After a panic: the chains may be half-way through anything, so they
    /// go (off this thread), the dry signal plays, and the latest chain is
    /// built again
    fn drop_chains(&mut self) {
        let chains = [
            Some(std::mem::replace(
                &mut self.active,
                EffectChain::empty(self.max_block),
            )),
            self.next.take(),
            self.pending.take(),
            self.spill.take().map(|s| s.chain),
            self.leaving.take().map(|s| s.chain),
        ];
        for chain in chains.into_iter().flatten() {
            self.discard(chain);
        }
        self.crossfade_state = CrossfadeState::new();
        self.spills = false;
        // Full: a rebuild is already asked for
        let _ = self.rebuild_tx.try_send(());
    }

    fn process_crossfade(&mut self, l: &mut [f32], r: &mut [f32], io: &mut ChainIo, offset: usize) {
        let n = l.len();
        let [next_l, next_r] = &mut self.next_out;
        let (next_l, next_r) = (&mut next_l[..n], &mut next_r[..n]);
        next_l.copy_from_slice(l);
        // The sends of each chain follow its share of the crossfade
        let angle =
            |ahead| self.crossfade_state.progress_after(ahead) * std::f32::consts::FRAC_PI_2;
        let (from, to) = (angle(0), angle(n));
        if self.spills {
            // The old chain fades out at its input: what it holds goes on
            for (i, sample) in l.iter_mut().enumerate() {
                *sample *= angle(i).cos();
            }
            io.part(offset, n, 1.0, 1.0);
        } else {
            io.part(offset, n, from.cos(), to.cos());
        }
        let active = &mut self.active;
        match &mut self.next {
            // Both chains at once on two cores, when one of them adds to no
            // send bus (only the audio thread does)
            Some(next) if !next.has_send() => {
                let mut next_io = io.without_sends();
                next_io.part(offset, n, from.sin(), to.sin());
                dsp_pool::join(
                    || active.process_io(l, r, io),
                    || next.process_io(next_l, next_r, &mut next_io),
                );
            }
            Some(next) if !active.has_send() => {
                let mut active_io = io.without_sends();
                io.part(offset, n, from.sin(), to.sin());
                dsp_pool::join(
                    || next.process_io(next_l, next_r, io),
                    || active.process_io(l, r, &mut active_io),
                );
            }
            Some(next) => {
                active.process_io(l, r, io);
                io.part(offset, n, from.sin(), to.sin());
                next.process_io(next_l, next_r, io);
            }
            None => active.process_io(l, r, io),
        }

        // Equal-power crossfade, per sample; spilling over, the old chain
        // already faded at its input and plays on in full
        for i in 0..n {
            let p = self.crossfade_state.progress() * std::f32::consts::FRAC_PI_2;
            let old = if self.spills { 1.0 } else { p.cos() };
            l[i] = l[i] * old + next_l[i] * p.sin();
            r[i] = r[i] * old + next_r[i] * p.sin();
            if self.crossfade_state.advance(1) {
                // Remaining samples come from the new chain (and what the
                // old one holds)
                if self.spills {
                    for j in i + 1..n {
                        l[j] += next_l[j];
                        r[j] += next_r[j];
                    }
                } else {
                    l[i + 1..n].copy_from_slice(&next_l[i + 1..n]);
                    r[i + 1..n].copy_from_slice(&next_r[i + 1..n]);
                }
                break;
            }
        }

        if !self.crossfade_state.is_active() {
            if let Some(next) = self.next.take() {
                let old = std::mem::replace(&mut self.active, next);
                if self.spills {
                    self.start_spill(old);
                } else {
                    self.discard(old);
                }
            }
            self.spills = false;
            if let Some(pending) = self.pending.take() {
                self.next = Some(pending);
                self.start_switch();
            }
        }
    }

    /// Add what the chains left behind put out, on silence, to `l` and `r`;
    /// drop those whose tails are over (audio thread)
    fn process_spills(&mut self, l: &mut [f32], r: &mut [f32], io: &mut ChainIo, offset: usize) {
        for slot in [&mut self.leaving, &mut self.spill] {
            let Some(spill) = slot else { continue };
            if spill.run(l, r, io, offset, &mut self.spill_out) {
                if let Some(over) = slot.take() {
                    discard(&self.garbage_tx, over.chain);
                }
            }
        }
    }

    /// Chain heard once the switch in progress, if any, is over
    fn heard(&self) -> &EffectChain {
        self.next.as_ref().unwrap_or(&self.active)
    }

    /// Frames the main mix and the send buses are late by (real-time safe)
    pub fn latency(&self) -> EffectsLatency {
        self.heard().effects_latency()
    }

    #[cfg(test)]
    pub fn is_crossfading(&self) -> bool {
        self.crossfade_state.is_active()
    }
}

/// Send `chain` to the builder thread to be dropped (audio thread)
fn discard(garbage_tx: &Sender<EffectChain>, chain: EffectChain) {
    if let Err(TrySendError::Full(chain)) | Err(TrySendError::Disconnected(chain)) =
        garbage_tx.try_send(chain)
    {
        // Should not happen. Dropping would free plugins and join the IR
        // thread on the audio thread: leak it instead
        warn_once_leaked();
        std::mem::forget(chain);
    }
}

impl Spill {
    /// Run on silence and add the result to `l` and `r`, at its level;
    /// returns true once it is over: faded out after its tails are over,
    /// past its limit, or when a newer chain spills over
    fn run(
        &mut self,
        l: &mut [f32],
        r: &mut [f32],
        io: &mut ChainIo,
        offset: usize,
        out: &mut [Box<[f32]>; 2],
    ) -> bool {
        let (n, step) = (l.len(), self.step);
        if self.frames > self.limit || self.chain.tails_over() {
            self.target = 0.0;
        }
        let [out_l, out_r] = out;
        let (out_l, out_r) = (&mut out_l[..n], &mut out_r[..n]);
        out_l.fill(0.0);
        out_r.fill(0.0);
        let end = if self.target < self.gain {
            (self.gain - step * n as f32).max(self.target)
        } else {
            self.target
        };
        let mut io = io.without_inputs();
        io.part(offset, n, self.gain, end);
        self.chain.process_io(out_l, out_r, &mut io);
        for ((l, r), (a, b)) in l
            .iter_mut()
            .zip(r.iter_mut())
            .zip(out_l.iter().zip(out_r.iter()))
        {
            if self.gain > self.target {
                self.gain = (self.gain - step).max(self.target);
            }
            *l += a * self.gain;
            *r += b * self.gain;
        }
        self.frames += n;
        self.gain <= 0.0
    }
}

/// What the builder thread receives
struct Inbox {
    /// Chains to build, from the UI
    specs: Receiver<ChainSpec>,
    /// Old chains to drop, from the audio thread
    garbage: Receiver<EffectChain>,
    /// The latest chain again, from the audio thread after a panic
    rebuilds: Receiver<()>,
    /// Responses to measure, from the UI: here, as plugins are made and
    /// freed on this thread only
    probes: Receiver<Probe>,
}

fn builder_thread(
    host: Arc<Lv2Host>,
    inbox: Inbox,
    ready_tx: Sender<BuiltChain>,
    error_tx: Sender<String>,
    sample_rate: f32,
    max_block: usize,
) {
    debug!("Chain builder thread started");
    let report = |message: &str| {
        // The UI is gone only when the app quits
        let _ = error_tx.send(message.to_string());
    };
    let build = |spec: &ChainSpec| match catch_unwind(AssertUnwindSafe(|| {
        EffectChain::build(spec, &host, sample_rate, max_block)
    })) {
        Ok((chain, errors)) => {
            for error in errors {
                report(&error);
            }
            debug!(
                generation = spec.generation,
                plugins = chain.len(),
                "Chain built"
            );
            Some(chain)
        }
        Err(_) => {
            error!(
                generation = spec.generation,
                "Chain not built: a plugin panicked"
            );
            report("The effect chain could not be built: a plugin failed");
            None
        }
    };
    let mut latest: Option<ChainSpec> = None;
    let mut rebuilds: VecDeque<Instant> = VecDeque::new();
    loop {
        let chain = select! {
            recv(inbox.specs) -> spec => {
                let Ok(mut spec) = spec else { break };
                // Only the latest spec matters
                while let Ok(newer) = inbox.specs.try_recv() {
                    spec = newer;
                }
                let chain = build(&spec).map(|chain| (spec.generation, chain));
                latest = Some(spec);
                chain
            }
            recv(inbox.rebuilds) -> request => {
                if request.is_err() {
                    break;
                }
                let now = Instant::now();
                rebuilds.retain(|at| now.saturating_duration_since(*at) < REBUILD_WINDOW);
                let Some(spec) = latest.as_ref() else { continue };
                if rebuilds.len() >= MAX_REBUILDS {
                    error!(
                        generation = spec.generation,
                        "Effect chain keeps failing: dry signal until the next change"
                    );
                    report("The effect chain keeps failing: playing the dry signal until the next change");
                    continue;
                }
                rebuilds.push_back(now);
                warn!(generation = spec.generation, "Effect chain failed: rebuilding it");
                build(spec).map(|chain| (spec.generation, chain))
            }
            recv(inbox.probes) -> probe => {
                let Ok(mut probe) = probe else { break };
                // Only the latest matters
                while let Ok(newer) = inbox.probes.try_recv() {
                    probe = newer;
                }
                let Probe { uri, values, freqs, levels, done } = probe;
                let measured = catch_unwind(AssertUnwindSafe(|| {
                    response::measure(&host, &uri, &values, &freqs, &levels, sample_rate)
                }));
                match measured {
                    Ok(Ok(measured)) => done(Some(measured)),
                    Ok(Err(e)) => {
                        debug!(error = %e, "Response not measured");
                        done(None);
                    }
                    Err(_) => {
                        warn!(uri, "A plugin panicked while its response was measured");
                        done(None);
                    }
                }
                None
            }
            recv(inbox.garbage) -> chain => {
                let Ok(chain) = chain else { break };
                // Dropped here, off the audio thread; plugin cleanup code
                // that panics loses nothing more
                if catch_unwind(AssertUnwindSafe(|| drop(chain))).is_err() {
                    warn!("A plugin panicked while being freed");
                }
                None
            }
        };
        if let Some((generation, chain)) = chain {
            if ready_tx.send(BuiltChain { generation, chain }).is_err() {
                break;
            }
        }
    }
    debug!("Chain builder thread stopped");
}

/// Logging allocates on the audio thread: only report the first leak
fn warn_once_leaked() {
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        warn!("Chain garbage queue full: an old chain is leaked");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::split_chain::ChainNode;
    use std::time::{Duration, Instant};

    #[test]
    fn test_crossfade_state() {
        let mut state = CrossfadeState::new();
        assert!(!state.is_active());
        assert_eq!(state.progress(), 1.0);

        state.start(100);
        assert!(state.is_active());
        assert_eq!(state.progress(), 0.0);

        state.advance(50);
        assert!((state.progress() - 0.5).abs() < 0.01);

        assert!(state.advance(50));
        assert!(!state.is_active());
    }

    #[test]
    fn test_command_log_wraps() {
        let mut log = CommandLog::new();
        for i in 0..(COMMAND_LOG_CAPACITY + 10) {
            log.push(
                i as u64,
                ChainCommand::SetSplitMix {
                    instance_id: i,
                    ratio: 0.0,
                },
            );
        }
        let replayed: Vec<_> = log.since(COMMAND_LOG_CAPACITY as u64).collect();
        assert_eq!(replayed.len(), 10);
        assert_eq!(
            *replayed[0],
            ChainCommand::SetSplitMix {
                instance_id: COMMAND_LOG_CAPACITY,
                ratio: 0.0
            }
        );
    }

    /// A switcher, sent a chain of one demo reverb (not built yet)
    fn with_reverb() -> (ChainSwitcher, ChainControl) {
        let host = Arc::new(Lv2Host::demo());
        let (switcher, control) = ChainSwitcher::new(host, 48000.0, 128, 5.0).unwrap();
        control
            .spec_tx
            .send(ChainSpec {
                generation: 1,
                nodes: vec![ChainNode::Plugin {
                    instance_id: 0,
                    uri: "urn:pedalboard:demo:reverb".to_string(),
                    enabled: true,
                    num_inputs: 2,
                    num_outputs: 2,
                }],
                ..Default::default()
            })
            .unwrap();
        (switcher, control)
    }

    /// A Space block holding a tail: an echo 1000 frames late, then a quiet
    /// hum that lasts a second
    fn space_file() -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("pedalboard-spill-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("space.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..48_000 {
            let s = match i {
                1000 => 0.5,
                i if i > 1000 => 0.01,
                _ => 0.0,
            };
            writer.write_sample(s).unwrap();
        }
        writer.finalize().unwrap();
        (dir, path)
    }

    /// A chain of `blocks` Space blocks playing `file`, the first one with
    /// its trails set to `trails` if given
    fn spaces(
        generation: u64,
        blocks: usize,
        file: &std::path::Path,
        trails: Option<bool>,
    ) -> ChainSpec {
        let ids = 0..blocks;
        ChainSpec {
            generation,
            nodes: ids
                .clone()
                .map(|id| ChainNode::Plugin {
                    instance_id: id,
                    uri: crate::plugins::scanner::IR_SPACE_URI.to_string(),
                    enabled: true,
                    num_inputs: 1,
                    num_outputs: 1,
                })
                .collect(),
            files: ids.map(|id| (id, file.to_path_buf())).collect(),
            trails: trails.map(|t| (0, t)).into_iter().collect(),
            ..Default::default()
        }
    }

    /// Plays `input` for `periods` periods of 256 frames; the loudest
    /// sample out of the last one
    fn play(switcher: &mut ChainSwitcher, input: f32, periods: usize) -> f32 {
        let mut loudest = 0.0f32;
        for _ in 0..periods {
            let (mut left, mut right) = (vec![input; 256], vec![0.0; 256]);
            switcher.process(&mut left, &mut right);
            loudest = left.iter().chain(&right).fold(0.0, |m, s| m.max(s.abs()));
        }
        loudest
    }

    /// Waits for the builder's next chain, hands it over as `poll` would,
    /// and plays silence through the crossfade, which leaves a chain of
    /// `len` blocks playing. The audio stands still while the chain is
    /// built: how long that takes never changes what the tests hear.
    fn switch_to(switcher: &mut ChainSwitcher, len: usize) {
        let built = switcher
            .ready_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("chain never built");
        switcher.arrive(built);
        while switcher.is_crossfading() {
            play(switcher, 0.0, 1);
        }
        assert_eq!(switcher.active.len(), len);
    }

    /// A switcher playing a Space block (trails as given) fed a note, then
    /// switched to a chain of `next` Space blocks
    fn ringing_then(
        trails: Option<bool>,
        spillover: bool,
        next: usize,
    ) -> (ChainSwitcher, ChainControl, std::path::PathBuf) {
        let host = Arc::new(Lv2Host::demo());
        let (mut switcher, control) = ChainSwitcher::new(host, 48000.0, 128, 5.0).unwrap();
        control.spillover.store(spillover, Ordering::Relaxed);
        let (dir, file) = space_file();
        control.spec_tx.send(spaces(1, 1, &file, trails)).unwrap();
        switch_to(&mut switcher, 1);
        play(&mut switcher, 0.5, 4);
        control.spec_tx.send(spaces(2, next, &file, None)).unwrap();
        switch_to(&mut switcher, next);
        (switcher, control, dir)
    }

    #[test]
    fn the_last_preset_rings_out_then_stops() {
        let (mut switcher, _control, dir) = ringing_then(None, true, 2);
        // The new chain gets silence: what plays is the old tail
        assert!(switcher.spill.is_some());
        assert!(play(&mut switcher, 0.0, 20) > 1e-4, "the tail rings on");
        // The hum lasts a second, then 0.5 s of silence: over
        play(&mut switcher, 0.0, 48000 * 2 / 256);
        assert!(switcher.spill.is_none(), "dropped once its tail is over");
        assert!(play(&mut switcher, 0.0, 2) < 1e-6);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn no_spillover_without_trails_or_when_turned_off() {
        for (trails, spillover) in [(Some(false), true), (None, false)] {
            let (mut switcher, _control, dir) = ringing_then(trails, spillover, 2);
            assert!(switcher.spill.is_none());
            assert!(play(&mut switcher, 0.0, 20) < 1e-6, "cut at the switch");
            std::fs::remove_dir_all(dir).ok();
        }
    }

    #[test]
    fn a_new_switch_while_spilling_fades_the_older_one_out() {
        let (mut switcher, control, dir) = ringing_then(None, true, 2);
        play(&mut switcher, 0.5, 4);
        // Third preset: the second spills over, the first fades out
        let file = dir.join("space.wav");
        control.spec_tx.send(spaces(3, 3, &file, None)).unwrap();
        switch_to(&mut switcher, 3);
        assert_eq!(switcher.spill.as_ref().map(|s| s.chain.len()), Some(2));
        assert!(switcher.leaving.is_some());
        play(&mut switcher, 0.0, 4);
        assert!(switcher.leaving.is_none(), "faded out in 10 ms");
        assert!(switcher.spill.is_some());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_spill_that_never_ends_fades_after_the_limit() {
        let (mut switcher, _control, dir) = ringing_then(None, true, 2);
        if let Some(spill) = &mut switcher.spill {
            spill.limit = 4096;
        }
        play(&mut switcher, 0.0, 10);
        assert!(switcher.spill.is_some());
        play(&mut switcher, 0.0, 20);
        assert!(switcher.spill.is_none());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn switches_to_a_new_chain() {
        let (mut switcher, _control) = with_reverb();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut switched = false;
        while switcher.active.is_empty() {
            assert!(Instant::now() < deadline, "chain never arrived");
            let (mut left, mut right) = (vec![0.5; 256], vec![0.0; 256]);
            switched |= switcher.process(&mut left, &mut right);
            assert!(left.iter().chain(&right).all(|s| s.abs() <= 0.5 * 1.42));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(switcher.active.len(), 1);
        assert!(!switcher.is_crossfading());
        // The crossfade is reported, then plain cycles again
        assert!(switched);
        let (mut left, mut right) = (vec![0.5; 256], vec![0.0; 256]);
        assert!(!switcher.process(&mut left, &mut right));
    }

    #[test]
    fn a_chain_that_panicked_is_built_again_a_few_times() {
        let (mut switcher, control) = with_reverb();
        switch_to(&mut switcher, 1);
        for _ in 0..MAX_REBUILDS {
            // What the audio thread does after a panic
            switcher.drop_chains();
            assert!(switcher.active.is_empty());
            switch_to(&mut switcher, 1);
        }
        // Once more within the window: it stays out, and the user is told
        switcher.drop_chains();
        let message = control
            .error_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("failure never reported");
        assert!(message.contains("keeps failing"));
        assert!(switcher.active.is_empty());
    }

    #[test]
    fn the_clock_runs_across_periods_and_follows_tempo_and_taps() {
        use crate::audio::transport::TransportEvent;
        let host = Arc::new(Lv2Host::demo());
        let (mut switcher, control) = ChainSwitcher::new(host, 48000.0, 128, 5.0).unwrap();
        let mut start = || {
            let (mut left, mut right) = (vec![0.0; 6000], vec![0.0; 6000]);
            let mut seen = None;
            crate::plugins::chain::no_io(|io| {
                switcher.process_io(&mut left, &mut right, io);
                seen = io.start();
            });
            seen.unwrap()
        };
        // 6000 frames at 120 are a quarter of a beat
        assert_eq!(start().beat, 0.0);
        let p = start();
        assert_eq!(p.frame, 6000);
        assert!((p.bar_beat() - 0.25).abs() < 1e-6);
        // A tempo change applies from the next period on, from where it is
        let send = |command| control.command_tx.send((2, command)).unwrap();
        send(ChainCommand::SetTempo { bpm: 60.0 });
        assert!((start().beat - 0.5).abs() < 1e-9);
        assert!((start().beat - 0.625).abs() < 1e-9);
        // A tap lands on the nearest beat, MIDI Start on the first one
        send(ChainCommand::Transport(TransportEvent::Beat));
        assert!((start().beat - 1.0).abs() < 1e-9);
        send(ChainCommand::Transport(TransportEvent::Start));
        let p = start();
        assert_eq!((p.bar(), p.bar_beat()), (0, 0.0));
        assert_eq!(p.frame, 5 * 6000);
    }
}
