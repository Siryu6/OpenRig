//! Saving the loop to a file and loading it back

use super::*;

/// A loop read from a file, to put in the looper (see [`Looper::load`]):
/// interleaved stereo frames at `sample_rate`
#[derive(Debug, Clone, PartialEq)]
pub struct LoopAudio {
    pub frames: Vec<f32>,
    pub sample_rate: u32,
    /// Bar grid of the loop when it was saved (0 bars: free length)
    pub bpm: f32,
    pub beats_per_bar: u8,
    pub bars: usize,
}

/// Why the loop could not be copied (see [`Looper::snapshot`])
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SnapshotError {
    /// No loop, or the first one is still being recorded
    NoLoop,
    /// An overdub is being played
    Overdubbing,
    /// The loop kept changing while it was copied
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

impl Looper {
    /// The loop as audio (layers summed, before the level), to save it.
    /// Copied a few thousand frames per lock, so the audio thread is not
    /// held up; copied again (a few times at most) when the loop changes
    /// meanwhile, so the copy is always of one state of the loop. Not while
    /// an overdub is being played: the loop changes as it goes.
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

    /// One copy of the loop; `between(n)` runs after chunk `n` is copied,
    /// outside the lock (for the tests)
    pub(super) fn snapshot_once(
        looper: &Mutex<Looper>,
        mut between: impl FnMut(usize),
    ) -> Result<LoopAudio, SnapshotError> {
        const CHUNK: usize = 4096;
        let lock = || looper.locked();
        let (length, sample_rate, bpm, beats_per_bar, bars, id) = {
            let l = lock();
            if l.loop_length == 0
                || matches!(
                    l.state,
                    LooperState::Recording | LooperState::CountIn | LooperState::Armed
                )
            {
                return Err(SnapshotError::NoLoop);
            }
            if l.state == LooperState::Overdubbing {
                return Err(SnapshotError::Overdubbing);
            }
            (
                l.loop_length,
                l.sample_rate,
                60.0 * l.sample_rate / l.beat_length as f32,
                l.beats_per_bar() as u8,
                l.loop_bars(),
                l.loop_id,
            )
        };
        let mut frames = vec![0.0f32; 2 * length];
        for (n, chunk) in frames.chunks_mut(2 * CHUNK).enumerate() {
            let l = lock();
            if l.state == LooperState::Overdubbing {
                return Err(SnapshotError::Overdubbing);
            }
            // A new recording or overdub, an undo, a clear, a multiply, a load
            if l.loop_length != length || l.loop_id != id {
                return Err(SnapshotError::Changed);
            }
            for (i, frame) in chunk.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let (left, right) = l.mix(n * CHUNK + i);
                *frame = [left, right];
            }
            drop(l);
            between(n);
        }
        Ok(LoopAudio {
            frames,
            sample_rate: sample_rate as u32,
            bpm,
            beats_per_bar,
            bars,
        })
    }

    /// Replace the loop with `audio` (stopped, ready to play). The layer is
    /// prepared (resampled to the looper's rate if needed) outside the lock.
    /// A loop longer than the looper's buffer is refused, as hardware
    /// loopers refuse a file larger than their memory: cut, it would no
    /// longer be the loop saved, nor fit its bars.
    pub fn load(looper: &Mutex<Looper>, audio: &LoopAudio) -> Result<(), String> {
        let lock = || looper.locked();
        let (sample_rate, max_samples) = {
            let l = lock();
            (l.sample_rate, l.max_samples)
        };
        let frames = resample(&audio.frames, audio.sample_rate as f32, sample_rate);
        let mut length = frames.len() / 2;
        if length == 0 {
            return Err("the loop is empty".into());
        }
        // (a few frames over: the rounding of a resampling)
        if length > max_samples + (sample_rate / 100.0) as usize {
            return Err(format!(
                "it lasts {:.1} s, the looper holds {:.0} s at most",
                length as f32 / sample_rate,
                max_samples as f32 / sample_rate
            ));
        }
        length = length.min(max_samples);
        let beats = audio
            .beats_per_bar
            .clamp(MIN_BEATS_PER_BAR, MAX_BEATS_PER_BAR) as usize;
        // Whole bars stay whole bars, whatever the rounding of the rate
        let beat_length = if audio.bars > 0 && length >= audio.bars * beats {
            length / (audio.bars * beats)
        } else {
            beat_samples(sample_rate, audio.bpm)
        };
        if audio.bars > 0 && length >= audio.bars * beats {
            length = beat_length * beats * audio.bars;
        }
        // As long as the loop: the first layer is not recorded on again
        let mut layer = new_layer(length);
        layer[..2 * length].copy_from_slice(&frames[..2 * length]);
        let peaks: Vec<f32> = layer[..2 * length]
            .chunks(2 * length.div_ceil(RECORD_POINTS).max(1))
            .map(|c| c.iter().fold(0.0f32, |a, s| a.max(s.abs())))
            .collect();
        let mut wave = [0.0; WAVE_POINTS];
        regroup(&peaks, &mut wave);
        let garbage = {
            let mut l = lock();
            if l.sample_rate != sample_rate {
                return Err("the audio settings changed: load the loop again".into());
            }
            // Moved out without giving up the room for every layer: the
            // audio thread pushes overdub layers and must not reallocate
            let l = &mut *l;
            l.garbage.append(&mut l.layers);
            l.garbage.append(&mut l.undone);
            l.layers.push(Layer {
                frames: layer,
                length,
            });
            l.loop_length = length;
            l.playhead = 0;
            l.fraction = 0.0;
            l.half_speed = false;
            l.count = 0;
            l.end_at = None;
            l.beat_length = beat_length;
            l.bar_length = beat_length * beats;
            l.click_beat = usize::MAX;
            l.wave = wave;
            l.wave_point = usize::MAX;
            l.wave_version += 1;
            l.loop_id += 1;
            l.state = LooperState::Stopped;
            l.publish();
            std::mem::take(&mut l.garbage)
        };
        drop(garbage);
        Ok(())
    }
}
