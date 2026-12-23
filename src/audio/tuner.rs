//! Guitar tuner: pitch detection by autocorrelation

/// Below the lowest string of an 8-string in drop E or of a bass (E1, 41 Hz),
/// so that 7-strings in drop A (A1, 55 Hz) are covered too
const MIN_FREQ: f32 = 38.0;
const MAX_FREQ: f32 = 1200.0; // High harmonics
/// Detection works on the signal decimated by this factor: plenty for
/// frequencies below MAX_FREQ, and four times cheaper
const DECIMATION: usize = 2;

// Note names for chromatic scale
const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

#[derive(Debug, Clone)]
pub struct TunerResult {
    pub frequency: f32,
    pub note_name: &'static str,
    pub octave: i32,
    pub cents: f32,
    pub is_tuned: bool,
}

impl Default for TunerResult {
    fn default() -> Self {
        Self {
            frequency: 440.0,
            note_name: "A",
            octave: 4,
            cents: 0.0,
            is_tuned: false,
        }
    }
}

/// What the tuner shows, sent about twenty times a second while it runs
#[derive(Debug, Clone)]
pub enum TunerDisplay {
    /// A string sounds: its note, the last one measured while it rings out
    Note(TunerResult),
    /// Nothing above the noise: "Play a string"
    Silent,
}

/// Pitch analyses per second
const DETECT_RATE: f32 = 20.0;
/// Quietest signal the tuner reacts to (mean power, -90 dBFS RMS), against
/// digital silence: what counts is the level over the noise floor, so that
/// a quiet input (Pisound, an interface with its gain low) works as well as
/// a hot one
const MIN_POWER: f32 = 1e-9;
/// A note starts this far above the noise floor (power ratio, 12 dB)...
const ONSET_ABOVE_FLOOR: f32 = 16.0;
/// ...and is shown until the string falls to this (6 dB): real silence
const RELEASE_ABOVE_FLOOR: f32 = 4.0;
/// How fast the noise floor follows a steady signal up, in dB per second
/// (it follows it down at once): a string dies out faster than that and
/// stays above it, a louder noise becomes the floor in a few seconds
const FLOOR_RISE_DB_PER_SECOND: f32 = 1.0;
/// Cutoff of the low-pass in front of the analysis: everything the pitch
/// is read from is below MAX_FREQ, and most of an input's hiss above it
const LOWPASS_HZ: f32 = 1500.0;
/// Lowest correlation read as a pitch
const MIN_CORRELATION: f32 = 0.5;

/// What the tuner keeps from one session to the next
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TunerSettings {
    /// Silence the outputs while the tuner is open
    pub mute: bool,
    /// Frequency of A4, 430–450 Hz
    pub reference_pitch: f32,
}

impl Default for TunerSettings {
    /// Muted, like most stage tuners
    fn default() -> Self {
        Self {
            mute: true,
            reference_pitch: 440.0,
        }
    }
}

pub struct Tuner {
    sample_rate: f32,
    /// Last samples at full rate, low-passed (ring buffer), long enough for
    /// two periods of the lowest note whatever the JACK buffer size
    input_buffer: Vec<f32>,
    /// Two one-pole low-pass stages: coefficient and state
    lowpass: f32,
    lowpass_state: [f32; 2],
    buffer_index: usize,
    /// Decimated window in time order and correlation per period, both
    /// pre-allocated (detection runs in the audio callback)
    window: Vec<f32>,
    correlation: Vec<f32>,
    // Tuning reference (A4 frequency)
    reference_pitch: f32,
    /// The Mute switch: silence the outputs while the tuner is open
    mute_enabled: bool,
    /// The tuner is open: pitch detection runs (it is costly), and the
    /// outputs are silent if the Mute switch is on
    active: bool,
    samples_since_detect: usize,
    /// Level of the input between notes (mean power), followed down at once
    /// and up slowly; the level heard first when the tuner starts, so that
    /// steady hum is never read as a note
    noise_floor: Option<f32>,
    /// The note shown while the string rings, kept through the analyses
    /// that find no clear pitch (attack, end of the decay)
    note: Option<TunerResult>,
    /// A string sounds (above the floor, with hysteresis)
    sounding: bool,
}

impl Tuner {
    pub fn new(sample_rate: f32) -> Self {
        let max_period = (sample_rate / MIN_FREQ) as usize;
        let length = (2 * max_period).next_power_of_two();

        Self {
            sample_rate,
            input_buffer: vec![0.0; length],
            lowpass: 1.0 - (-2.0 * std::f32::consts::PI * LOWPASS_HZ / sample_rate).exp(),
            lowpass_state: [0.0; 2],
            buffer_index: 0,
            window: vec![0.0; length / DECIMATION],
            correlation: vec![0.0; max_period / DECIMATION + 2],
            reference_pitch: TunerSettings::default().reference_pitch,
            mute_enabled: TunerSettings::default().mute,
            active: false,
            samples_since_detect: 0,
            noise_floor: None,
            note: None,
            sounding: false,
        }
    }

    /// The same tuner at another sample rate: its settings, and whether it
    /// is open, carry over
    pub fn with_sample_rate(&self, sample_rate: f32) -> Self {
        let mut tuner = Self::new(sample_rate);
        tuner.set_settings(self.settings());
        tuner.active = self.active;
        tuner
    }

    pub fn settings(&self) -> TunerSettings {
        TunerSettings {
            mute: self.mute_enabled,
            reference_pitch: self.reference_pitch,
        }
    }

    pub fn set_settings(&mut self, settings: TunerSettings) {
        self.set_mute(settings.mute);
        self.set_reference_pitch(settings.reference_pitch);
    }

    /// Open or close the tuner: pitch detection, and the mute, only run
    /// while it is shown
    pub fn set_active(&mut self, active: bool) {
        if active != self.active {
            self.samples_since_detect = 0;
            self.noise_floor = None;
            self.note = None;
            self.sounding = false;
        }
        self.active = active;
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Process audio: the input passes to `output`, or silence while the
    /// tuner mutes
    pub fn process_with_mute(&mut self, input: &[f32], output: &mut [f32]) -> Option<TunerDisplay> {
        let result = self.process(input);

        if self.mutes() {
            output.fill(0.0);
        } else {
            // Pass through
            for (out, sample) in output.iter_mut().zip(input) {
                *out = *sample;
            }
        }

        result
    }

    /// The Mute switch: silence the outputs while the tuner is open
    pub fn set_mute(&mut self, enabled: bool) {
        self.mute_enabled = enabled;
    }

    /// The outputs are silent now: the tuner is open with Mute on
    pub fn mutes(&self) -> bool {
        self.mute_enabled && self.active
    }

    /// Set reference pitch (default 440 Hz for A4)
    pub fn set_reference_pitch(&mut self, frequency: f32) {
        self.reference_pitch = frequency.clamp(430.0, 450.0);
    }

    /// Get reference pitch
    pub fn reference_pitch(&self) -> f32 {
        self.reference_pitch
    }

    /// Process audio samples; about twenty times a second (while active),
    /// what the tuner shows
    ///
    /// Like a stage tuner, a note is shown from the pluck until the string
    /// has died out into the noise: the level decides whether a string
    /// sounds (relative to the noise floor, so a quiet input works as well
    /// as a hot one), the pitch analysis only updates the note shown.
    pub fn process(&mut self, samples: &[f32]) -> Option<TunerDisplay> {
        // Accumulate samples, without the hiss above the notes
        for &sample in samples {
            let [a, b] = &mut self.lowpass_state;
            *a += self.lowpass * (sample - *a);
            *b += self.lowpass * (*a - *b);
            self.input_buffer[self.buffer_index] = *b;
            self.buffer_index += 1;

            if self.buffer_index >= self.input_buffer.len() {
                self.buffer_index = 0;
            }
        }

        if !self.active {
            return None;
        }
        self.samples_since_detect += samples.len();
        if self.samples_since_detect < (self.sample_rate / DETECT_RATE) as usize {
            return None;
        }
        let hop = self.samples_since_detect;
        self.samples_since_detect = 0;

        // Level of the samples since the last analysis, against the floor
        let power = self.recent_power(hop);
        let rise = 10f32.powf(FLOOR_RISE_DB_PER_SECOND * hop as f32 / self.sample_rate / 10.0);
        let floor = self
            .noise_floor
            .map_or(power, |floor| (floor * rise).min(power));
        self.noise_floor = Some(floor);
        let above = if self.sounding {
            RELEASE_ABOVE_FLOOR
        } else {
            ONSET_ABOVE_FLOOR
        };
        let started = !self.sounding;
        self.sounding = power > MIN_POWER.max(floor * above);
        if !self.sounding {
            self.note = None;
            return Some(TunerDisplay::Silent);
        }

        // The analysis that hears the pluck holds the silence before it and
        // may be only a few periods of the attack: the note is read from the
        // next one, 50 ms later
        if started {
            return Some(TunerDisplay::Silent);
        }
        if let Some(frequency) = self.detect_pitch() {
            let (note_name, octave, cents) = self.frequency_to_note(frequency);
            self.note = Some(TunerResult {
                frequency,
                note_name,
                octave,
                cents,
                is_tuned: cents.abs() < 5.0,
            });
        }
        Some(match &self.note {
            Some(note) => TunerDisplay::Note(note.clone()),
            // Plucked, no clear pitch yet
            None => TunerDisplay::Silent,
        })
    }

    /// Mean power of the last `count` samples
    fn recent_power(&self, count: usize) -> f32 {
        let length = self.input_buffer.len();
        let count = count.min(length);
        let start = (self.buffer_index + length - count) % length;
        let sum: f32 = (0..count)
            .map(|j| self.input_buffer[(start + j) % length])
            .map(|v| v * v)
            .sum();
        sum / count.max(1) as f32
    }

    /// Normalised autocorrelation on the decimated window: the newest
    /// samples against the same length one period earlier, so that a note
    /// reads as soon as a few periods of it are in
    fn detect_pitch(&mut self) -> Option<f32> {
        // Unwrap the ring buffer (oldest sample first) while decimating
        let length = self.input_buffer.len();
        for (j, out) in self.window.iter_mut().enumerate() {
            let i = (self.buffer_index + j * DECIMATION) % length;
            *out = 0.5 * (self.input_buffer[i] + self.input_buffer[(i + 1) % length]);
        }
        let x = &self.window;

        let rate = self.sample_rate / DECIMATION as f32;
        let min_period = ((rate / MAX_FREQ) as usize).max(2);
        let max_period = self.correlation.len().saturating_sub(2);
        // Too few samples for its range of periods (a very low sample rate)
        if min_period > max_period || x.len() <= max_period + 1 {
            return None;
        }
        // Every period is compared over the same number of samples: the
        // newest `n` against the `n` ending `period` samples earlier
        let start = max_period + 1;
        let n = x.len() - start;
        let newest = &x[start..];
        let head: f32 = newest.iter().map(|&v| v * v).sum();
        let first = min_period - 1;
        let mut lagged: f32 = x[start - first..start - first + n]
            .iter()
            .map(|&v| v * v)
            .sum();
        let mut best = 0.0f32;
        for period in first..=max_period + 1 {
            if period > first {
                // One sample earlier: one enters at the start, one leaves at the end
                let (new, gone) = (x[start - period], x[start - period + n]);
                lagged += new * new - gone * gone;
            }
            let dot = dot(newest, &x[start - period..start - period + n]);
            let r = dot / (head * lagged.max(0.0)).sqrt().max(f32::EPSILON);
            self.correlation[period - first] = r;
            if (min_period..=max_period).contains(&period) {
                best = best.max(r);
            }
        }
        if best < MIN_CORRELATION {
            return None;
        }

        // The first peak close to the best one: its multiples correlate as
        // well, and would read an octave too low
        let c = &self.correlation;
        let period = (min_period..=max_period).find(|&p| {
            let i = p - first;
            c[i] >= 0.9 * best && c[i] >= c[i - 1] && c[i] >= c[i + 1]
        })?;

        // Parabolic interpolation between neighbouring periods
        let i = period - first;
        let (a, b, d) = (c[i - 1], c[i], c[i + 1]);
        let curve = a - 2.0 * b + d;
        let shift = if curve < 0.0 {
            (0.5 * (a - d) / curve).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let frequency = rate / (period as f32 + shift);
        (MIN_FREQ..=MAX_FREQ)
            .contains(&frequency)
            .then_some(frequency)
    }

    /// Convert frequency to note name, octave, and cents offset
    fn frequency_to_note(&self, frequency: f32) -> (&'static str, i32, f32) {
        // Use configured reference pitch (default A4 = 440 Hz)
        const A4_MIDI: f32 = 69.0;

        // Convert to MIDI note number (fractional)
        let midi_note = 12.0 * (frequency / self.reference_pitch).log2() + A4_MIDI;

        // Round to nearest semitone
        let nearest_note = midi_note.round();
        let note_index = (nearest_note as i32).rem_euclid(12);
        let octave = (nearest_note as i32).div_euclid(12) - 1;

        // Calculate cents offset (-50 to +50)
        let cents = (midi_note - nearest_note) * 100.0;

        let note_name = NOTE_NAMES.get(note_index as usize).copied().unwrap_or("A");

        (note_name, octave, cents)
    }
}

/// Dot product of two slices of the same length. Eight running sums let the
/// compiler use SIMD (a single float sum must be added in order); this is
/// most of the tuner's work, run on the audio thread.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sums = [0.0f32; 8];
    let ((a_chunks, a_tail), (b_chunks, b_tail)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    let tail: f32 = a_tail.iter().zip(b_tail).map(|(x, y)| x * y).sum();
    for (x, y) in a_chunks.iter().zip(b_chunks) {
        for ((sum, x), y) in sums.iter_mut().zip(x).zip(y) {
            *sum += x * y;
        }
    }
    sums.iter().sum::<f32>() + tail
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_only_while_the_tuner_is_open() {
        let mut tuner = Tuner::new(48000.0);
        tuner.set_mute(true);
        let input = [0.5f32; 64];
        let mut output = [0.0f32; 64];
        // Closed: the sound goes through even with Mute on
        tuner.process_with_mute(&input, &mut output);
        assert!(!tuner.mutes());
        assert_eq!(output, input);
        // Open: silent
        tuner.set_active(true);
        tuner.process_with_mute(&input, &mut output);
        assert!(tuner.mutes());
        assert!(output.iter().all(|&s| s == 0.0));
        // Closed again: the sound comes back
        tuner.set_active(false);
        tuner.process_with_mute(&input, &mut output);
        assert_eq!(output, input);
        // Open with Mute off: it goes through
        tuner.set_mute(false);
        tuner.set_active(true);
        tuner.process_with_mute(&input, &mut output);
        assert_eq!(output, input);
    }

    #[test]
    fn settings_carry_over_a_new_sample_rate() {
        let mut tuner = Tuner::new(48000.0);
        let settings = TunerSettings {
            mute: false,
            reference_pitch: 442.0,
        };
        tuner.set_settings(settings);
        tuner.set_active(true);
        let tuner = tuner.with_sample_rate(44100.0);
        assert_eq!(tuner.settings(), settings);
        assert!(tuner.is_active());
        // A session from before the setting: muted at 440 Hz
        let old: TunerSettings = serde_json::from_str("{}").unwrap_or(settings);
        assert_eq!(old, TunerSettings::default());
        assert!(old.mute);
    }

    #[test]
    fn test_frequency_to_note() {
        let tuner = Tuner::new(48000.0);
        // A4 = 440 Hz
        let (note, octave, cents) = tuner.frequency_to_note(440.0);
        assert_eq!(note, "A");
        assert_eq!(octave, 4);
        assert!(cents.abs() < 1.0);

        // E2 = 82.41 Hz (low E string)
        let (note, octave, _) = tuner.frequency_to_note(82.41);
        assert_eq!(note, "E");
        assert_eq!(octave, 2);

        // E4 = 329.63 Hz (high E string)
        let (note, octave, _) = tuner.frequency_to_note(329.63);
        assert_eq!(note, "E");
        assert_eq!(octave, 4);
    }

    /// The note in a display, if one is shown
    fn note(display: TunerDisplay) -> Option<TunerResult> {
        match display {
            TunerDisplay::Note(result) => Some(result),
            TunerDisplay::Silent => None,
        }
    }

    #[test]
    fn detects_a_sine_only_when_active() {
        let mut tuner = Tuner::new(48000.0);
        // Silence first: the tuner takes the level it hears on start as the
        // noise floor
        let sine: Vec<f32> = (0..512 * 24)
            .map(|i| {
                let on = if i < 512 * 12 { 0.0 } else { 0.5 };
                (2.0 * std::f32::consts::PI * 110.0 * i as f32 / 48000.0).sin() * on
            })
            .collect();

        assert!(sine.chunks(512).all(|block| tuner.process(block).is_none()));

        tuner.set_active(true);
        let result = sine
            .chunks(512)
            .filter_map(|block| tuner.process(block))
            .filter_map(note)
            .last()
            .expect("pitch detected");
        assert_eq!(result.note_name, "A");
        assert_eq!(result.octave, 2);
    }

    fn detect(buffer_size: usize, frequency: f32) -> TunerResult {
        let mut tuner = Tuner::new(48000.0);
        tuner.set_active(true);
        let signal: Vec<f32> = (0..48000)
            .map(|i| {
                let phase = 2.0 * std::f32::consts::PI * frequency * i as f32 / 48000.0;
                // A string has strong harmonics, plucked after some silence
                let on = if i < 4800 { 0.0 } else { 1.0 };
                on * (0.4 * phase.sin() + 0.3 * (2.0 * phase).sin() + 0.2 * (3.0 * phase).sin())
            })
            .collect();
        signal
            .chunks(buffer_size)
            .filter_map(|block| tuner.process(block))
            .filter_map(note)
            .last()
            .expect("pitch detected")
    }

    #[test]
    fn detects_every_string_at_small_buffer_sizes() {
        for buffer_size in [64, 128, 1024] {
            for (frequency, name, octave) in [
                (41.2, "E", 1),
                (55.0, "A", 1),
                (61.74, "B", 1),
                (82.41, "E", 2),
                (110.0, "A", 2),
                (146.83, "D", 3),
                (196.0, "G", 3),
                (246.94, "B", 3),
                (329.63, "E", 4),
            ] {
                let result = detect(buffer_size, frequency);
                assert_eq!((result.note_name, result.octave), (name, octave));
                assert!(result.cents.abs() < 3.0, "{frequency} Hz: {}", result.cents);
            }
        }
    }

    const RATE: f32 = 48000.0;
    /// Noise of the input (white, -80 dBFS RMS)
    const NOISE_RMS: f32 = 1e-4;
    /// Silence (noise only) before the pluck
    const PLUCK_AT: f32 = 0.5;
    /// The string decays by 1/e every second (the fundamental; harmonics faster)
    const DECAY: f32 = 1.0;

    /// White noise from a fixed seed, uniform with the given RMS
    struct Noise(u32);

    impl Noise {
        fn next(&mut self, rms: f32) -> f32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let uniform = (self.0 >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
            uniform * rms * 3f32.sqrt()
        }
    }

    /// A plucked string on a quiet input: silence, then harmonics decaying
    /// exponentially (higher ones faster), peaking at `peak`, over noise
    fn pluck(frequency: f32, peak: f32, seconds: f32) -> Vec<f32> {
        let mut noise = Noise(1);
        let harmonics = [1.0, 0.6, 0.4, 0.25, 0.15, 0.1];
        let scale = peak / harmonics.iter().sum::<f32>();
        (0..(seconds * RATE) as usize)
            .map(|i| {
                let t = i as f32 / RATE - PLUCK_AT;
                let tone = if t < 0.0 {
                    0.0
                } else {
                    let phase = 2.0 * std::f32::consts::PI * frequency * t;
                    harmonics
                        .iter()
                        .enumerate()
                        .map(|(k, a)| {
                            let k = (k + 1) as f32;
                            a * (k * phase).sin() * (-t * k.sqrt() / DECAY).exp()
                        })
                        .sum::<f32>()
                        * scale
                };
                tone + noise.next(NOISE_RMS)
            })
            .collect()
    }

    /// What the tuner shows over a signal, with the time of each display
    fn run(signal: &[f32], buffer_size: usize) -> Vec<(f32, Option<TunerResult>)> {
        let mut tuner = Tuner::new(RATE);
        tuner.set_active(true);
        let mut time = 0.0;
        let mut shown = Vec::new();
        for block in signal.chunks(buffer_size) {
            time += block.len() as f32 / RATE;
            if let Some(display) = tuner.process(block) {
                shown.push((time, note(display)));
            }
        }
        shown
    }

    #[test]
    fn a_quiet_pluck_shows_its_note_at_once_and_while_it_rings() {
        // Peak -30 dBFS: a guitar into a quiet input
        let peak = 10f32.powf(-30.0 / 20.0);
        for (frequency, name, octave) in [
            (46.25, "F#", 1),
            (55.0, "A", 1),
            (82.41, "E", 2),
            (329.63, "E", 4),
        ] {
            for buffer_size in [64, 256, 1024] {
                let shown = run(&pluck(frequency, peak, 8.0), buffer_size);
                let label = format!("{frequency} Hz, buffer {buffer_size}");

                // Nothing before the pluck
                assert!(
                    shown
                        .iter()
                        .filter(|(t, _)| *t < PLUCK_AT)
                        .all(|(_, n)| n.is_none()),
                    "{label}: a note before the pluck"
                );
                // The note within 150 ms of the pluck
                let (first, _) = shown
                    .iter()
                    .find(|(_, n)| n.is_some())
                    .unwrap_or_else(|| panic!("{label}: never detected"));
                assert!(
                    *first < PLUCK_AT + 0.15,
                    "{label}: detected {:.0} ms after the pluck",
                    (first - PLUCK_AT) * 1000.0
                );
                // Shown, right, while the string rings 15 dB over the noise
                // (its fundamental starts 39 dB over it, and loses 8.7 dB
                // a second)
                let rings_until = PLUCK_AT + 24.0 / 20.0 * 10f32.ln() * DECAY;
                for (t, n) in shown
                    .iter()
                    .filter(|(t, _)| (*first..rings_until).contains(t))
                {
                    let n = n
                        .as_ref()
                        .unwrap_or_else(|| panic!("{label}: cleared at {t:.2} s while ringing"));
                    assert_eq!(
                        (n.note_name, n.octave),
                        (name, octave),
                        "{label} at {t:.2} s"
                    );
                    assert!(
                        n.cents.abs() < 5.0,
                        "{label} at {t:.2} s: {} cents",
                        n.cents
                    );
                }
                // Cleared once the string is lost in the noise
                assert!(
                    shown.iter().rev().take(10).all(|(_, n)| n.is_none()),
                    "{label}: still shown after the string died out"
                );
            }
        }
    }

    #[test]
    fn hum_alone_shows_no_note_for_long() {
        // A steady 50 Hz hum at -55 dBFS: the floor rises to it
        let mut noise = Noise(7);
        let hum: Vec<f32> = (0..(10.0 * RATE) as usize)
            .map(|i| {
                let phase = 2.0 * std::f32::consts::PI * 50.0 * i as f32 / RATE;
                0.0025 * phase.sin() + noise.next(NOISE_RMS)
            })
            .collect();
        let shown = run(&hum, 256);
        assert!(
            shown
                .iter()
                .filter(|(t, _)| *t > 5.0)
                .all(|(_, n)| n.is_none()),
            "hum read as a note"
        );
    }
}
