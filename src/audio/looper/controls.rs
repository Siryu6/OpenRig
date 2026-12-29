//! What the looper buttons do: record, play, overdub, undo, redo, multiply,
//! tracks, settings. The transport keys act on the selected track.

use super::*;

impl Looper {
    /// Start recording a new loop on the selected track (erases the one it
    /// has), after a bar of clicks with the count-in, or on the first note
    /// played with First note (which goes before the count-in). During the
    /// count-in or while armed, cancels it.
    ///
    /// Over loops already playing, it starts at once (or on the next bar
    /// line when quantizing or with the count-in); a track recording
    /// elsewhere is ended first, an overdub elsewhere plays on.
    pub fn record(&mut self) {
        let i = self.selected;
        match self.tracks[i].state {
            LooperState::CountIn => return self.cancel_count_in(i),
            LooperState::Armed => return self.cancel_armed(i),
            LooperState::Cued if self.tracks[i].cue == LooperState::Recording => {
                return self.clear_track(i)
            }
            _ => {}
        }
        if !self.release_writer(i) {
            return;
        }
        self.clear_track(i);
        let frames = self.take_layer();
        self.tracks[i].layers.push(Layer { frames, length: 0 });
        self.end_at = None;
        self.half_speed = false;
        self.fraction = 0.0;
        self.record_wave = [0.0; RECORD_POINTS];
        self.armed_frames = 0;
        self.count = 0;
        if self.base == 0 {
            // The first loop: its tempo and bars are those of every loop
            self.beat_length = beat_samples(self.sample_rate, self.bpm);
            self.bar_length = self.beat_length * self.settings.beats_per_bar as usize;
            // A fixed length ends the recording by itself (from its first
            // frame, after the count-in), then the loop plays
            let bars = fitting_bars(self.settings.length_bars, self.bar_length, self.max_samples);
            if bars > 0 {
                self.end_at = Some(bars as usize * self.bar_length);
                self.after_end = LooperState::Playing;
            }
            self.click_beat = usize::MAX;
        }
        let running = self.running_except(i);
        if self.settings.first_note {
            self.tracks[i].state = LooperState::Armed;
        } else if running && (self.settings.count_in || self.quantizing()) {
            let track = &mut self.tracks[i];
            track.cue = LooperState::Recording;
            track.state = LooperState::Cued;
        } else if !running && self.settings.count_in {
            self.start_count_in(i, LooperState::Recording);
        } else if running {
            self.begin_recording(i, self.grid, self.grid);
        } else {
            self.click_beat = usize::MAX;
            self.begin_recording(i, 0, 0);
        }
    }

    /// Make room for track `i` to write: a track recording elsewhere ends
    /// (and plays), an overdub elsewhere plays on, a count-in or a cue to
    /// record elsewhere is cancelled. False when the other track still
    /// records (up to the end of its bar): only one writes at a time.
    fn release_writer(&mut self, i: usize) -> bool {
        let Some(w) = self.writer().filter(|&w| w != i) else {
            return true;
        };
        let track = &mut self.tracks[w];
        match track.state {
            LooperState::Recording => self.end_recording(w, LooperState::Playing),
            LooperState::Overdubbing => track.state = LooperState::Playing,
            LooperState::CountIn => self.cancel_count_in(w),
            LooperState::Armed => self.cancel_armed(w),
            LooperState::Cued if track.cue == LooperState::Recording => self.clear_track(w),
            LooperState::Cued => track.cue = LooperState::Playing,
            _ => {}
        }
        self.writer().is_none_or(|w| w == i)
    }

    /// End the recording of track `i`, then go to `next` (playing, stopped
    /// or overdubbing). Quantized, it ends at the end of the bar (of the
    /// first loop, for the others): now if it just crossed one, else when
    /// it is over. A later loop not quantized ends now, rounded up to whole
    /// first loops with silence. With an end already set (a fixed length,
    /// or a stop waiting for the bar line), only `next` changes.
    fn end_recording(&mut self, i: usize, next: LooperState) {
        if next == LooperState::Overdubbing && self.spare.is_none() {
            // Normally prepared by `control`: the audio thread takes it
            self.spare = Some(new_layer(self.max_samples));
        }
        if self.end_at.is_some() {
            self.after_end = next;
            return;
        }
        let recorded = self.tracks[i].playhead;
        let end = if self.base > 0 {
            quantized_length(recorded, self.base, self.snap_samples()).min(self.record_limit())
        } else if self.quantizing() {
            quantized_length(recorded, self.bar_length, self.snap_samples())
                .min(self.record_limit())
        } else {
            recorded
        };
        if end <= recorded || (self.base > 0 && !self.quantizing()) {
            self.close_loop(i, end, next);
        } else {
            self.end_at = Some(end);
            self.after_end = next;
        }
    }

    /// The recording of track `i` becomes a loop of `length` samples. Runs
    /// on the audio thread too: no allocation.
    pub(super) fn close_loop(&mut self, i: usize, length: usize, next: LooperState) {
        self.end_at = None;
        let first = self.base == 0;
        let track = &mut self.tracks[i];
        track.length = length;
        if let Some(layer) = track.layers.first_mut() {
            layer.length = length;
        }
        // The overview, from the recording's
        let points = (length * RECORD_POINTS)
            .div_ceil(self.max_samples.max(1))
            .clamp(1, RECORD_POINTS);
        regroup(&self.record_wave[..points], &mut track.wave);
        track.wave_point = usize::MAX;
        self.wave_version += 1;
        // Ended on a bar line already behind: the loop goes on from there;
        // ended before its end (silence up to it): it plays on as it was
        let playhead = track.playhead;
        track.playhead = if playhead < length {
            playhead
        } else if playhead - length < length {
            playhead - length
        } else {
            0
        };
        track.state = match next {
            _ if length == 0 => LooperState::Stopped,
            LooperState::Overdubbing => LooperState::Overdubbing,
            LooperState::Stopped => LooperState::Stopped,
            _ => LooperState::Playing,
        };
        if track.state == LooperState::Stopped {
            track.playhead = 0;
        }
        let playhead = track.playhead;
        if track.state == LooperState::Overdubbing {
            self.push_overdub_layer(i);
        }
        if first && length > 0 {
            self.base = length;
            self.grid = playhead;
            self.click_beat = usize::MAX;
        }
    }

    /// Track `i` starts as `then` (playing or overdubbing) from the start of
    /// its loop: at once when no other loop runs, else with them on the
    /// start of the next base. On the audio thread: no allocation.
    fn start(&mut self, i: usize, then: LooperState) {
        // With loops running, or a count-in that sets the start
        let counting = self.track_in(LooperState::CountIn).is_some_and(|c| c != i);
        if self.running_except(i) || counting {
            let track = &mut self.tracks[i];
            track.cue = then;
            track.state = LooperState::Cued;
            return;
        }
        self.grid = 0;
        self.fraction = 0.0;
        self.click_beat = usize::MAX;
        let track = &mut self.tracks[i];
        // Started again while fading out: in again from silence
        track.gain = if track.stopping {
            0.0
        } else {
            track.target_gain()
        };
        track.stopping = false;
        track.playhead = 0;
        track.state = then;
        if then == LooperState::Overdubbing {
            self.push_overdub_layer(i);
        }
    }

    /// Play the selected loop (at once: no count-in, the loop is its own
    /// guide; with the others on the start of the next base when they
    /// play). While recording, this closes the loop (at the end of the bar
    /// when quantizing); while overdubbing, it keeps the overdub and
    /// continues. During the count-in, cancels it. Pressed again while it
    /// plays, every other loop starts too.
    pub fn play(&mut self) {
        let i = self.selected;
        let track = &mut self.tracks[i];
        match track.state {
            LooperState::CountIn => self.cancel_count_in(i),
            LooperState::Armed => self.cancel_armed(i),
            LooperState::Cued if track.cue == LooperState::Recording => self.clear_track(i),
            LooperState::Cued => track.cue = LooperState::Playing,
            LooperState::Recording => self.end_recording(i, LooperState::Playing),
            LooperState::Overdubbing => track.state = LooperState::Playing,
            LooperState::Playing => self.play_all(),
            LooperState::Stopped if track.length > 0 => self.start(i, LooperState::Playing),
            LooperState::Stopped => {}
        }
    }

    /// Start every stopped loop with those playing
    fn play_all(&mut self) {
        for i in 0..TRACKS {
            let track = &self.tracks[i];
            if track.state == LooperState::Stopped && track.length > 0 {
                self.start(i, LooperState::Playing);
            }
        }
    }

    /// Stop the selected loop (it fades out). Pressed again on a stopped
    /// loop, every loop stops.
    pub fn stop(&mut self) {
        let i = self.selected;
        let track = &mut self.tracks[i];
        match track.state {
            LooperState::Stopped => self.stop_all(),
            LooperState::Cued if track.cue != LooperState::Recording => {
                track.state = LooperState::Stopped
            }
            _ => self.stop_track(i),
        }
    }

    fn stop_track(&mut self, i: usize) {
        let track = &mut self.tracks[i];
        match track.state {
            LooperState::CountIn => self.cancel_count_in(i),
            LooperState::Armed => self.cancel_armed(i),
            LooperState::Cued if track.cue == LooperState::Recording => self.clear_track(i),
            LooperState::Recording => self.end_recording(i, LooperState::Stopped),
            LooperState::Stopped => {}
            _ => {
                track.stopping = track.sounding() && track.gain > 0.0;
                track.state = LooperState::Stopped;
                if !track.stopping {
                    track.playhead = 0;
                }
            }
        }
    }

    fn stop_all(&mut self) {
        for i in 0..TRACKS {
            self.stop_track(i);
        }
    }

    /// Any transport key while armed cancels: nothing was recorded
    pub(super) fn cancel_armed(&mut self, i: usize) {
        self.clear_track(i);
    }

    /// Record a new layer on top of the selected loop, without moving the
    /// playhead (from a stop, after a bar of clicks with the count-in, or
    /// on the start of the next base when other loops play). Overdubs are
    /// recorded at full speed: at half speed, the loops go back to it.
    pub fn overdub(&mut self) {
        let i = self.selected;
        let track = &self.tracks[i];
        match track.state {
            LooperState::CountIn => return self.cancel_count_in(i),
            LooperState::Armed => return self.cancel_armed(i),
            LooperState::Recording => return self.end_recording(i, LooperState::Overdubbing),
            LooperState::Overdubbing => return,
            LooperState::Cued if track.cue == LooperState::Recording => return,
            _ if track.length == 0 => return,
            _ => {}
        }
        if !self.release_writer(i) {
            return;
        }
        // A new overdub: what was undone cannot come back
        let track = &mut self.tracks[i];
        self.garbage.append(&mut track.undone);
        self.set_half_speed(false);
        // The audio thread takes the layer: it must be ready (normally
        // prepared by `control`)
        if self.overdub_layer_needed().is_some() && self.spare.is_none() {
            self.overdub_spare = Some(new_layer(self.longest()));
        }
        if self.tracks[i].layers.len() == self.max_layers {
            self.unfold_last(i);
        }
        let count_in = !self.running_except(i) && self.settings.count_in;
        let track = &mut self.tracks[i];
        match track.state {
            LooperState::Playing => {
                self.push_overdub_layer(i);
                self.tracks[i].state = LooperState::Overdubbing;
            }
            LooperState::Cued => track.cue = LooperState::Overdubbing,
            _ if count_in => {
                track.stopping = false;
                track.playhead = 0;
                self.start_count_in(i, LooperState::Overdubbing);
            }
            _ => self.start(i, LooperState::Overdubbing),
        }
    }

    /// With all layers used, the overdub goes into the last one: its
    /// repeats are written out over the whole loop, to be recorded on one by
    /// one. A layer too short for the loop (made before a multiply) moves to
    /// the overdub spare first.
    fn unfold_last(&mut self, i: usize) {
        let length = self.tracks[i].length;
        let short = self.tracks[i]
            .layers
            .last()
            .is_some_and(|last| last.frames.len() < 2 * length);
        if short {
            let mut frames = match self.overdub_spare.take() {
                Some(frames) if frames.len() >= 2 * length => frames,
                _ => new_layer(length),
            };
            if let Some(last) = self.tracks[i].layers.last_mut() {
                let kept = 2 * last.length.min(length);
                if let (Some(to), Some(from)) = (frames.get_mut(..kept), last.frames.get(..kept)) {
                    to.copy_from_slice(from);
                }
                std::mem::swap(&mut last.frames, &mut frames);
            }
            self.garbage.push(Layer { frames, length: 0 });
        }
        if let Some(last) = self.tracks[i].layers.last_mut() {
            last.unfold(length);
        }
    }

    /// Single-button control (footswitch) of the selected track:
    /// stopped → (count-in →) record → play → overdub → play → ...
    /// During a count-in, cancels it.
    pub fn cycle(&mut self) {
        let track = self.track();
        match track.state {
            LooperState::Stopped if track.length == 0 => self.record(),
            LooperState::CountIn => self.cancel_count_in(self.selected),
            LooperState::Armed => self.cancel_armed(self.selected),
            LooperState::Stopped
            | LooperState::Recording
            | LooperState::Overdubbing
            | LooperState::Cued => self.play(),
            LooperState::Playing => self.overdub(),
        }
    }

    /// Take the last overdub of the selected loop off; Redo can put it
    /// back. Nothing during a count-in: nothing has been played yet, and the
    /// layers there were made before it (Stop cancels a count-in, as on a
    /// Boss RC)
    pub fn undo(&mut self) {
        let track = &mut self.tracks[self.selected];
        if track.recording() || track.state == LooperState::CountIn {
            return;
        }
        match track.state {
            LooperState::Overdubbing => track.state = LooperState::Playing,
            LooperState::Cued => track.cue = LooperState::Playing,
            _ => {}
        }
        if track.layers.len() > 1 {
            track.undone.extend(track.layers.pop());
            self.loop_id += 1;
        }
    }

    /// An undone overdub of the selected loop can be put back (see
    /// [`Looper::redo`])
    pub fn can_redo(&self) -> bool {
        let track = self.track();
        !track.undone.is_empty()
            && track.length > 0
            && !track.recording()
            && track.state != LooperState::CountIn
    }

    /// Put the last undone overdub back, as it was. Overdubbing goes on
    /// playing (as Undo does).
    pub fn redo(&mut self) {
        if !self.can_redo() || self.track().layers.len() >= self.max_layers {
            return;
        }
        let track = &mut self.tracks[self.selected];
        match track.state {
            LooperState::Overdubbing => track.state = LooperState::Playing,
            LooperState::Cued => track.cue = LooperState::Playing,
            _ => {}
        }
        track.layers.extend(track.undone.pop());
        self.loop_id += 1;
    }

    /// Erase the selected loop
    /// Erase the selected track; on an empty one, every track
    pub fn clear(&mut self) {
        let track = &self.tracks[self.selected];
        if track.length > 0 || track.state != LooperState::Stopped {
            self.clear_track(self.selected);
        } else {
            for i in 0..TRACKS {
                self.clear_track(i);
            }
        }
    }

    /// Erase loop `i`; with every loop empty, the next one recorded sets
    /// the base again
    pub(super) fn clear_track(&mut self, i: usize) {
        let track = &mut self.tracks[i];
        if track.recording() || track.state == LooperState::CountIn {
            self.count = 0;
            self.end_at = None;
        }
        self.garbage.append(&mut track.layers);
        self.garbage.append(&mut track.undone);
        track.length = 0;
        track.playhead = 0;
        track.stopping = false;
        track.gain = track.target_gain();
        track.state = LooperState::Stopped;
        track.wave = [0.0; WAVE_POINTS];
        track.wave_point = usize::MAX;
        self.wave_version += 1;
        self.loop_id += 1;
        // Every track empty, none about to be recorded over the length set
        if self
            .tracks
            .iter()
            .all(|t| t.length == 0 && t.state == LooperState::Stopped)
        {
            self.base = 0;
            self.grid = 0;
            self.fraction = 0.0;
            self.half_speed = false;
            self.click_beat = usize::MAX;
        }
    }

    /// Repeat the selected loop `times` times: overdubs then span the
    /// longer loop. Instant (the layers repeat, nothing is copied); an
    /// overdub running is kept and the loop plays on. False when there is
    /// no loop yet or the result would not fit the buffer.
    pub fn multiply(&mut self, times: usize) -> bool {
        let track = self.track();
        if times < 2
            || track.length == 0
            || track.recording()
            || track.state == LooperState::CountIn
        {
            return false;
        }
        let Some(length) = track
            .length
            .checked_mul(times)
            .filter(|&length| length <= self.max_samples)
        else {
            return false;
        };
        let track = &mut self.tracks[self.selected];
        if track.state == LooperState::Overdubbing {
            track.state = LooperState::Playing;
        }
        track.length = length;
        self.loop_id += 1;
        // The overview repeats too
        let tiled: Vec<f32> = (0..times).flat_map(|_| track.wave).collect();
        regroup(&tiled, &mut track.wave);
        track.wave_point = usize::MAX;
        self.wave_version += 1;
        true
    }

    /// Play the loops at half speed (an octave down) or back at full speed.
    /// Overdubbing goes on playing: overdubs are recorded at full speed.
    /// Refused while a loop is recorded over the others: it would lose the
    /// grid.
    pub fn set_half_speed(&mut self, half: bool) {
        if half {
            if self.base > 0 && self.tracks.iter().any(Track::recording) {
                return;
            }
            for track in &mut self.tracks {
                if track.state == LooperState::Overdubbing {
                    track.state = LooperState::Playing;
                }
            }
        }
        self.half_speed = half;
        if !half {
            self.fraction = 0.0;
        }
    }

    pub fn half_speed(&self) -> bool {
        self.half_speed
    }

    /// Level of the selected track
    pub fn set_level(&mut self, level: f32) {
        if level.is_finite() {
            self.tracks[self.selected].level = level.clamp(0.0, 2.0);
        }
    }

    /// Select track `track` (from 0; past the last, the last)
    pub fn select(&mut self, track: usize) {
        self.selected = track.min(TRACKS - 1);
    }

    /// Select the next track (forward) or the previous one, around
    pub fn select_next(&mut self, forward: bool) {
        let step = if forward { 1 } else { TRACKS - 1 };
        self.selected = (self.selected + step) % TRACKS;
    }

    /// Mute or unmute track `track` (from 0): it keeps playing, silent,
    /// after a short fade
    pub fn set_muted(&mut self, track: usize, muted: bool) {
        if let Some(track) = self.tracks.get_mut(track) {
            track.muted = muted;
        }
    }

    pub fn muted(&self, track: usize) -> bool {
        self.tracks.get(track).is_some_and(|t| t.muted)
    }

    /// Tempo of the next first recording (the loops keep their own)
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
