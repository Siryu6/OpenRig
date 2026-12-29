//! Saving the loops to files and loading them back

use super::*;

/// One track of a [`LoopAudio`]: interleaved stereo frames, before its
/// level
#[derive(Debug, Clone, PartialEq)]
pub struct TrackAudio {
    /// Track it plays on, from 0
    pub track: usize,
    pub frames: Vec<f32>,
    pub level: f32,
    pub muted: bool,
}

/// Loops read from files, to put in the looper (see [`Looper::load`]), at
/// `sample_rate`
#[derive(Debug, Clone, PartialEq)]
pub struct LoopAudio {
    pub tracks: Vec<TrackAudio>,
    pub sample_rate: u32,
    /// Bar grid of the loops when they were saved: bars of the base (0:
    /// free length)
    pub bpm: f32,
    pub beats_per_bar: u8,
    pub bars: usize,
    /// Frames of the first loop recorded, which the others last a whole
    /// number of (0: the length of the shortest)
    pub base: usize,
}

impl LoopAudio {
    /// One loop on the first track, at full level
    pub fn single(
        frames: Vec<f32>,
        sample_rate: u32,
        bpm: f32,
        beats_per_bar: u8,
        bars: usize,
    ) -> Self {
        Self {
            tracks: vec![TrackAudio {
                track: 0,
                frames,
                level: 1.0,
                muted: false,
            }],
            sample_rate,
            bpm,
            beats_per_bar,
            bars,
            base: 0,
        }
    }

    /// Frames of the base (see [`LoopAudio::base`])
    pub fn base_frames(&self) -> usize {
        if self.base > 0 {
            return self.base;
        }
        self.tracks
            .iter()
            .map(|t| t.frames.len() / 2)
            .filter(|&n| n > 0)
            .min()
            .unwrap_or(0)
    }

    /// The tracks mixed as they are heard (levels and mutes applied), over
    /// the length that brings them back together, so the mix loops; the
    /// longest track's length when that would not fit the looper's buffer
    pub fn mixdown(&self) -> Vec<f32> {
        let mut lengths = self
            .tracks
            .iter()
            .map(|t| t.frames.len() / 2)
            .filter(|&n| n > 0);
        let longest = lengths.clone().max().unwrap_or(0);
        let together = lengths.try_fold(1usize, |all, n| (all / gcd(all, n)).checked_mul(n));
        let most = ((self.sample_rate as f32).min(MAX_LOOP_RATE) * MAX_LOOP_SECONDS) as usize;
        let length = together
            .filter(|&n| n <= most.max(longest))
            .unwrap_or(longest);
        let mut mix = vec![0.0f32; 2 * length];
        for track in &self.tracks {
            let n = track.frames.len() / 2;
            let gain = if track.muted { 0.0 } else { track.level };
            if n == 0 || gain == 0.0 {
                continue;
            }
            let frames = track.frames.as_chunks::<2>().0;
            for (i, [left, right]) in mix.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                if let Some([l, r]) = frames.get(i % n) {
                    *left += l * gain;
                    *right += r * gain;
                }
            }
        }
        mix
    }
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// Why the loops could not be copied (see [`Looper::snapshot`])
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SnapshotError {
    /// No loop, or the first one is still being recorded
    NoLoop,
    /// An overdub is being played
    Overdubbing,
    /// A loop is being recorded over the others
    Recording,
    /// The loops kept changing while they were copied
    Changed,
}

/// Interleaved stereo `frames` at `from` Hz, at `to` Hz (linear
/// interpolation: loops come back at the rate they were saved at, unless
/// the audio interface changed)
fn resample(frames: &[f32], from: f32, to: f32) -> Vec<f32> {
    let n = frames.len() / 2;
    if from == to || n == 0 || from <= 0.0 || to <= 0.0 {
        return frames[..2 * n].to_vec();
    }
    let out = ((n as f64) * to as f64 / from as f64).round() as usize;
    let step = from as f64 / to as f64;
    let mut resampled = Vec::with_capacity(2 * out);
    for i in 0..out {
        let at = i as f64 * step;
        let j = (at as usize).min(n - 1);
        let k = (j + 1).min(n - 1);
        let t = (at - j as f64) as f32;
        for c in 0..2 {
            let (a, b) = (frames[2 * j + c], frames[2 * k + c]);
            resampled.push(a + (b - a) * t);
        }
    }
    resampled
}

/// A track ready to go in the looper, made outside its lock
struct Loaded {
    track: usize,
    layer: Box<[f32]>,
    length: usize,
    wave: [f32; WAVE_POINTS],
    level: f32,
    muted: bool,
}

impl Looper {
    /// Why the loops cannot be copied now, if they cannot
    fn snapshot_error(&self) -> Option<SnapshotError> {
        let has_loop = self.tracks.iter().any(|t| t.length > 0);
        if self
            .tracks
            .iter()
            .any(|t| t.state == LooperState::Overdubbing)
        {
            Some(SnapshotError::Overdubbing)
        } else if self
            .tracks
            .iter()
            .any(|t| t.recording() || t.state == LooperState::CountIn)
        {
            Some(if self.base > 0 && has_loop {
                SnapshotError::Recording
            } else {
                SnapshotError::NoLoop
            })
        } else if !has_loop {
            Some(SnapshotError::NoLoop)
        } else {
            None
        }
    }

    /// The loops as audio (layers summed, before the levels), to save
    /// them. Copied a few thousand frames per lock, so the audio thread is
    /// not held up; copied again (a few times at most) when a loop changes
    /// meanwhile, so the copy is always of one state of the loops. Not
    /// while an overdub is being played, or a loop recorded: they change as
    /// they go.
    pub fn snapshot(looper: &Mutex<Looper>) -> Result<LoopAudio, SnapshotError> {
        const TRIES: usize = 3;
        for _ in 1..TRIES {
            match Self::snapshot_once(looper, |_| {}) {
                Err(SnapshotError::Changed) => {}
                result => return result,
            }
        }
        Self::snapshot_once(looper, |_| {})
    }

    /// One copy of the loops; `between(n)` runs after chunk `n` is copied,
    /// outside the lock (for the tests)
    pub(super) fn snapshot_once(
        looper: &Mutex<Looper>,
        mut between: impl FnMut(usize),
    ) -> Result<LoopAudio, SnapshotError> {
        const CHUNK: usize = 4096;
        let lock = || looper.locked();
        let (tracks, sample_rate, bpm, beats_per_bar, bars, base, id) = {
            let l = lock();
            if let Some(error) = l.snapshot_error() {
                return Err(error);
            }
            let tracks: Vec<(usize, usize, f32, bool)> = l
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.length > 0)
                .map(|(i, t)| (i, t.length, t.level, t.muted))
                .collect();
            let bars = if l.base.is_multiple_of(l.bar_length) {
                l.base / l.bar_length
            } else {
                0
            };
            (
                tracks,
                l.sample_rate,
                60.0 * l.sample_rate / l.beat_length as f32,
                l.beats_per_bar() as u8,
                bars,
                l.base,
                l.loop_id,
            )
        };
        let mut copied = Vec::with_capacity(tracks.len());
        let mut n = 0;
        for (track, length, level, muted) in tracks {
            let mut frames = vec![0.0f32; 2 * length];
            for (c, chunk) in frames.chunks_mut(2 * CHUNK).enumerate() {
                let l = lock();
                if let Some(error) = l.snapshot_error() {
                    return Err(error);
                }
                // A new recording or overdub, an undo, a clear, a multiply,
                // a load
                if l.tracks[track].length != length || l.loop_id != id {
                    return Err(SnapshotError::Changed);
                }
                for (i, frame) in chunk.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    let (left, right) = l.tracks[track].mix(c * CHUNK + i);
                    *frame = [left, right];
                }
                drop(l);
                between(n);
                n += 1;
            }
            copied.push(TrackAudio {
                track,
                frames,
                level,
                muted,
            });
        }
        Ok(LoopAudio {
            tracks: copied,
            sample_rate: sample_rate as u32,
            bpm,
            beats_per_bar,
            bars,
            base,
        })
    }

    /// Replace the loops with `audio` (stopped, ready to play). The layers
    /// are prepared (resampled to the looper's rate if needed) outside the
    /// lock. A loop longer than the looper's buffer is refused, as hardware
    /// loopers refuse a file larger than their memory: cut, it would no
    /// longer be the loop saved, nor fit its bars.
    pub fn load(looper: &Mutex<Looper>, audio: &LoopAudio) -> Result<(), String> {
        let lock = || looper.locked();
        let (sample_rate, max_samples) = {
            let l = lock();
            (l.sample_rate, l.max_samples)
        };
        let from = audio.sample_rate as f32;
        let resampled: Vec<(&TrackAudio, Vec<f32>)> = audio
            .tracks
            .iter()
            .map(|t| (t, resample(&t.frames, from, sample_rate)))
            .filter(|(_, frames)| frames.len() >= 2)
            .collect();
        let longest = resampled
            .iter()
            .map(|(_, f)| f.len() / 2)
            .max()
            .unwrap_or(0);
        if longest == 0 {
            return Err("the loop is empty".into());
        }
        // (a few frames over: the rounding of a resampling)
        if longest > max_samples + (sample_rate / 100.0) as usize {
            return Err(format!(
                "it lasts {:.1} s, the looper holds {:.0} s at most",
                longest as f32 / sample_rate,
                max_samples as f32 / sample_rate
            ));
        }
        let ratio = if from > 0.0 { sample_rate / from } else { 1.0 };
        let mut base =
            ((audio.base_frames() as f32 * ratio).round() as usize).clamp(1, max_samples);
        let beats = audio
            .beats_per_bar
            .clamp(MIN_BEATS_PER_BAR, MAX_BEATS_PER_BAR) as usize;
        // Whole bars stay whole bars, whatever the rounding of the rate
        let whole_bars = audio.bars > 0 && base >= audio.bars * beats;
        let beat_length = if whole_bars {
            base / (audio.bars * beats)
        } else {
            beat_samples(sample_rate, audio.bpm)
        };
        if whole_bars {
            base = beat_length * beats * audio.bars;
        }
        let limit = max_samples - max_samples % base;
        let mut loaded: Vec<Loaded> = Vec::with_capacity(TRACKS);
        for (track, frames) in resampled {
            let slot = track.track.min(TRACKS - 1);
            if loaded.iter().any(|l| l.track == slot) {
                continue;
            }
            let n = frames.len() / 2;
            // A whole number of bases
            let length = ((n + base / 2) / base).max(1) * base;
            let length = length.min(limit.max(base));
            // As long as the loop: the first layer is not recorded on again
            let mut layer = new_layer(length);
            let copied = 2 * n.min(length);
            layer[..copied].copy_from_slice(&frames[..copied]);
            let peaks: Vec<f32> = layer[..2 * length]
                .chunks(2 * length.div_ceil(RECORD_POINTS).max(1))
                .map(|c| c.iter().fold(0.0f32, |a, s| a.max(s.abs())))
                .collect();
            let mut wave = [0.0; WAVE_POINTS];
            regroup(&peaks, &mut wave);
            loaded.push(Loaded {
                track: slot,
                layer,
                length,
                wave,
                level: if track.level.is_finite() {
                    track.level.clamp(0.0, 2.0)
                } else {
                    1.0
                },
                muted: track.muted,
            });
        }
        let garbage = {
            let mut l = lock();
            if l.sample_rate != sample_rate {
                return Err("the audio settings changed: load the loop again".into());
            }
            let l = &mut *l;
            for track in &mut l.tracks {
                // Moved out without giving up the room for every layer: the
                // audio thread pushes overdub layers and must not reallocate
                l.garbage.append(&mut track.layers);
                l.garbage.append(&mut track.undone);
                track.length = 0;
                track.playhead = 0;
                track.stopping = false;
                track.state = LooperState::Stopped;
                track.wave = [0.0; WAVE_POINTS];
                track.wave_point = usize::MAX;
            }
            for one in loaded {
                let track = &mut l.tracks[one.track];
                track.layers.push(Layer {
                    frames: one.layer,
                    length: one.length,
                });
                track.length = one.length;
                track.wave = one.wave;
                track.level = one.level;
                track.muted = one.muted;
                track.gain = track.target_gain();
            }
            l.base = base;
            l.grid = 0;
            l.fraction = 0.0;
            l.half_speed = false;
            l.count = 0;
            l.end_at = None;
            l.beat_length = beat_length;
            l.bar_length = beat_length * beats;
            l.click_beat = usize::MAX;
            l.wave_version += 1;
            l.loop_id += 1;
            l.publish();
            std::mem::take(&mut l.garbage)
        };
        drop(garbage);
        Ok(())
    }
}
