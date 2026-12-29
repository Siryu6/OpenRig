//! What the looper buttons do: record, play, overdub, undo, redo, multiply,
//! settings

use super::*;

impl Looper {
    /// Start recording a new loop (erases the current one), after a bar of
    /// clicks with the count-in, or on the first note played with First
    /// note (which goes before the count-in). During the count-in or while
    /// armed, cancels it.
    pub fn record(&mut self) {
        match self.state {
            LooperState::CountIn => return self.cancel_count_in(),
            LooperState::Armed => return self.cancel_armed(),
            _ => {}
        }
        self.garbage.append(&mut self.layers);
        self.garbage.append(&mut self.undone);
        let frames = self.take_layer();
        self.layers.push(Layer { frames, length: 0 });
        self.loop_length = 0;
        self.playhead = 0;
        self.fraction = 0.0;
        self.half_speed = false;
        self.end_at = None;
        self.beat_length = beat_samples(self.sample_rate, self.bpm);
        self.bar_length = self.beat_length * self.settings.beats_per_bar as usize;
        // A fixed length ends the recording by itself (from its first frame,
        // after the count-in), then the loop plays
        let bars = fitting_bars(self.settings.length_bars, self.bar_length, self.max_samples);
        if bars > 0 {
            self.end_at = Some(bars as usize * self.bar_length);
            self.after_end = LooperState::Playing;
        }
        self.click_beat = usize::MAX;
        self.record_wave = [0.0; RECORD_POINTS];
        self.wave = [0.0; WAVE_POINTS];
        self.wave_version += 1;
        self.loop_id += 1;
        if self.settings.first_note {
            self.armed_frames = 0;
            self.count = 0;
            self.state = LooperState::Armed;
        } else if self.settings.count_in {
            self.start_count_in(LooperState::Recording);
        } else {
            self.count = 0;
            self.state = LooperState::Recording;
        }
    }

    /// End the first recording, then go to `next` (playing, stopped or
    /// overdubbing). Quantized, it ends at the end of the bar: now if it
    /// just crossed a bar line, else when the bar is over. With an end
    /// already set (a fixed length, or a stop waiting for the bar line),
    /// only `next` changes: the recording keeps its length.
    fn end_recording(&mut self, next: LooperState) {
        if next == LooperState::Overdubbing && self.spare.is_none() {
            // Normally prepared by `control`: the audio thread takes it
            self.spare = Some(new_layer(self.max_samples));
        }
        if self.end_at.is_some() {
            self.after_end = next;
            return;
        }
        let recorded = self.playhead;
        let end = if self.quantizing() {
            quantized_length(recorded, self.bar_length, self.snap_samples())
                .min(self.record_limit())
        } else {
            recorded
        };
        if end <= recorded {
            self.close_loop(end, next);
        } else {
            self.end_at = Some(end);
            self.after_end = next;
        }
    }

    /// The first recording becomes a loop of `length` samples. Runs on the
    /// audio thread too: no allocation.
    pub(super) fn close_loop(&mut self, length: usize, next: LooperState) {
        self.end_at = None;
        self.loop_length = length;
        if let Some(first) = self.layers.first_mut() {
            first.length = length;
        }
        // The overview, from the recording's
        let points = (length * RECORD_POINTS)
            .div_ceil(self.max_samples.max(1))
            .clamp(1, RECORD_POINTS);
        regroup(&self.record_wave[..points], &mut self.wave);
        self.wave_point = usize::MAX;
        self.wave_version += 1;
        // Ended on a bar line already behind: the loop goes on from there
        let over = self.playhead.saturating_sub(length);
        self.playhead = if over < length { over } else { 0 };
        self.state = match next {
            _ if length == 0 => LooperState::Stopped,
            LooperState::Overdubbing => {
                self.push_overdub_layer();
                LooperState::Overdubbing
            }
            LooperState::Stopped => LooperState::Stopped,
            _ => LooperState::Playing,
        };
        if self.state == LooperState::Stopped {
            self.playhead = 0;
        }
        self.click_beat = usize::MAX;
    }

    /// Play the loop (at once: no count-in, the loop is its own guide).
    /// While recording, this closes the loop (at the end of the bar when
    /// quantizing); while overdubbing, it keeps the overdub and continues.
    /// During the count-in, cancels it.
    pub fn play(&mut self) {
        match self.state {
            LooperState::CountIn => self.cancel_count_in(),
            LooperState::Armed => self.cancel_armed(),
            LooperState::Recording => self.end_recording(LooperState::Playing),
            LooperState::Overdubbing => self.state = LooperState::Playing,
            LooperState::Stopped if self.loop_length > 0 => {
                self.playhead = 0;
                self.fraction = 0.0;
                self.click_beat = usize::MAX;
                self.state = LooperState::Playing;
            }
            _ => {}
        }
    }

    pub fn stop(&mut self) {
        match self.state {
            LooperState::CountIn => self.cancel_count_in(),
            LooperState::Armed => self.cancel_armed(),
            LooperState::Recording => self.end_recording(LooperState::Stopped),
            _ => {
                self.state = LooperState::Stopped;
                self.playhead = 0;
                self.fraction = 0.0;
            }
        }
    }

    /// Record a new layer on top of the loop, without moving the playhead
    /// (from a stop, after a bar of clicks with the count-in). Overdubs are
    /// recorded at full speed: at half speed, the loop goes back to it.
    pub fn overdub(&mut self) {
        match self.state {
            LooperState::CountIn => self.cancel_count_in(),
            LooperState::Armed => self.cancel_armed(),
            LooperState::Recording => self.end_recording(LooperState::Overdubbing),
            LooperState::Overdubbing => {}
            _ if self.loop_length == 0 => {}
            _ => {
                // A new overdub: what was undone cannot come back
                self.garbage.append(&mut self.undone);
                self.set_half_speed(false);
                // The audio thread takes the layer: it must be ready
                // (normally prepared by `control`)
                if self.overdub_layer_needed().is_some() && self.spare.is_none() {
                    self.overdub_spare = Some(new_layer(self.loop_length));
                }
                if self.layers.len() == self.max_layers {
                    self.unfold_last();
                }
                if self.state == LooperState::Stopped && self.settings.count_in {
                    self.playhead = 0;
                    self.start_count_in(LooperState::Overdubbing);
                    return;
                }
                if self.state == LooperState::Stopped {
                    self.click_beat = usize::MAX;
                }
                self.push_overdub_layer();
                self.state = LooperState::Overdubbing;
            }
        }
    }

    /// With all layers used, the overdub goes into the last one: its
    /// repeats are written out over the whole loop, to be recorded on one by
    /// one. A layer too short for the loop (made before a multiply) moves to
    /// the overdub spare first.
    fn unfold_last(&mut self) {
        let length = self.loop_length;
        let short = self
            .layers
            .last()
            .is_some_and(|last| last.frames.len() < 2 * length);
        if short {
            let mut frames = match self.overdub_spare.take() {
                Some(frames) if frames.len() >= 2 * length => frames,
                _ => new_layer(length),
            };
            if let Some(last) = self.layers.last_mut() {
                let kept = 2 * last.length.min(length);
                if let (Some(to), Some(from)) = (frames.get_mut(..kept), last.frames.get(..kept)) {
                    to.copy_from_slice(from);
                }
                std::mem::swap(&mut last.frames, &mut frames);
            }
            self.garbage.push(Layer { frames, length: 0 });
        }
        if let Some(last) = self.layers.last_mut() {
            last.unfold(length);
        }
    }

    /// Single-button control (footswitch):
    /// stopped → (count-in →) record → play → overdub → play → ...
    /// During a count-in, cancels it.
    pub fn cycle(&mut self) {
        match self.state {
            LooperState::Stopped if self.loop_length == 0 => self.record(),
            LooperState::CountIn => self.cancel_count_in(),
            LooperState::Armed => self.cancel_armed(),
            LooperState::Stopped | LooperState::Recording | LooperState::Overdubbing => self.play(),
            LooperState::Playing => self.overdub(),
        }
    }

    /// Take the last overdub layer off; Redo can put it back. Nothing
    /// during a count-in: nothing has been played yet, and the layers there
    /// were made before it (Stop cancels a count-in, as on a Boss RC)
    pub fn undo(&mut self) {
        if matches!(self.state, LooperState::CountIn | LooperState::Armed) {
            return;
        }
        if self.state == LooperState::Overdubbing {
            self.state = LooperState::Playing;
        }
        if self.layers.len() > 1 {
            self.undone.extend(self.layers.pop());
            self.loop_id += 1;
        }
    }

    /// An undone overdub can be put back (see [`Looper::redo`])
    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
            && self.loop_length > 0
            && !matches!(
                self.state,
                LooperState::Armed | LooperState::CountIn | LooperState::Recording
            )
    }

    /// Put the last undone overdub back, as it was. Overdubbing goes on
    /// playing (as Undo does).
    pub fn redo(&mut self) {
        if !self.can_redo() || self.layers.len() >= self.max_layers {
            return;
        }
        if self.state == LooperState::Overdubbing {
            self.state = LooperState::Playing;
        }
        self.layers.extend(self.undone.pop());
        self.loop_id += 1;
    }

    /// Erase the loop
    pub fn clear(&mut self) {
        self.garbage.append(&mut self.layers);
        self.garbage.append(&mut self.undone);
        self.loop_length = 0;
        self.playhead = 0;
        self.fraction = 0.0;
        self.half_speed = false;
        self.count = 0;
        self.end_at = None;
        self.click_beat = usize::MAX;
        self.wave = [0.0; WAVE_POINTS];
        self.wave_version += 1;
        self.loop_id += 1;
        self.state = LooperState::Stopped;
    }

    /// Repeat the loop `times` times: overdubs then span the longer loop.
    /// Instant (the layers repeat, nothing is copied); an overdub running
    /// is kept and the loop plays on. False when there is no loop yet or the
    /// result would not fit the buffer.
    pub fn multiply(&mut self, times: usize) -> bool {
        if times < 2
            || self.loop_length == 0
            || matches!(self.state, LooperState::CountIn | LooperState::Recording)
        {
            return false;
        }
        let Some(length) = self
            .loop_length
            .checked_mul(times)
            .filter(|&length| length <= self.max_samples)
        else {
            return false;
        };
        if self.state == LooperState::Overdubbing {
            self.state = LooperState::Playing;
        }
        self.loop_length = length;
        self.loop_id += 1;
        // The overview repeats too
        let tiled: Vec<f32> = (0..times).flat_map(|_| self.wave).collect();
        regroup(&tiled, &mut self.wave);
        self.wave_point = usize::MAX;
        self.wave_version += 1;
        true
    }

    /// Play the loop at half speed (an octave down) or back at full speed.
    /// Overdubbing goes on playing: overdubs are recorded at full speed.
    pub fn set_half_speed(&mut self, half: bool) {
        if half && self.state == LooperState::Overdubbing {
            self.state = LooperState::Playing;
        }
        self.half_speed = half;
        if !half {
            self.fraction = 0.0;
        }
    }

    pub fn half_speed(&self) -> bool {
        self.half_speed
    }

    pub fn set_level(&mut self, level: f32) {
        if level.is_finite() {
            self.level = level.clamp(0.0, 2.0);
        }
    }

    /// Tempo of the next recording (the current loop keeps its own)
    pub fn set_tempo(&mut self, bpm: f32) {
        self.bpm = crate::state::tempo::clamp_bpm(bpm);
    }

    pub fn settings(&self) -> LooperSettings {
        self.settings
    }

    /// Settings for the next recording (and the click, at once)
    pub fn set_settings(&mut self, settings: LooperSettings) {
        self.settings = settings.clamped();
        self.publish();
    }
}
