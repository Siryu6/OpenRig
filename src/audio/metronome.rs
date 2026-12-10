//! Metronome: a click on every beat of the pedalboard's clock, on or off
//! from anywhere, independent of the looper.
//!
//! It follows the transport (`audio::transport`) the tempo-synced blocks
//! follow: the tempo of the preset, the tap tempo and the MIDI clock move
//! it, a tap lands on a beat, a MIDI Start on the first beat of a bar. The
//! first beat of each bar is accented, the bar being `beats_per_bar` beats
//! of the transport. The clicks are placed on the exact sample of each
//! beat.
//!
//! It plays on the main mix after the looper, so it is heard but never
//! recorded in a loop, and steps aside while the looper clicks its own
//! count-in or metronome (the loop has a grid of its own).
//!
//! The UI sets it through [`MetronomeControl`] (atomics): the audio thread
//! never waits on it.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;

use super::click::Click;
use super::transport::Position;

pub const MIN_BEATS_PER_BAR: u8 = 1;
pub const MAX_BEATS_PER_BAR: u8 = 12;

/// Beats per bar and level, kept with the session. Whether it is on is
/// not: the pedalboard never starts clicking by itself.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MetronomeSettings {
    /// Beats in a bar; the first one is accented (1: no accent)
    pub beats_per_bar: u8,
    /// Click level, 0.0 to 1.0
    pub level: f32,
}

impl Default for MetronomeSettings {
    fn default() -> Self {
        Self {
            beats_per_bar: 4,
            level: 0.5,
        }
    }
}

impl MetronomeSettings {
    /// The settings within their ranges
    pub fn clamped(mut self) -> Self {
        self.beats_per_bar = self
            .beats_per_bar
            .clamp(MIN_BEATS_PER_BAR, MAX_BEATS_PER_BAR);
        self.level = if self.level.is_finite() {
            self.level.clamp(0.0, 1.0)
        } else {
            Self::default().level
        };
        self
    }
}

/// What the UI sets and reads, shared with the audio thread
#[derive(Debug)]
pub struct MetronomeControl {
    on: AtomicBool,
    beats_per_bar: AtomicU8,
    /// f32 bits
    level: AtomicU32,
    /// Beat of the bar last clicked, from 1; 0 while silent
    beat: AtomicU8,
    /// Periods with a click since the start (wrapping): a new click even
    /// when the beat of the bar stays the same (one beat a bar)
    clicks: AtomicU32,
}

impl Default for MetronomeControl {
    fn default() -> Self {
        let control = Self {
            on: AtomicBool::new(false),
            beats_per_bar: AtomicU8::new(0),
            level: AtomicU32::new(0),
            beat: AtomicU8::new(0),
            clicks: AtomicU32::new(0),
        };
        control.set_settings(MetronomeSettings::default());
        control
    }
}

impl MetronomeControl {
    pub fn is_on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    pub fn set_on(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
    }

    pub fn settings(&self) -> MetronomeSettings {
        MetronomeSettings {
            beats_per_bar: self.beats_per_bar.load(Ordering::Relaxed),
            level: f32::from_bits(self.level.load(Ordering::Relaxed)),
        }
    }

    pub fn set_settings(&self, settings: MetronomeSettings) {
        let settings = settings.clamped();
        self.beats_per_bar
            .store(settings.beats_per_bar, Ordering::Relaxed);
        self.level
            .store(settings.level.to_bits(), Ordering::Relaxed);
    }

    /// Beat of the bar the metronome clicked last, from 1 (0: silent), for
    /// a beat light
    pub fn beat(&self) -> u8 {
        self.beat.load(Ordering::Relaxed)
    }

    /// Changes on every click, for a beat light to flash
    pub fn clicks(&self) -> u32 {
        self.clicks.load(Ordering::Relaxed)
    }
}

/// Call `f(offset, beat)` for each beat of the transport that falls in the
/// period of `frames` frames starting at `start`: `offset` is its frame in
/// the period, `beat` its number since the clock started. `last` is the
/// last beat reported, kept between periods: a beat is reported once, even
/// when a tap pulls the clock back onto it; a clock sent back before it (a
/// MIDI Start) starts over. No allocation.
pub fn each_beat(
    start: &Position,
    frames: usize,
    last: &mut Option<i64>,
    mut f: impl FnMut(usize, i64),
) {
    let (bpm, rate) = (f64::from(start.bpm), f64::from(start.sample_rate));
    if !(bpm > 0.0 && rate > 0.0) || !start.beat.is_finite() {
        return;
    }
    let frames_per_beat = rate * 60.0 / bpm;
    if last.is_some_and(|beat| start.beat < beat as f64) {
        *last = None;
    }
    // Up to a frame early: a beat rounded to the end of the last period
    // falls at the start of this one
    let mut beat = (start.beat - 1.0 / frames_per_beat).ceil() as i64;
    if let Some(last) = *last {
        beat = beat.max(last + 1);
    }
    loop {
        let offset = ((beat as f64 - start.beat) * frames_per_beat)
            .round()
            .max(0.0);
        if offset >= frames as f64 {
            break;
        }
        f(offset as usize, beat);
        *last = Some(beat);
        beat += 1;
    }
}

/// The metronome on the audio thread
pub struct Metronome {
    control: Arc<MetronomeControl>,
    click: Click,
    /// Last beat of the transport seen, clicked or not: switched on, the
    /// metronome starts on the next beat
    last: Option<i64>,
}

impl Metronome {
    /// Made off the audio thread (the click sounds are computed here)
    pub fn new(control: Arc<MetronomeControl>, sample_rate: f32) -> Self {
        Self {
            control,
            click: Click::new(sample_rate),
            last: None,
        }
    }

    /// Add the clicks of the period starting at `start` to `left` and
    /// `right` (the main mix). `quiet`: the looper clicks instead.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], start: &Position, quiet: bool) {
        let frames = left.len().min(right.len());
        let on = self.control.is_on() && !quiet;
        let settings = self.control.settings();
        let bar = i64::from(settings.beats_per_bar.max(1));
        let mut from = 0;
        let mut beat_of_bar = None;
        let mut last = self.last;
        // The click runs from beat to beat: each new one starts on its frame
        each_beat(start, frames, &mut last, |offset, beat| {
            if !on {
                return;
            }
            self.play(left, right, from..offset);
            let of_bar = beat.rem_euclid(bar);
            self.click.trigger(bar > 1 && of_bar == 0, settings.level);
            beat_of_bar = Some(of_bar as u8 + 1);
            from = offset;
        });
        self.last = last;
        self.play(left, right, from..frames);
        if let Some(beat) = beat_of_bar {
            self.control.beat.store(beat, Ordering::Relaxed);
            self.control.clicks.fetch_add(1, Ordering::Relaxed);
        } else if !on {
            self.control.beat.store(0, Ordering::Relaxed);
        }
    }

    fn play(&mut self, left: &mut [f32], right: &mut [f32], range: std::ops::Range<usize>) {
        let (Some(left), Some(right)) = (left.get_mut(range.clone()), right.get_mut(range)) else {
            return;
        };
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let click = self.click.next();
            *l += click;
            *r += click;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::transport::{Transport, TransportEvent};

    const RATE: f32 = 48_000.0;

    /// Beats (frame since the start, beat) over `periods` periods of
    /// `frames`
    fn beats(
        clock: &mut Transport,
        last: &mut Option<i64>,
        periods: usize,
        frames: usize,
    ) -> Vec<(u64, i64)> {
        let mut seen = Vec::new();
        for _ in 0..periods {
            let start = clock.position();
            each_beat(&start, frames, last, |offset, beat| {
                seen.push((start.frame + offset as u64, beat))
            });
            clock.advance(frames);
        }
        seen
    }

    #[test]
    fn beats_land_on_their_sample_whatever_the_period() {
        // 120 BPM at 48 kHz: a beat every 24 000 frames
        for frames in [64, 128, 1000, 24_000, 30_000] {
            let mut clock = Transport::new(RATE);
            clock.set_bpm(120.0);
            let seen = beats(&mut clock, &mut None, 100_000 / frames + 1, frames);
            let expected: Vec<(u64, i64)> = (0..5).map(|b| (b as u64 * 24_000, b)).collect();
            assert_eq!(seen[..5], expected[..], "periods of {frames}");
        }
        // A beat that is not a whole number of frames (130 BPM)
        let mut clock = Transport::new(RATE);
        clock.set_bpm(130.0);
        let seen = beats(&mut clock, &mut None, 200, 256);
        let per_beat = 48_000.0 * 60.0 / 130.0;
        for &(frame, beat) in &seen {
            assert!((frame as f64 - beat as f64 * per_beat).abs() <= 0.5);
        }
        // No beat twice, none missed
        let numbers: Vec<i64> = seen.iter().map(|&(_, b)| b).collect();
        assert_eq!(numbers, (0..numbers.len() as i64).collect::<Vec<_>>());
    }

    #[test]
    fn a_tempo_change_moves_the_next_beats() {
        let mut clock = Transport::new(RATE);
        clock.set_bpm(120.0);
        let mut last = None;
        // Beats 0 and 1, then half way to beat 2
        assert_eq!(beats(&mut clock, &mut last, 3, 12_000).len(), 2);
        // At 60 BPM, half a beat is a second: beat 2 in 24 000 frames
        clock.set_bpm(60.0);
        let seen = beats(&mut clock, &mut last, 4, 12_000);
        assert_eq!(seen, vec![(60_000, 2)]);
    }

    #[test]
    fn taps_and_midi_start_move_the_beats() {
        let mut clock = Transport::new(RATE);
        clock.set_bpm(120.0);
        let mut last = None;
        // Beats 0 to 5, then 0.3 beat into beat 5
        let seen = beats(&mut clock, &mut last, 53, 2_400);
        assert_eq!(seen.last().map(|s| s.1), Some(5));
        // A tap back onto beat 5: not clicked again, beat 6 a beat later
        clock.event(TransportEvent::Beat);
        let tap = clock.position().frame;
        let seen = beats(&mut clock, &mut last, 11, 2_400);
        assert_eq!(seen, vec![(tap + 24_000, 6)]);
        // Half a beat on (6.6), a tap forward onto beat 7: clicked at once
        let seen = beats(&mut clock, &mut last, 5, 2_400);
        assert!(seen.is_empty());
        clock.event(TransportEvent::Beat);
        let tap = clock.position().frame;
        assert_eq!(beats(&mut clock, &mut last, 1, 2_400), vec![(tap, 7)]);
        // MIDI Start: the first beat of a bar, at once
        clock.event(TransportEvent::Start);
        let start = clock.position().frame;
        assert_eq!(beats(&mut clock, &mut last, 1, 2_400), vec![(start, 0)]);
    }

    /// Frames where a click starts in `out`, and its peak
    fn clicks(out: &[f32]) -> Vec<(usize, f32)> {
        let mut found = Vec::new();
        let mut i = 0;
        while i < out.len() {
            if out[i] != 0.0 {
                let end = (i + 4000).min(out.len());
                let peak = out[i..end].iter().fold(0.0f32, |p, s| p.max(s.abs()));
                // The sine starts at 0: the click began a frame earlier
                found.push((i - 1, peak));
                i = end;
            } else {
                i += 1;
            }
        }
        found
    }

    /// Run the metronome for `periods` periods of 512 frames
    fn run(
        metronome: &mut Metronome,
        clock: &mut Transport,
        periods: usize,
        quiet: bool,
    ) -> Vec<f32> {
        let mut out = Vec::new();
        for _ in 0..periods {
            let (mut l, mut r) = (vec![0.0; 512], vec![0.0; 512]);
            metronome.process(&mut l, &mut r, &clock.position(), quiet);
            clock.advance(512);
            assert_eq!(l, r);
            out.extend(l);
        }
        out
    }

    #[test]
    fn the_first_beat_of_the_bar_is_accented() {
        let control = Arc::new(MetronomeControl::default());
        control.set_settings(MetronomeSettings {
            beats_per_bar: 3,
            level: 1.0,
        });
        control.set_on(true);
        let mut metronome = Metronome::new(control.clone(), RATE);
        let mut clock = Transport::new(RATE);
        clock.set_bpm(120.0);
        // Beats 0 to 6 (6 is at frame 144 000)
        let out = run(&mut metronome, &mut clock, 290, false);
        let found = clicks(&out);
        let frames: Vec<usize> = found.iter().map(|c| c.0).collect();
        assert_eq!(frames, (0..7).map(|b| b * 24_000).collect::<Vec<_>>());
        // Beats 0, 3, 6 are the first of a bar
        let accent = found[0].1;
        for (beat, &(_, peak)) in found.iter().enumerate() {
            if beat % 3 == 0 {
                assert!((peak - accent).abs() < 1e-3, "beat {beat}");
            } else {
                assert!(peak < accent * 0.8, "beat {beat}");
            }
        }
        assert_eq!(control.beat(), 1);
        // A level of 0 is silent; one beat a bar has no accent
        control.set_settings(MetronomeSettings {
            beats_per_bar: 1,
            level: 0.5,
        });
        // 148 480 to 244 736: beats 7 to 10, each one seen by a beat light
        let before = control.clicks();
        let found = clicks(&run(&mut metronome, &mut clock, 188, false));
        assert_eq!(found.len(), 4);
        assert_eq!(control.clicks().wrapping_sub(before), 4);
        assert_eq!(control.beat(), 1);
        assert!(found.windows(2).all(|w| (w[0].1 - w[1].1).abs() < 1e-3));
    }

    #[test]
    fn off_or_quiet_it_is_silent_and_starts_on_the_next_beat() {
        let control = Arc::new(MetronomeControl::default());
        let mut metronome = Metronome::new(control.clone(), RATE);
        let mut clock = Transport::new(RATE);
        clock.set_bpm(120.0);
        // Up to frame 72 704, past beat 3
        assert!(clicks(&run(&mut metronome, &mut clock, 142, false)).is_empty());
        assert_eq!(control.beat(), 0);
        // Switched on between beats: the next beat (4, at 96 000), not the
        // one missed
        control.set_on(true);
        let found = clicks(&run(&mut metronome, &mut clock, 50, false));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, 96_000 - 72_704);
        assert_eq!(control.beat(), 1);
        // The looper clicks instead
        assert!(clicks(&run(&mut metronome, &mut clock, 100, true)).is_empty());
        assert_eq!(control.beat(), 0);
    }

    #[test]
    fn settings_stay_in_range() {
        let settings = MetronomeSettings {
            beats_per_bar: 40,
            level: f32::NAN,
        }
        .clamped();
        assert_eq!(settings.beats_per_bar, MAX_BEATS_PER_BAR);
        assert_eq!(settings.level, 0.5);
        let control = MetronomeControl::default();
        control.set_settings(MetronomeSettings {
            beats_per_bar: 0,
            level: 2.0,
        });
        assert_eq!(
            control.settings(),
            MetronomeSettings {
                beats_per_bar: 1,
                level: 1.0
            }
        );
    }
}
