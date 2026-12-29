//! Looper: record a loop, play it back and overdub layers on top.
//!
//! Loops are recorded in stereo. `process` runs on the audio thread and
//! never allocates. The control methods run on the UI thread through
//! [`Looper::control`], which allocates and frees the layers outside the
//! lock the audio thread shares. The first recording gets the whole buffer
//! (3 minutes, 69 MB at 48 kHz), and one more is kept ready for the next
//! recording; overdubs get the length of the loop only.
//!
//! With the tempo of the preset and a bar length, the looper can click the
//! beats (a metronome), count one bar in before recording (or overdubbing
//! from a stop), and round the first recording to whole bars
//! (see [`LooperSettings`]). The bar grid starts where the recording starts;
//! its tempo is fixed for the loop when recording starts. A fixed length
//! (1, 2, 4 or 8 bars) ends the first recording by itself on the last bar
//! line, sample-accurately, and the loop plays on at once.
//!
//! The loop can be multiplied (repeated n times: each layer keeps its own
//! length and repeats, so this is instant), played at half speed (an octave
//! down, like the half speed of hardware loopers), and keeps a small peak
//! overview of itself for the waveform display, updated as it plays.
//!
//! Undo takes the last overdub off and keeps it: Redo puts it back, until
//! a new overdub, recording or clear. With First note set, Record arms the
//! looper: the recording starts on the first note played (the input above
//! [`FIRST_NOTE_LEVEL`]), with the few milliseconds before it kept so the
//! attack is not cut.
//!
//! There are [`TRACKS`] loops, played together. The first one recorded
//! sets the base: every other loop lasts a whole number of it, and starts
//! on its start. A track started while others play waits for the start
//! of the base (cued); one recorded over them starts at once, or on the
//! next bar line when quantizing, and is rounded up to whole bases. The
//! keys act on the selected track; mutes and stops fade in 10 ms.

use std::sync::{Arc, Mutex};

pub use super::looper_monitor::LooperMonitor;
use crate::sync::MutexExt;

mod controls;
mod snapshot;
#[cfg(test)]
mod tests;
mod timing;

use super::click::Click;
pub use snapshot::{LoopAudio, SnapshotError, TrackAudio};
use timing::longest_length;
pub use timing::{beat_samples, fitting_bars, quantized_length};

/// Loops played together
pub const TRACKS: usize = 4;
/// Maximum loop length, at up to [`MAX_LOOP_RATE`]
pub const MAX_LOOP_SECONDS: f32 = 180.0;
/// Above this sample rate the buffer keeps its size (69 MB of stereo
/// frames), so loops get shorter: 90 s at 96 kHz
const MAX_LOOP_RATE: f32 = 48000.0;
/// Overdubbed layers are recorded slightly lower to leave headroom
const OVERDUB_GAIN: f32 = 0.8;
/// A stop this close after a bar line ends the loop on that bar line instead
/// of adding an almost empty bar: an eighth of a beat, at most this long
const SNAP_MAX_SECONDS: f32 = 0.1;
/// Peak level (about -34 dBFS) of the input that starts an armed recording:
/// above the noise of a guitar chain, below the softest picked note
pub const FIRST_NOTE_LEVEL: f32 = 0.02;
/// Input kept before the first note, so its attack is recorded
const PRE_ROLL_SECONDS: f32 = 0.01;
/// Room for the pre-roll at the highest sample rates (10 ms at 192 kHz)
const PRE_ROLL_MAX: usize = 2048;
/// Points of the waveform overview of the loop
pub const WAVE_POINTS: usize = 256;
/// Points of the overview of the recording in progress, across the whole
/// buffer (22 ms each at 3 minutes): the loop's overview is made from them
/// when the recording ends
const RECORD_POINTS: usize = 8192;
/// Fades of mutes and stops
const FADE_SECONDS: f32 = 0.01;

pub const MIN_BEATS_PER_BAR: u8 = 2;
pub const MAX_BEATS_PER_BAR: u8 = 12;
/// Fixed loop lengths in bars, after Free (0)
pub const LENGTH_BARS: [u8; 4] = [1, 2, 4, 8];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LooperState {
    Stopped,
    /// Waiting for the first note to start recording (First note)
    Armed,
    /// Clicking one bar before recording or overdubbing
    CountIn,
    Recording,
    Playing,
    Overdubbing,
    /// Waiting for the start of the loops (or the next bar line, to record)
    /// to start with them
    Cued,
}

/// Count-in, bar quantization, click and fixed length, kept with the
/// session
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LooperSettings {
    /// Beats in a bar (4 for 4/4, 6 for 6/8 with the tempo in eighths)
    pub beats_per_bar: u8,
    /// Click one bar before recording, or before overdubbing from a stop;
    /// recording starts on the next downbeat
    pub count_in: bool,
    /// The first recording ends at the end of a bar
    pub quantize: bool,
    /// Click every beat while recording, playing and overdubbing (the
    /// metronome). The first recording then always ends on a bar line, so the
    /// click stays in time with the loop.
    pub click: bool,
    /// Click level, 0.0 to 1.0
    pub click_level: f32,
    /// Bars the first recording lasts: 0 (Free) ends it at the stop, else
    /// one of [`LENGTH_BARS`]: it ends by itself on that bar line and the
    /// loop plays. A length too long for the buffer at the tempo of the
    /// recording is shortened to the longest one that fits, or Free when
    /// none does (see [`fitting_bars`]); the setting itself is kept.
    pub length_bars: u8,
    /// Record arms the looper: the recording starts on the first note
    /// played, with no count-in
    pub first_note: bool,
}

impl Default for LooperSettings {
    fn default() -> Self {
        Self {
            beats_per_bar: 4,
            count_in: false,
            quantize: false,
            click: false,
            click_level: 0.5,
            length_bars: 0,
            first_note: false,
        }
    }
}

impl LooperSettings {
    /// The settings within their ranges
    fn clamped(mut self) -> Self {
        self.beats_per_bar = self
            .beats_per_bar
            .clamp(MIN_BEATS_PER_BAR, MAX_BEATS_PER_BAR);
        self.click_level = if self.click_level.is_finite() {
            self.click_level.clamp(0.0, 1.0)
        } else {
            LooperSettings::default().click_level
        };
        // The longest length not above the one asked for
        self.length_bars = LENGTH_BARS
            .into_iter()
            .rfind(|&bars| bars <= self.length_bars)
            .unwrap_or(0);
        self
    }
}

/// What the UI shows, read in one go: the selected track and the
/// transport, then every track
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LooperStatus {
    pub state: LooperState,
    /// Seconds (while recording: so far)
    pub length: f32,
    pub position: f32,
    pub layers: usize,
    /// Bar (from 1; 0 during the count-in) and beat (from 1), when on the
    /// bar grid
    pub beat: Option<(usize, usize)>,
    pub beats_per_bar: usize,
    /// Bars in the loop, 0 when not whole bars
    pub bars: usize,
    pub ending: bool,
    /// Bars the recording ends at while `ending` (see [`Looper::ending_bars`])
    pub ending_bars: usize,
    pub half_speed: bool,
    /// Undone overdubs that Redo can put back
    pub can_redo: bool,
    /// The loop can be doubled (it fits the buffer twice)
    pub can_double: bool,
    /// Changes whenever the waveform overview does
    pub wave_version: u64,
    /// Of the JACK server, and the loop buffer's length in samples at it
    pub sample_rate: f32,
    pub max_samples: usize,
    /// Beats per bar of the next recording (of the settings)
    pub next_beats_per_bar: u8,
    /// Track the keys act on, from 0; the fields above are of it
    pub selected: usize,
    pub tracks: [TrackStatus; TRACKS],
}

impl LooperStatus {
    /// Longest loop, in seconds
    pub fn max_seconds(&self) -> f32 {
        self.max_samples as f32 / self.sample_rate.max(1.0)
    }

    /// Longest of [`LENGTH_BARS`] the next recording at `bpm` can last
    /// (0: not even one bar fits the buffer)
    pub fn longest_length(&self, bpm: f32) -> u8 {
        longest_length(
            self.sample_rate,
            self.max_samples,
            bpm,
            self.next_beats_per_bar,
        )
    }
}

/// Peaks of `from` regrouped into `to`: each point of `to` is the highest of
/// the points of `from` it covers
fn regroup(from: &[f32], to: &mut [f32]) {
    let (n, m) = (from.len(), to.len());
    for (i, point) in to.iter_mut().enumerate() {
        let start = i * n / m;
        let end = ((i + 1) * n / m).max(start + 1).min(n);
        *point = from
            .get(start..end)
            .map_or(0.0, |s| s.iter().fold(0.0f32, |a, &b| a.max(b)));
    }
}

/// A recording or overdub: interleaved (left, right) frames, as long as the
/// buffer. It repeats every `length` frames: a layer recorded before the
/// loop was multiplied plays once per repeat.
struct Layer {
    frames: Box<[f32]>,
    /// Frames in one pass of the layer (0 while the first one records)
    length: usize,
}

impl Layer {
    /// (left, right) at `position` of the loop
    fn at(&self, position: usize) -> (f32, f32) {
        let position = if position < self.length || self.length == 0 {
            position
        } else {
            position % self.length
        };
        match self.frames.get(2 * position..2 * position + 2) {
            Some(&[left, right]) => (left, right),
            _ => (0.0, 0.0),
        }
    }

    /// Write its repeats out, up to `length` frames, so it can be recorded
    /// on across the whole loop
    fn unfold(&mut self, length: usize) {
        let length = length.min(self.frames.len() / 2);
        if self.length == 0 || self.length >= length {
            return;
        }
        let mut filled = self.length;
        while filled < length {
            let n = (length - filled).min(filled);
            self.frames.copy_within(0..2 * n, 2 * filled);
            filled += n;
        }
        self.length = length;
    }
}

/// One of the [`TRACKS`] loops: its layers, its transport and its overview
struct Track {
    /// Layer 0 is the recording, the others are overdubs
    layers: Vec<Layer>,
    /// Overdubs undone, the last undone last, until Redo puts them back
    /// or a new overdub, recording or clear drops them
    undone: Vec<Layer>,
    state: LooperState,
    /// What a cued track becomes when it starts: Playing, Overdubbing or
    /// Recording
    cue: LooperState,
    /// Loop length in samples (0 = empty)
    length: usize,
    playhead: usize,
    level: f32,
    muted: bool,
    /// Ramped toward 0 while muted or stopping, else toward 1
    gain: f32,
    /// Stopped, but still heard while it fades out
    stopping: bool,
    /// Peaks of the loop (layers summed, before the level), refreshed as it
    /// plays: each point is rewritten on each pass
    wave: [f32; WAVE_POINTS],
    /// Point of `wave` being refreshed, and its peak so far on this pass
    wave_point: usize,
    wave_peak: f32,
}

impl Track {
    fn new(max_layers: usize) -> Self {
        Self {
            layers: Vec::with_capacity(max_layers),
            undone: Vec::with_capacity(max_layers),
            state: LooperState::Stopped,
            cue: LooperState::Playing,
            length: 0,
            playhead: 0,
            level: 1.0,
            muted: false,
            gain: 1.0,
            stopping: false,
            wave: [0.0; WAVE_POINTS],
            wave_point: usize::MAX,
            wave_peak: 0.0,
        }
    }

    /// (left, right) of the layers summed at frame `position`
    fn mix(&self, position: usize) -> (f32, f32) {
        self.layers.iter().fold((0.0, 0.0), |(l, r), layer| {
            let (left, right) = layer.at(position);
            (l + left, r + right)
        })
    }

    /// Heard: playing, overdubbing or fading out
    fn sounding(&self) -> bool {
        matches!(self.state, LooperState::Playing | LooperState::Overdubbing) || self.stopping
    }

    /// Moves with the transport: heard, or recording
    fn running(&self) -> bool {
        self.sounding() || self.state == LooperState::Recording
    }

    /// Waiting to record: armed, counting in or cued to record
    fn to_record(&self) -> bool {
        match self.state {
            LooperState::Armed => true,
            LooperState::CountIn | LooperState::Cued => self.cue == LooperState::Recording,
            _ => false,
        }
    }

    /// Recording, or about to (see [`Track::to_record`])
    fn recording(&self) -> bool {
        self.state == LooperState::Recording || self.to_record()
    }

    /// Writes the input: recording or overdubbing, or about to
    fn writing(&self) -> bool {
        self.recording()
            || self.state == LooperState::Overdubbing
            || (matches!(self.state, LooperState::CountIn | LooperState::Cued)
                && self.cue == LooperState::Overdubbing)
    }

    fn target_gain(&self) -> f32 {
        if self.muted || self.stopping {
            0.0
        } else {
            1.0
        }
    }

    /// Point of the overview at `position` of the loop
    fn wave_point_at(&self, position: usize) -> usize {
        (position * WAVE_POINTS / self.length.max(1)).min(WAVE_POINTS - 1)
    }

    /// Note the loop's peak at the playhead in the overview: a point is
    /// cleared when the playhead enters it, so each pass rewrites it. True
    /// when the overview changed.
    fn note_peak(&mut self, l: f32, r: f32) -> bool {
        let peak = l.abs().max(r.abs());
        let point = self.wave_point_at(self.playhead);
        let mut changed = false;
        if point != self.wave_point {
            if let Some(old) = self.wave.get_mut(self.wave_point) {
                if *old != self.wave_peak {
                    *old = self.wave_peak;
                    changed = true;
                }
            }
            self.wave_point = point;
            self.wave_peak = 0.0;
        }
        self.wave_peak = self.wave_peak.max(peak);
        changed
    }

    /// Samples of the loop (while recording: so far)
    fn shown_length(&self) -> usize {
        match self.state {
            LooperState::Recording => self.playhead,
            _ if self.to_record() => 0,
            _ => self.length,
        }
    }

    /// Where it plays, 0 when stopped
    fn position(&self) -> usize {
        match self.state {
            LooperState::Recording | LooperState::Playing | LooperState::Overdubbing => {
                self.playhead
            }
            _ => 0,
        }
    }
}

/// What the UI shows of each track
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackStatus {
    pub state: LooperState,
    pub muted: bool,
    pub level: f32,
    /// Seconds (while recording: so far)
    pub length: f32,
    pub position: f32,
    pub layers: usize,
}

impl Default for TrackStatus {
    fn default() -> Self {
        Self {
            state: LooperState::Stopped,
            muted: false,
            level: 1.0,
            length: 0.0,
            position: 0.0,
            layers: 0,
        }
    }
}

pub struct Looper {
    sample_rate: f32,
    max_samples: usize,
    tracks: [Track; TRACKS],
    /// The track the transport keys, Undo, Clear and the level act on
    selected: usize,
    max_layers: usize,
    /// Zeroed layer of the whole buffer, ready for the next recording (or
    /// the overdub that ends one)
    spare: Option<Box<[f32]>>,
    /// Zeroed layer of the longest loop's length at least, ready for the
    /// next overdub
    overdub_spare: Option<Box<[f32]>>,
    /// Layers removed, to free outside the lock
    garbage: Vec<Layer>,
    /// Length of the first loop recorded: every other loop lasts a whole
    /// number of it and starts on its start (0: every track is empty)
    base: usize,
    /// Position in the base while the transport runs
    grid: usize,
    /// Between the playheads and their next frame, at half speed
    fraction: f32,
    half_speed: bool,
    settings: LooperSettings,
    /// Tempo of the next first recording
    bpm: f32,
    /// Beat and bar of the loops, in samples, fixed when the first
    /// recording starts
    beat_length: usize,
    bar_length: usize,
    /// Input while armed, the last `pre_roll` frames (ring, interleaved),
    /// and frames written so far
    pre_roll_frames: [f32; 2 * PRE_ROLL_MAX],
    pre_roll: usize,
    armed_frames: usize,
    /// Samples into the count-in, and the state that follows it
    count: usize,
    after_count: LooperState,
    /// Beat of the grid the last click was for (`usize::MAX`: none yet), so
    /// the metronome clicks once at the start of each beat
    click_beat: usize,
    /// Quantized end of the recording, and the state that follows it
    end_at: Option<usize>,
    after_end: LooperState,
    click: Click,
    /// Peaks of the recording in progress, over the whole buffer
    record_wave: [f32; RECORD_POINTS],
    /// Bumped when an overview changes
    wave_version: u64,
    /// Bumped whenever a loop's content changes, but by the frames of an
    /// overdub being played: a recording, a clear, a load, a multiply, a new
    /// overdub, an undo (a save copying the loops checks it)
    loop_id: u64,
    /// Where the UI reads the status, and frames since the overview of a
    /// recording was published there
    monitor: Arc<LooperMonitor>,
    wave_age: usize,
    /// Gain change per frame of the fades of mutes and stops
    fade_step: f32,
}

impl Looper {
    pub fn new(sample_rate: f32) -> Self {
        let max_samples = (sample_rate.min(MAX_LOOP_RATE) * MAX_LOOP_SECONDS) as usize;
        let max_layers = 8;
        let settings = LooperSettings::default();
        let bpm = crate::presets::DEFAULT_BPM;
        let beat_length = beat_samples(sample_rate, bpm);
        Self {
            sample_rate,
            max_samples,
            tracks: std::array::from_fn(|_| Track::new(max_layers)),
            selected: 0,
            max_layers,
            spare: None,
            overdub_spare: None,
            garbage: Vec::with_capacity(TRACKS * max_layers),
            base: 0,
            grid: 0,
            fraction: 0.0,
            half_speed: false,
            settings,
            bpm,
            beat_length,
            bar_length: beat_length * settings.beats_per_bar as usize,
            pre_roll_frames: [0.0; 2 * PRE_ROLL_MAX],
            pre_roll: ((sample_rate * PRE_ROLL_SECONDS) as usize).clamp(1, PRE_ROLL_MAX),
            armed_frames: 0,
            count: 0,
            after_count: LooperState::Recording,
            click_beat: usize::MAX,
            end_at: None,
            after_end: LooperState::Playing,
            click: Click::new(sample_rate),
            record_wave: [0.0; RECORD_POINTS],
            wave_version: 0,
            loop_id: 0,
            monitor: Arc::default(),
            wave_age: 0,
            fade_step: (1.0 / (sample_rate * FADE_SECONDS)).min(1.0),
        }
    }

    /// An empty looper at `sample_rate` with the settings, tempo, selected
    /// track, levels and mutes of this one
    pub fn with_sample_rate(&self, sample_rate: f32) -> Self {
        let mut looper = Self::new(sample_rate);
        looper.settings = self.settings;
        looper.bpm = self.bpm;
        looper.selected = self.selected;
        for (to, from) in looper.tracks.iter_mut().zip(&self.tracks) {
            to.level = from.level;
            to.muted = from.muted;
            to.gain = to.target_gain();
        }
        // A new overview, even if the old one was empty too
        looper.wave_version = self.wave_version + 1;
        // Read by the UI from before
        looper.monitor = self.monitor.clone();
        looper.publish();
        looper
    }

    /// Where the UI reads what the looper shows without taking its lock
    pub fn monitor(&self) -> Arc<LooperMonitor> {
        self.monitor.clone()
    }

    /// Publish the status for the UI, with the overviews when they changed.
    /// The overview of a recording changes at almost every block: it is
    /// published about 25 times a second at most. No allocation.
    pub fn publish(&mut self) {
        let status = self.status();
        let changed = self.monitor.wave_version() != status.wave_version;
        let recording = self
            .tracks
            .iter()
            .any(|t| t.state == LooperState::Recording);
        let due = !recording || self.wave_age as f32 >= self.sample_rate / 25.0;
        if changed && due {
            let mut waves = [[0.0; WAVE_POINTS]; TRACKS];
            let mut lens = [0; TRACKS];
            for (i, (wave, len)) in waves.iter_mut().zip(&mut lens).enumerate() {
                *len = self.fill_waveform(i, wave);
            }
            self.monitor.publish(&status, Some((&waves, &lens)));
            self.wave_age = 0;
        } else {
            self.monitor.publish(&status, None);
        }
    }

    /// Some track moves with the transport, `except` this one
    fn running_except(&self, except: usize) -> bool {
        self.tracks
            .iter()
            .enumerate()
            .any(|(i, t)| i != except && t.running())
    }

    fn running(&self) -> bool {
        self.tracks.iter().any(Track::running)
    }

    /// The track in `state`, if any (one at most records, counts in or is
    /// armed)
    fn track_in(&self, state: LooperState) -> Option<usize> {
        self.tracks.iter().position(|t| t.state == state)
    }

    /// The track writing the input or about to, if any
    fn writer(&self) -> Option<usize> {
        self.tracks.iter().position(Track::writing)
    }

    /// (left, right) of loop `i` at its playhead, between two frames at half
    /// speed, after its level and fade. Notes the peak for the overview,
    /// with `overdub` (what is being added to the loop there) so that an
    /// overdub shows as it is played rather than on the next pass.
    fn loop_frame(&mut self, i: usize, overdub: (f32, f32)) -> (f32, f32) {
        let fraction = self.fraction;
        let track = &mut self.tracks[i];
        let (mut l, mut r) = track.mix(track.playhead);
        if fraction == 0.0 {
            if track.note_peak(l + overdub.0, r + overdub.1) {
                self.wave_version += 1;
            }
        } else {
            let next = if track.playhead + 1 < track.length {
                track.playhead + 1
            } else {
                0
            };
            let (nl, nr) = track.mix(next);
            l += (nl - l) * fraction;
            r += (nr - r) * fraction;
        }
        let gain = track.level * track.gain;
        (l * gain, r * gain)
    }

    /// Move one frame of output on (half a frame at half speed): the fades,
    /// the playheads of the loops heard, and the grid
    fn advance(&mut self) {
        for track in &mut self.tracks {
            let target = track.target_gain();
            if track.gain < target {
                track.gain = (track.gain + self.fade_step).min(target);
            } else if track.gain > target {
                track.gain = (track.gain - self.fade_step).max(target);
            }
            if track.stopping && track.gain == 0.0 {
                track.stopping = false;
                track.playhead = 0;
            }
        }
        if self.half_speed {
            self.fraction += 0.5;
            if self.fraction < 1.0 {
                return;
            }
            self.fraction = 0.0;
        }
        for track in &mut self.tracks {
            if track.sounding() {
                track.playhead += 1;
                if track.playhead >= track.length {
                    track.playhead = 0;
                }
            }
        }
        if self.base > 0 && self.running() {
            self.grid += 1;
            if self.grid >= self.base {
                self.grid = 0;
                // A loop shorter than a beat still clicks on each pass
                self.click_beat = usize::MAX;
            }
        }
    }

    /// The first recording is rounded to whole bars: asked for, or implied
    /// by the metronome (a loop off the bar grid would drift from it). The
    /// others always last a whole number of the first: quantizing, they
    /// also record up to its end.
    fn quantizing(&self) -> bool {
        self.settings.quantize || self.settings.click
    }

    /// Longest recording: the buffer, rounded down to whole bars when
    /// quantizing the first one, to whole loops of the first for the others
    fn record_limit(&self) -> usize {
        if self.base > 0 {
            self.max_samples - self.max_samples % self.base
        } else if self.quantizing() && self.bar_length <= self.max_samples {
            self.max_samples - self.max_samples % self.bar_length
        } else {
            self.max_samples
        }
    }

    /// A stop this many samples after a bar line ends the loop on it
    fn snap_samples(&self) -> usize {
        (self.beat_length / 8).min((self.sample_rate * SNAP_MAX_SECONDS) as usize)
    }

    /// What a later recording starts on when it waits for the grid: a bar
    /// line when the first loop is whole bars, else its start
    fn cue_unit(&self) -> usize {
        if self.base > 0 && self.base.is_multiple_of(self.bar_length) {
            self.bar_length
        } else {
            self.base.max(1)
        }
    }

    fn click(&mut self, accent: bool) {
        self.click.trigger(accent, self.settings.click_level);
    }

    /// State changes due at the next frame: the cued tracks starting, the
    /// clicks of the count-in and its end, the recording at its end, the
    /// metronome
    fn on_frame(&mut self) {
        if !self.running() {
            // Everything stopped: the next start is the start of the grid
            self.grid = 0;
        }
        // Before the cues: a loop cued during a count-in starts with it
        if let Some(i) = self.track_in(LooperState::CountIn) {
            if self.count >= self.bar_length {
                self.end_count_in(i);
            } else if self.count.is_multiple_of(self.beat_length) {
                self.click(self.count == 0);
            }
        }
        let running = self.running();
        if self.tracks.iter().any(|t| t.state == LooperState::Cued) {
            let unit = self.cue_unit();
            for i in 0..TRACKS {
                let track = &self.tracks[i];
                if track.state != LooperState::Cued {
                    continue;
                }
                // Nothing running: at once, unless a count-in sets the
                // start
                let counting = self.track_in(LooperState::CountIn).is_some();
                let due = if running {
                    match track.cue {
                        LooperState::Recording => self.grid.is_multiple_of(unit),
                        _ => self.grid == 0,
                    }
                } else {
                    !counting
                };
                if due {
                    self.start_cued(i);
                }
            }
        }
        if let Some(i) = self.track_in(LooperState::Recording) {
            let end = self.end_at.unwrap_or(usize::MAX).min(self.record_limit());
            if self.tracks[i].playhead >= end {
                // Buffer full without an end asked: the loop goes on playing
                let next = if self.end_at.is_some() {
                    self.after_end
                } else {
                    LooperState::Playing
                };
                self.close_loop(i, end, next);
            }
        }
        if self.running() {
            // Followed even when the metronome is off: switched on, it
            // waits for the next beat
            let clock = if self.base > 0 {
                self.grid
            } else {
                self.track_in(LooperState::Recording)
                    .map_or(0, |i| self.tracks[i].playhead)
            };
            let beat = clock / self.beat_length;
            if beat != self.click_beat {
                self.click_beat = beat;
                if self.settings.click {
                    let accent = beat.is_multiple_of(self.beats_per_bar());
                    self.click(accent);
                }
            }
        }
    }

    /// A cued track starts: from the start of its loop, or recording from
    /// the grid's position. On the audio thread: no allocation.
    fn start_cued(&mut self, i: usize) {
        let track = &mut self.tracks[i];
        // Still fading out: in again from silence
        track.gain = if track.stopping {
            0.0
        } else {
            track.target_gain()
        };
        track.stopping = false;
        match track.cue {
            LooperState::Recording => self.begin_recording(i, self.grid, self.grid),
            LooperState::Overdubbing => {
                track.playhead = 0;
                track.state = LooperState::Overdubbing;
                self.push_overdub_layer(i);
            }
            _ => {
                track.playhead = 0;
                track.state = LooperState::Playing;
            }
        }
    }

    /// Recording starts on track `i` with its playhead at `at`, the take
    /// itself (without the pre-roll) from `start`. A later track with a
    /// fixed length ends on the first loop's start after it.
    fn begin_recording(&mut self, i: usize, start: usize, at: usize) {
        let track = &mut self.tracks[i];
        track.state = LooperState::Recording;
        track.playhead = at;
        if self.base > 0 {
            if !self.running_except(i) {
                self.grid = at % self.base;
            }
            let bars = fitting_bars(self.settings.length_bars, self.bar_length, self.max_samples);
            if bars > 0 {
                let end = (start + bars as usize * self.bar_length).div_ceil(self.base) * self.base;
                self.end_at = Some(end.min(self.record_limit()));
                self.after_end = LooperState::Playing;
            }
        }
    }

    /// The looper clicks the beats itself now (its count-in, or its
    /// metronome over the loops): the global metronome steps aside, the
    /// loops keep their own grid
    pub fn clicking(&self) -> bool {
        self.track_in(LooperState::CountIn).is_some() || (self.settings.click && self.running())
    }

    /// Start a bar of clicks on track `i`, then go to `then`
    fn start_count_in(&mut self, i: usize, then: LooperState) {
        self.count = 0;
        self.after_count = then;
        let track = &mut self.tracks[i];
        track.cue = then;
        track.state = LooperState::CountIn;
    }

    /// The count-in is over: the loop starts on this downbeat. Runs on the
    /// audio thread: no allocation (the overdub layer was prepared).
    fn end_count_in(&mut self, i: usize) {
        self.grid = 0;
        self.click_beat = usize::MAX;
        self.tracks[i].playhead = 0;
        match self.after_count {
            LooperState::Overdubbing => {
                self.tracks[i].state = LooperState::Overdubbing;
                self.push_overdub_layer(i);
            }
            _ => self.begin_recording(i, 0, 0),
        }
    }

    /// Any transport key during the count-in cancels it: a recording to be
    /// leaves nothing, a loop to be overdubbed stays stopped
    fn cancel_count_in(&mut self, i: usize) {
        if self.after_count == LooperState::Recording {
            self.clear_track(i);
        } else {
            self.count = 0;
            let track = &mut self.tracks[i];
            track.playhead = 0;
            track.state = LooperState::Stopped;
        }
    }

    /// While armed: keep the input for the pre-roll, and start recording
    /// when it reaches [`FIRST_NOTE_LEVEL`], with the pre-roll before the
    /// note. On the audio thread: no allocation (the layer was prepared by
    /// `record`).
    fn wait_for_note(&mut self, i: usize, l: f32, r: f32) {
        if l.abs().max(r.abs()) < FIRST_NOTE_LEVEL {
            let at = 2 * (self.armed_frames % self.pre_roll);
            if let Some(frame) = self.pre_roll_frames.get_mut(at..at + 2) {
                frame.copy_from_slice(&[l, r]);
            }
            self.armed_frames = self.armed_frames.saturating_add(1);
            return;
        }
        // Over running loops, the note lands where the grid is (the
        // pre-roll cannot go before the start of the loop); else the loop
        // starts with the pre-roll
        let running = self.base > 0 && self.running_except(i);
        let kept = self.armed_frames.min(self.pre_roll);
        let (kept, at) = if running {
            (kept.min(self.grid), self.grid)
        } else {
            (kept, kept)
        };
        let start = at - kept;
        // The pre-roll, oldest frame first
        let oldest = self.armed_frames - kept;
        let mut peak = 0.0f32;
        for n in 0..kept {
            let from = 2 * ((oldest + n) % self.pre_roll);
            let frame = match self.pre_roll_frames.get(from..from + 2) {
                Some(&[left, right]) => [left, right],
                _ => [0.0, 0.0],
            };
            peak = peak.max(frame[0].abs()).max(frame[1].abs());
            let to = 2 * (start + n);
            if let Some(to) = self.tracks[i]
                .layers
                .first_mut()
                .and_then(|layer| layer.frames.get_mut(to..to + 2))
            {
                to.copy_from_slice(&frame);
            }
        }
        let point = start * RECORD_POINTS / self.max_samples.max(1);
        if let Some(point) = self.record_wave.get_mut(point) {
            *point = point.max(peak);
        }
        self.wave_version += 1;
        if !running {
            self.click_beat = usize::MAX;
        }
        self.begin_recording(i, start, at);
    }

    /// Record the signal and mix the loops into it, in place (`left` and
    /// `right` have the same length). The click is added after recording, so
    /// it is heard but never recorded.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            self.on_frame();
            if let Some(i) = self.track_in(LooperState::Armed) {
                // The note that starts the recording is recorded below
                self.wait_for_note(i, *l, *r);
            }
            let (in_l, in_r) = (*l, *r);
            for i in 0..TRACKS {
                match self.tracks[i].state {
                    LooperState::CountIn => self.count += 1,
                    LooperState::Recording => self.record_frame(i, in_l, in_r),
                    LooperState::Overdubbing => {
                        // Always at full speed (see `overdub`)
                        let (od_l, od_r) = (in_l * OVERDUB_GAIN, in_r * OVERDUB_GAIN);
                        let (loop_l, loop_r) = self.loop_frame(i, (od_l, od_r));
                        let track = &mut self.tracks[i];
                        let at = 2 * track.playhead;
                        if let Some([left, right]) = track
                            .layers
                            .last_mut()
                            .and_then(|layer| layer.frames.get_mut(at..at + 2))
                        {
                            *left += od_l;
                            *right += od_r;
                        }
                        *l += loop_l;
                        *r += loop_r;
                    }
                    _ if self.tracks[i].sounding() => {
                        let (loop_l, loop_r) = self.loop_frame(i, (0.0, 0.0));
                        *l += loop_l;
                        *r += loop_r;
                    }
                    _ => {}
                }
            }
            self.advance();
            let click = self.click.next();
            *l += click;
            *r += click;
        }
        self.wave_age = self.wave_age.saturating_add(left.len());
        self.publish();
    }

    /// Write one frame of the input into the recording of track `i`
    fn record_frame(&mut self, i: usize, l: f32, r: f32) {
        let track = &mut self.tracks[i];
        let at = 2 * track.playhead;
        if let Some(frame) = track
            .layers
            .first_mut()
            .and_then(|layer| layer.frames.get_mut(at..at + 2))
        {
            frame.copy_from_slice(&[l, r]);
        }
        let point = track.playhead * RECORD_POINTS / self.max_samples.max(1);
        if let Some(peak) = self.record_wave.get_mut(point) {
            let new = peak.max(l.abs()).max(r.abs());
            if new != *peak {
                *peak = new;
                self.wave_version += 1;
            }
        }
        track.playhead += 1;
    }

    /// Run control methods from a thread other than the audio one: the next
    /// layer is allocated before taking the lock, removed ones are freed
    /// after, so the audio thread never waits on them.
    pub fn control<R>(looper: &Mutex<Looper>, f: impl FnOnce(&mut Looper) -> R) -> R {
        let lock = || looper.locked();
        let (record, overdub) = {
            let looper = lock();
            (
                looper.spare.is_none().then_some(looper.max_samples),
                looper.overdub_layer_needed(),
            )
        };
        let mut spare = record.map(new_layer);
        let overdub_spare = overdub.map(new_layer);
        let (result, garbage) = {
            let mut looper = lock();
            if looper.spare.is_none() {
                looper.spare = spare.take();
            }
            if let Some(frames) = overdub_spare {
                if looper
                    .overdub_layer_needed()
                    .is_some_and(|n| 2 * n <= frames.len())
                {
                    let old = looper.overdub_spare.replace(frames);
                    looper
                        .garbage
                        .extend(old.map(|frames| Layer { frames, length: 0 }));
                }
            }
            let result = f(&mut looper);
            looper.publish();
            (result, std::mem::take(&mut looper.garbage))
        };
        drop(garbage);
        result
    }

    fn take_layer(&mut self) -> Box<[f32]> {
        self.spare
            .take()
            .unwrap_or_else(|| new_layer(self.max_samples))
    }

    /// Length of the longest loop
    fn longest(&self) -> usize {
        self.tracks.iter().map(|t| t.length).max().unwrap_or(0)
    }

    /// Frames the overdub spare must be prepared with, when the one ready
    /// is missing or too short for the longest loop (none without a loop:
    /// the overdub that ends a recording takes the recording spare)
    fn overdub_layer_needed(&self) -> Option<usize> {
        let longest = self.longest();
        let fits = |frames: &[f32]| frames.len() >= 2 * longest;
        (longest > 0 && !self.overdub_spare.as_deref().is_some_and(fits)).then_some(longest)
    }

    /// A zeroed layer for an overdub over a whole loop of `length`: the
    /// overdub spare, or else the recording one. On the audio thread: no
    /// allocation.
    fn take_overdub_layer(&mut self, length: usize) -> Option<Box<[f32]>> {
        match self.overdub_spare.take() {
            Some(frames) if frames.len() >= 2 * length => Some(frames),
            other => {
                self.overdub_spare = other;
                self.spare.take()
            }
        }
    }

    /// A new overdub layer over the whole loop of track `i`, from the spare
    /// one; with all layers used, the last one keeps accumulating. On the
    /// audio thread: no allocation (`overdub` unfolded the last layer
    /// already). Overdubs are recorded at full speed, even when half speed
    /// was asked for during a count-in or a recording.
    fn push_overdub_layer(&mut self, i: usize) {
        self.half_speed = false;
        self.fraction = 0.0;
        self.loop_id += 1;
        let length = self.tracks[i].length;
        if self.tracks[i].layers.len() < self.max_layers {
            if let Some(frames) = self.take_overdub_layer(length) {
                self.tracks[i].layers.push(Layer { frames, length });
            }
        }
    }

    /// Longest of [`LENGTH_BARS`] a recording at `bpm` in the bars of the
    /// settings can last (0: not even one bar fits the buffer)
    pub fn longest_length(&self, bpm: f32) -> u8 {
        longest_length(
            self.sample_rate,
            self.max_samples,
            bpm,
            self.settings.beats_per_bar,
        )
    }

    fn track(&self) -> &Track {
        &self.tracks[self.selected]
    }

    /// State of the selected track
    pub fn state(&self) -> LooperState {
        self.track().state
    }

    /// The track the keys act on, from 0
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Loop length of the selected track in seconds (while recording: the
    /// length so far)
    pub fn loop_length_seconds(&self) -> f32 {
        self.track().shown_length() as f32 / self.sample_rate
    }

    /// Where the selected track plays, 0 when stopped
    pub fn position_seconds(&self) -> f32 {
        self.track().position() as f32 / self.sample_rate
    }

    /// Bar (from 1; 0 during the count-in) and beat (from 1) at the playhead
    /// of the selected track, while counting in, recording, or playing a
    /// loop of whole bars
    pub fn beat(&self) -> Option<(usize, usize)> {
        let track = self.track();
        let at = match track.state {
            LooperState::CountIn => {
                let count = self.count.min(self.bar_length.saturating_sub(1));
                return Some((0, count / self.beat_length + 1));
            }
            LooperState::Recording => track.playhead,
            LooperState::Playing | LooperState::Overdubbing if self.loop_bars() > 0 => {
                track.playhead
            }
            _ => return None,
        };
        Some((
            at / self.bar_length + 1,
            at % self.bar_length / self.beat_length + 1,
        ))
    }

    /// Beats in a bar of the loops
    pub fn beats_per_bar(&self) -> usize {
        self.bar_length / self.beat_length
    }

    /// Bars in the selected loop when it is made of whole bars, else 0
    pub fn loop_bars(&self) -> usize {
        let length = self.track().length;
        if length > 0 && length.is_multiple_of(self.bar_length) {
            length / self.bar_length
        } else {
            0
        }
    }

    /// The selected track records with an end set: a fixed length, or a
    /// stop waiting for the end of the bar
    pub fn ending(&self) -> bool {
        self.end_at.is_some() && self.track().recording()
    }

    /// Bars the recording ends at, when its end is set (a fixed length, or
    /// a quantized stop waiting for the bar line), else 0
    pub fn ending_bars(&self) -> usize {
        if self.ending() {
            self.end_at.map_or(0, |end| end / self.bar_length.max(1))
        } else {
            0
        }
    }

    /// Number of overdubs on top of the selected track's recording
    #[cfg(test)]
    pub fn overdub_count(&self) -> usize {
        self.track().layers.len().saturating_sub(1)
    }

    pub fn layer_count(&self) -> usize {
        self.track().layers.len()
    }

    /// Level of the selected track
    pub fn level(&self) -> f32 {
        self.track().level
    }

    fn track_status(&self, track: &Track) -> TrackStatus {
        TrackStatus {
            state: track.state,
            muted: track.muted,
            level: track.level,
            length: track.shown_length() as f32 / self.sample_rate,
            position: track.position() as f32 / self.sample_rate,
            layers: track.layers.len(),
        }
    }

    /// Everything the UI shows, in one lock
    pub fn status(&self) -> LooperStatus {
        let track = self.track();
        LooperStatus {
            state: track.state,
            length: self.loop_length_seconds(),
            position: self.position_seconds(),
            layers: self.layer_count(),
            beat: self.beat(),
            beats_per_bar: self.beats_per_bar(),
            bars: self.loop_bars(),
            ending: self.ending(),
            ending_bars: self.ending_bars(),
            half_speed: self.half_speed,
            can_redo: self.can_redo(),
            can_double: track.length > 0
                && 2 * track.length <= self.max_samples
                && !track.recording(),
            wave_version: self.wave_version,
            sample_rate: self.sample_rate,
            max_samples: self.max_samples,
            next_beats_per_bar: self.settings.beats_per_bar,
            selected: self.selected,
            tracks: std::array::from_fn(|i| self.track_status(&self.tracks[i])),
        }
    }

    /// Overview of the selected loop: [`WAVE_POINTS`] peaks from its start
    /// to its end (while recording: of the recording so far). Empty without
    /// a loop.
    pub fn waveform(&self) -> Vec<f32> {
        let mut wave = [0.0; WAVE_POINTS];
        let len = self.fill_waveform(self.selected, &mut wave);
        wave[..len].to_vec()
    }

    /// Write the overview of track `i` into `wave`; returns its length (0
    /// without a loop, else [`WAVE_POINTS`])
    fn fill_waveform(&self, i: usize, wave: &mut [f32; WAVE_POINTS]) -> usize {
        let Some(track) = self.tracks.get(i) else {
            return 0;
        };
        match track.state {
            LooperState::Recording => {
                let points = (track.playhead * RECORD_POINTS / self.max_samples.max(1) + 1)
                    .min(RECORD_POINTS);
                regroup(&self.record_wave[..points], wave);
            }
            _ if track.length == 0 => return 0,
            _ => wave.copy_from_slice(&track.wave),
        }
        WAVE_POINTS
    }
}

/// A zeroed layer of `max_samples` stereo frames, with its memory mapped:
/// fresh zeroed allocations are mapped lazily by the kernel, and the page
/// faults would otherwise happen on the audio thread as it records.
fn new_layer(max_samples: usize) -> Box<[f32]> {
    let mut layer = vec![0.0f32; 2 * max_samples].into_boxed_slice();
    // One write per page (4 KiB is the smallest page size in use)
    for sample in layer.iter_mut().step_by(1024) {
        // An opaque zero: the compiler cannot drop the store as useless
        *sample = std::hint::black_box(0.0);
    }
    layer
}
