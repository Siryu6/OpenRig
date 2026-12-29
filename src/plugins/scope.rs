//! What to show above the parameters of a delay, reverb, drive, modulation or
//! cabinet block (see view_infer): mostly what the block does to the sound,
//! measured (its level over the last seconds, its spectrum, its waves in and
//! out, a filter's response), and from its controls when they are understood:
//! the echoes of a delay, the cycle of a modulation's LFO, the decay of a
//! reverb, the cutoff of a filter, the sweep of a wah or envelope filter,
//! the strings a pitch shifter retunes.

/// Kind of block, and so what is shown of it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    /// Echoes, and the level in and out over the last seconds
    Delay,
    /// The level in and out over the last seconds: the tail after a note
    Reverb,
    /// How loud it gets as it is played harder (how it clips), its response
    /// at its settings and the spectrum in and out (the harmonics)
    Drive,
    /// The spectrum in and out
    Modulation,
    /// The spectrum in and out: the cabinet's response
    Cabinet,
    /// Its response at its settings, over the spectrum in and out
    Filter,
    /// The strings of a guitar as it retunes them
    Pitch,
}

/// How to draw a block: its kind, and what its controls say of it when they
/// are understood
#[derive(Debug, Clone, PartialEq)]
pub struct Scope {
    pub kind: ScopeKind,
    pub drawn: Option<Drawn>,
}

/// What a block's controls draw: the echoes of a delay, the LFO cycle of a
/// modulation, the decay of a reverb, the cutoff of a filter, the shift of a
/// pitch shifter
#[derive(Debug, Clone, PartialEq)]
pub enum Drawn {
    Echoes(Echoes),
    Cycle(Box<Cycle>),
    Decay(Box<Decay>),
    Cutoff(Cutoff),
    Sweep(Sweep),
    Shift(Shift),
    Tone(ToneStack),
}

impl Scope {
    pub fn echoes(&self) -> Option<&Echoes> {
        match &self.drawn {
            Some(Drawn::Echoes(e)) => Some(e),
            _ => None,
        }
    }

    pub fn cycle(&self) -> Option<&Cycle> {
        match &self.drawn {
            Some(Drawn::Cycle(c)) => Some(c),
            _ => None,
        }
    }

    pub fn decay(&self) -> Option<&Decay> {
        match &self.drawn {
            Some(Drawn::Decay(d)) => Some(d),
            _ => None,
        }
    }

    pub fn cutoff(&self) -> Option<&Cutoff> {
        match &self.drawn {
            Some(Drawn::Cutoff(c)) => Some(c),
            _ => None,
        }
    }

    pub fn sweep(&self) -> Option<&Sweep> {
        match &self.drawn {
            Some(Drawn::Sweep(s)) => Some(s),
            _ => None,
        }
    }

    pub fn shift(&self) -> Option<&Shift> {
        match &self.drawn {
            Some(Drawn::Shift(s)) => Some(s),
            _ => None,
        }
    }

    pub fn tone(&self) -> Option<&ToneStack> {
        match &self.drawn {
            Some(Drawn::Tone(t)) => Some(t),
            _ => None,
        }
    }
}

/// A delay's controls, by symbol, as far as they are understood
#[derive(Debug, Clone, PartialEq)]
pub struct Echoes {
    /// Time between echoes
    pub time: String,
    /// Seconds per unit of the time control (0.001 for ms)
    pub seconds: f32,
    /// Share of each echo in the next, and the control's range
    pub feedback: Option<Level>,
    /// Level of the echoes against the dry sound
    pub mix: Option<Level>,
    /// The mix fades the dry sound out as the echoes come in (a "dry/wet"
    /// control); otherwise the dry sound stays
    pub crossfade: bool,
    /// Toggle that makes the time follow the tempo instead (its meaning
    /// varies: no echoes are drawn while it is on)
    pub sync: Option<String>,
    /// Toggle that sends the echoes left and right in turn
    pub ping_pong: Option<String>,
}

/// A 0 to 1 amount read from a control: its range, or dB
#[derive(Debug, Clone, PartialEq)]
pub struct Level {
    pub symbol: String,
    pub min: f32,
    pub max: f32,
    pub db: bool,
}

impl Level {
    /// Control value for an amount, 0 to 1 (the reverse of `read`)
    pub fn value(&self, amount: f32) -> f32 {
        if self.db {
            20.0 * amount.max(1e-6).log10()
        } else if self.max > self.min {
            self.min + amount.clamp(0.0, 1.0) * (self.max - self.min)
        } else {
            amount.clamp(0.0, 1.0)
        }
    }

    /// The amount the control is at, 0 to 1
    pub fn read(&self, value: &impl Fn(&str) -> Option<f32>) -> Option<f32> {
        let v = value(&self.symbol)?;
        Some(if self.db {
            10f32.powf(v / 20.0)
        } else if self.max > self.min {
            ((v - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
        } else {
            v.clamp(0.0, 1.0)
        })
    }
}

/// Echoes drawn at most, and the quietest (amplitude, -60 dB)
const MAX_ECHOES: usize = 12;
const QUIETEST: f32 = 0.001;

impl Echoes {
    /// Delay between echoes, seconds (none while synced to the tempo)
    pub fn seconds(&self, value: &impl Fn(&str) -> Option<f32>) -> Option<f32> {
        let time = value(&self.time)? * self.seconds;
        (!self.synced(value) && time > 0.0).then_some(time)
    }

    /// The time comes from the tempo
    pub fn synced(&self, value: &impl Fn(&str) -> Option<f32>) -> bool {
        self.sync
            .as_deref()
            .and_then(value)
            .is_some_and(|v| v >= 0.5)
    }

    /// The echoes go left and right in turn, the first on the left
    pub fn ping_pong(&self, value: &impl Fn(&str) -> Option<f32>) -> bool {
        self.ping_pong
            .as_deref()
            .and_then(value)
            .is_some_and(|v| v >= 0.5)
    }

    /// Feedback, 0 to 1 (none: a single echo)
    pub fn feedback(&self, value: &impl Fn(&str) -> Option<f32>) -> f32 {
        self.feedback
            .as_ref()
            .and_then(|f| f.read(value))
            .unwrap_or(0.0)
            .min(0.99)
    }

    /// The dry sound and each echo: (seconds, amplitude), the dry first
    pub fn taps(&self, value: &impl Fn(&str) -> Option<f32>) -> Option<Vec<(f32, f32)>> {
        let time = self.seconds(value)?;
        let feedback = self.feedback(value);
        let wet = self.mix.as_ref().and_then(|m| m.read(value)).unwrap_or(1.0);
        // A mix in dB can go over unity: the dry sound is then gone
        let dry = if self.crossfade {
            (1.0 - wet).max(0.0)
        } else {
            1.0
        };
        let mut taps = vec![(0.0, dry)];
        let mut level = wet;
        for n in 1..=MAX_ECHOES {
            if level < QUIETEST {
                break;
            }
            taps.push((n as f32 * time, level));
            level *= feedback;
        }
        Some(taps)
    }

    /// Value of the time control for a delay of `seconds`
    pub fn time_value(&self, seconds: f32) -> f32 {
        seconds / self.seconds
    }
}

/// A modulation's LFO, by symbol, as far as it is understood
#[derive(Debug, Clone, PartialEq)]
pub struct Cycle {
    /// Speed, Hz
    pub rate: String,
    /// How deep it goes (none: all the way)
    pub depth: Option<Level>,
    pub wave: Wave,
    /// Note value it follows instead of the rate, when synced to the tempo
    pub division: Option<Division>,
    /// Phase of the right channel's LFO against the left, degrees
    pub stereo: Option<String>,
    /// Meter of the LFO's phase now, in turns (0 to 1)
    pub phase: Option<String>,
}

/// The shape of an LFO: known, morphed by a control, or chosen by one
#[derive(Debug, Clone, PartialEq)]
pub enum Wave {
    Fixed(Waveform),
    /// `openrig:SineToSquare` morphed by a control on its range
    Morph(Level),
    /// A list of waveforms (unknown names: not drawn)
    Choice {
        control: String,
        options: Vec<(f32, Option<Waveform>)>,
    },
}

/// LFO waveforms (`openrig:Waveform`): values -1 to 1 over a phase 0 to 1
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waveform {
    Sine,
    Triangle,
    Square,
    SawUp,
    SawDown,
}

impl Waveform {
    /// The waveform a label names ("Sine", "Rising Saw", "Ramp down"…)
    pub fn named(label: &str) -> Option<Self> {
        let label = label.to_lowercase();
        let words: Vec<&str> = label
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        let has = |names: &[&str]| words.iter().any(|w| names.contains(w));
        let saw = has(&["saw", "sawtooth", "ramp"]);
        if has(&["sine", "sin", "sinus"]) {
            Some(Self::Sine)
        } else if has(&["triangle", "tri"]) {
            Some(Self::Triangle)
        } else if has(&["square", "sqr", "pulse"]) {
            Some(Self::Square)
        } else if saw && has(&["down", "falling", "fall"]) {
            Some(Self::SawDown)
        } else if saw {
            Some(Self::SawUp)
        } else {
            None
        }
    }

    /// Value at `phase` (turns)
    pub fn at(self, phase: f32) -> f32 {
        let p = phase.rem_euclid(1.0);
        match self {
            Self::Sine => (std::f32::consts::TAU * p).sin(),
            Self::Triangle => match p {
                p if p < 0.25 => 4.0 * p,
                p if p < 0.75 => 2.0 - 4.0 * p,
                p => 4.0 * p - 4.0,
            },
            Self::Square if p < 0.5 => 1.0,
            Self::Square => -1.0,
            Self::SawUp => 2.0 * p - 1.0,
            Self::SawDown => 1.0 - 2.0 * p,
        }
    }
}

/// `openrig:SineToSquare` at `phase` for a morph `s` from 0 (a sine) to 1:
/// tanh(k sin(2 pi phase)) / tanh(k), k = 16 s^2
pub fn sine_to_square(phase: f32, s: f32) -> f32 {
    let sine = Waveform::Sine.at(phase);
    let k = 16.0 * s * s;
    if k < 1e-3 {
        sine
    } else {
        (k * sine).tanh() / k.tanh()
    }
}

/// A control choosing a note value; its other values are not synced
#[derive(Debug, Clone, PartialEq)]
pub struct Division {
    pub control: String,
    /// Value of the control and beats of the note value (a quarter note is
    /// a beat)
    pub beats: Vec<(f32, f32)>,
}

/// Beats of a note value as a label writes it ("1/4", "1/8.", "1/16T",
/// "2/1"): a quarter note is a beat
pub fn note_beats(label: &str) -> Option<f32> {
    let label = label.trim();
    let (fraction, factor) = if let Some(f) = label.strip_suffix('.') {
        (f, 1.5)
    } else if let Some(f) = label.strip_suffix(['T', 't']) {
        (f, 2.0 / 3.0)
    } else {
        (label, 1.0)
    };
    let (a, b) = fraction.split_once('/')?;
    let (a, b): (f32, f32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    (a > 0.0 && b > 0.0).then_some(4.0 * a / b * factor)
}

impl Cycle {
    /// Beats of the note value the LFO follows, if synced
    pub fn synced_beats(&self, value: &impl Fn(&str) -> Option<f32>) -> Option<f32> {
        let division = self.division.as_ref()?;
        let v = value(&division.control)?;
        division
            .beats
            .iter()
            .find(|(at, _)| (at - v).abs() < 0.5)
            .map(|b| b.1)
    }

    /// Seconds per cycle: from the note value at `bpm` when synced, else
    /// from the rate (none when stopped)
    pub fn period(&self, value: &impl Fn(&str) -> Option<f32>, bpm: f32) -> Option<f32> {
        let period = match self.synced_beats(value) {
            Some(beats) => beats * 60.0 / bpm,
            None => 1.0 / value(&self.rate)?,
        };
        (period.is_finite() && period > 0.0).then_some(period)
    }

    /// Depth, 0 to 1
    pub fn depth(&self, value: &impl Fn(&str) -> Option<f32>) -> f32 {
        self.depth
            .as_ref()
            .map_or(Some(1.0), |d| d.read(value))
            .unwrap_or(1.0)
    }

    /// The LFO at `phase` (turns), -1 to 1; none for a waveform the app
    /// does not know
    pub fn wave(&self, value: &impl Fn(&str) -> Option<f32>, phase: f32) -> Option<f32> {
        match &self.wave {
            Wave::Fixed(w) => Some(w.at(phase)),
            Wave::Morph(shape) => Some(sine_to_square(phase, shape.read(value).unwrap_or(0.0))),
            Wave::Choice { control, options } => {
                let v = value(control)?;
                let (_, w) = options.iter().find(|(at, _)| (at - v).abs() < 0.5)?;
                w.map(|w| w.at(phase))
            }
        }
    }

    /// How much the modulation applies at `phase`, 0 to 1: all of it at the
    /// top of the wave, less by the depth at its bottom
    pub fn amount(&self, value: &impl Fn(&str) -> Option<f32>, phase: f32) -> Option<f32> {
        let depth = self.depth(value);
        Some(1.0 - depth * (1.0 - self.wave(value, phase)?) / 2.0)
    }

    /// Phase of the right channel against the left, turns
    pub fn stereo(&self, value: &impl Fn(&str) -> Option<f32>) -> Option<f32> {
        let degrees = value(self.stereo.as_deref()?)?;
        (degrees.abs() > 0.5).then_some(degrees / 360.0)
    }
}

/// A reverb's decay, by symbol, as far as it is understood
#[derive(Debug, Clone, PartialEq)]
pub struct Decay {
    /// Decay time (RT60) at middle frequencies
    pub time: String,
    /// Seconds per unit of it (0.001 for ms)
    pub seconds: f32,
    /// Time before the reverb starts, and seconds per unit of it
    pub pre_delay: Option<(String, f32)>,
    /// The decay of the low and high bands, when they have their own
    pub low: Option<BandDecay>,
    pub high: Option<BandDecay>,
    /// A reverb that swells in after each note
    pub swell: Option<Swell>,
}

/// The swell of a reverb that fades in after each note picked
#[derive(Debug, Clone, PartialEq)]
pub struct Swell {
    /// Time it takes to rise from silence to full level, and seconds per
    /// unit of it
    pub rise: Option<(String, f32)>,
    /// Meter of the level it lets through now, 0 to 1
    pub level: String,
}

/// Level of a swell `t` seconds into a rise of `rise` seconds, 0 to 1:
/// `sin²(π/2 · t/rise)`, no step at the start and no corner at the top
pub fn swell_at(t: f32, rise: f32) -> f32 {
    if rise <= 0.0 {
        return 1.0;
    }
    let p = (t / rise).clamp(0.0, 1.0);
    (std::f32::consts::FRAC_PI_2 * p).sin().powi(2)
}

/// The decay of a band, against the middle one
#[derive(Debug, Clone, PartialEq)]
pub struct BandDecay {
    pub control: String,
    /// Seconds per unit of its value; none: it multiplies the middle decay
    pub seconds: Option<f32>,
    /// Frequency between it and the middle band, Hz
    pub crossover: Option<String>,
}

impl Decay {
    /// Decay time at middle frequencies, seconds
    pub fn rt60(&self, value: &impl Fn(&str) -> Option<f32>) -> Option<f32> {
        let t = value(&self.time)? * self.seconds;
        (t.is_finite() && t > 0.0).then_some(t)
    }

    /// Time before the reverb, seconds
    pub fn pre_delay(&self, value: &impl Fn(&str) -> Option<f32>) -> f32 {
        self.pre_delay
            .as_ref()
            .and_then(|(symbol, seconds)| Some(value(symbol)? * seconds))
            .filter(|t| t.is_finite())
            .unwrap_or(0.0)
            .max(0.0)
    }

    /// Decay time of a band, seconds
    pub fn band(&self, band: &BandDecay, value: &impl Fn(&str) -> Option<f32>) -> Option<f32> {
        let v = value(&band.control)?;
        let t = match band.seconds {
            Some(seconds) => v * seconds,
            None => v * self.rt60(value)?,
        };
        (t.is_finite() && t > 0.0).then_some(t)
    }

    /// Value of the decay control for `seconds`
    pub fn time_value(&self, seconds: f32) -> f32 {
        seconds / self.seconds
    }

    /// Time the swell takes to rise, seconds (none without a swell or its
    /// rise)
    pub fn rise(&self, value: &impl Fn(&str) -> Option<f32>) -> Option<f32> {
        let (symbol, seconds) = self.swell.as_ref()?.rise.as_ref()?;
        let t = value(symbol)? * seconds;
        (t.is_finite() && t >= 0.0).then_some(t)
    }
}

/// A filter's cutoff in Hz, and its resonance when it has one
#[derive(Debug, Clone, PartialEq)]
pub struct Cutoff {
    pub frequency: String,
    pub resonance: Option<Level>,
}

/// The sweep of a wah or envelope filter (`openrig:SweepView`): a resonant
/// peak moving between two frequencies, by the pedal or the envelope
#[derive(Debug, Clone, PartialEq)]
pub struct Sweep {
    /// Frequency at the start of the sweep (heel down, no envelope), Hz
    pub low: String,
    /// Frequency at its end (toe down, full envelope), Hz; lower than `low`
    /// for a sweep downward
    pub high: String,
    /// The pedal's position, minimum heel down to maximum toe down
    pub pedal: Option<Level>,
    /// Meter of where the sweep is now, 0 at `low` to 1 at `high`
    pub position: Option<String>,
    /// Cookbook Q of the peak
    pub resonance: Option<String>,
}

/// Q of the peak of a sweep without a resonance control
pub const SWEEP_Q: f32 = 0.707;

impl Sweep {
    /// Frequencies at the start and the end of the sweep, Hz
    pub fn ends(&self, value: &impl Fn(&str) -> Option<f32>) -> Option<(f32, f32)> {
        let hz = |symbol: &str| value(symbol).filter(|f| f.is_finite() && *f > 0.0);
        Some((hz(&self.low)?, hz(&self.high)?))
    }

    /// The frequency at `position` along the sweep (0 to 1): equal octaves
    /// along the travel
    pub fn frequency(&self, value: &impl Fn(&str) -> Option<f32>, position: f32) -> Option<f32> {
        let (low, high) = self.ends(value)?;
        Some(low * (high / low).powf(position.clamp(0.0, 1.0)))
    }

    /// Where the pedal sets the sweep, 0 to 1 (none without a pedal)
    pub fn pedal(&self, value: &impl Fn(&str) -> Option<f32>) -> Option<f32> {
        self.pedal.as_ref()?.read(value)
    }

    pub fn q(&self, value: &impl Fn(&str) -> Option<f32>) -> f32 {
        self.resonance
            .as_deref()
            .and_then(value)
            .filter(|q| q.is_finite() && *q > 0.0)
            .unwrap_or(SWEEP_Q)
    }
}

/// Gain in dB at `freq` of the cookbook band pass centred on `centre`, of
/// constant skirt gain (its peak is `q` high): where a sweep's filter is,
/// standing higher above the same skirts as its resonance rises
pub fn band_pass_db(freq: f32, centre: f32, q: f32) -> f32 {
    let w = freq / centre;
    let gain = w / ((1.0 - w * w).powi(2) + (w / q).powi(2)).sqrt();
    20.0 * gain.max(1e-6).log10()
}

/// How a pitch shifter's control gives the shift
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShiftUnit {
    Semitones,
    Cents,
    /// Frequency ratio: 2 is an octave up
    Ratio,
}

/// A pitch shifter's shift control
#[derive(Debug, Clone, PartialEq)]
pub struct Shift {
    pub control: String,
    pub unit: ShiftUnit,
}

impl Shift {
    /// Semitones from a value of the control
    pub fn semitones_of(&self, v: f32) -> Option<f32> {
        let st = match self.unit {
            ShiftUnit::Semitones => v,
            ShiftUnit::Cents => v / 100.0,
            ShiftUnit::Ratio if v > 0.0 => 12.0 * v.log2(),
            ShiftUnit::Ratio => return None,
        };
        st.is_finite().then_some(st)
    }

    /// The shift, semitones
    pub fn semitones(&self, value: &impl Fn(&str) -> Option<f32>) -> Option<f32> {
        self.semitones_of(value(&self.control)?)
    }

    /// Value of the control for `semitones`
    pub fn value(&self, semitones: f32) -> f32 {
        match self.unit {
            ShiftUnit::Semitones => semitones,
            ShiftUnit::Cents => semitones * 100.0,
            ShiftUnit::Ratio => 2f32.powf(semitones / 12.0),
        }
    }
}

/// The open strings of a guitar in standard tuning, low to high (MIDI notes)
pub const STANDARD_TUNING: [i32; 6] = [40, 45, 50, 55, 59, 64];

/// Name of a MIDI note, without its octave ("Eb")
pub fn note_name(note: i32) -> &'static str {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
    ];
    NAMES[note.rem_euclid(12) as usize]
}

/// What a shift of whole `semitones` does to a guitar: the standard tuning
/// it reaches going down ("D standard"), else the interval ("fifth up")
pub fn shift_name(semitones: i32) -> String {
    const INTERVALS: [&str; 12] = [
        "unison",
        "minor second",
        "major second",
        "minor third",
        "major third",
        "fourth",
        "tritone",
        "fifth",
        "minor sixth",
        "major sixth",
        "minor seventh",
        "major seventh",
    ];
    let way = if semitones < 0 { "down" } else { "up" };
    let size = semitones.unsigned_abs() as usize;
    match (semitones, size % 12, size / 12) {
        (0, _, _) => "no shift".into(),
        (-11..=-1, _, _) => format!("{} standard", note_name(STANDARD_TUNING[0] + semitones)),
        (_, 0, 1) => format!("octave {way}"),
        (_, 0, n) => format!("{n} octaves {way}"),
        (_, i, 0) => format!("{} {way}", INTERVALS[i]),
        (_, i, _) => format!("octave and {} {way}", INTERVALS[i]),
    }
}

/// A drive's or amp's tone controls, low to high
#[derive(Debug, Clone, PartialEq)]
pub struct ToneStack {
    pub bands: Vec<ToneBand>,
}

/// One tone control: the part of the spectrum it works on, and its knob
#[derive(Debug, Clone, PartialEq)]
pub struct ToneBand {
    pub band: Tone,
    pub level: Level,
}

/// What a tone control is named after
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Bass,
    Mid,
    Treble,
    /// A single tone knob, darker to brighter
    Tone,
}

impl Tone {
    /// Where it is drawn across the spectrum, Hz: around where amps' tone
    /// stacks work (a Fender's bass and a Marshall's mid hump, the treble's
    /// bite), not a measure of this plugin
    pub fn frequency(self) -> f32 {
        match self {
            Tone::Bass => 100.0,
            Tone::Mid => 700.0,
            Tone::Treble => 3000.0,
            Tone::Tone => 1500.0,
        }
    }

    /// Name of its handle, and its label on it
    pub fn name(self) -> &'static str {
        match self {
            Tone::Bass => "bass",
            Tone::Mid => "mid",
            Tone::Treble => "treble",
            Tone::Tone => "tone",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tone::Bass => "B",
            Tone::Mid => "M",
            Tone::Treble | Tone::Tone => "T",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::control_map::values;

    fn delay() -> Echoes {
        let level = |symbol: &str| Level {
            symbol: symbol.into(),
            min: 0.0,
            max: 1.0,
            db: false,
        };
        Echoes {
            time: "time".into(),
            seconds: 0.001,
            feedback: Some(level("feedb")),
            mix: Some(level("drywet")),
            crossfade: true,
            sync: Some("sync".into()),
            ping_pong: Some("pp".into()),
        }
    }

    #[test]
    fn echoes_fade_by_the_feedback() {
        let v = values(&[
            ("time", 250.0),
            ("feedb", 0.5),
            ("drywet", 0.4),
            ("sync", 0.0),
        ]);
        let taps = delay().taps(&v).unwrap();
        assert_eq!(taps[0], (0.0, 0.6));
        assert_eq!(taps[1], (0.25, 0.4));
        assert_eq!(taps[2], (0.5, 0.2));
        // Down to -60 dB: 0.4 / 2^n
        assert_eq!(taps.len(), 1 + 9);
    }

    #[test]
    fn no_feedback_is_one_echo_and_a_synced_time_none() {
        let v = values(&[("time", 100.0), ("feedb", 0.0), ("drywet", 1.0)]);
        assert_eq!(delay().taps(&v).unwrap(), [(0.0, 0.0), (0.1, 1.0)]);
        let synced = values(&[("time", 100.0), ("sync", 1.0)]);
        assert_eq!(delay().taps(&synced), None);
    }

    #[test]
    fn amounts_go_back_to_control_values() {
        let d = delay();
        assert!((d.time_value(0.25) - 250.0).abs() < 1e-3);
        let feedback = Level {
            symbol: "fb".into(),
            min: 0.0,
            max: 100.0,
            db: false,
        };
        assert!((feedback.value(0.3) - 30.0).abs() < 1e-3);
        let v = |_: &str| Some(30.0);
        assert!((feedback.read(&v).unwrap() - 0.3).abs() < 1e-6);
        let db = Level {
            db: true,
            ..feedback
        };
        assert!((db.value(0.5) + 6.02).abs() < 0.01);
    }

    fn cycle(wave: Wave) -> Cycle {
        Cycle {
            rate: "rate".into(),
            depth: Some(Level {
                symbol: "depth".into(),
                min: 0.0,
                max: 100.0,
                db: false,
            }),
            wave,
            division: Some(Division {
                control: "sync".into(),
                beats: vec![(1.0, 4.0), (2.0, 1.0)],
            }),
            stereo: Some("spread".into()),
            phase: None,
        }
    }

    #[test]
    fn an_lfo_cycles_at_its_rate_or_on_the_tempo() {
        let c = cycle(Wave::Fixed(Waveform::Sine));
        let free = values(&[("rate", 4.0), ("sync", 0.0), ("depth", 50.0)]);
        assert_eq!(c.period(&free, 120.0), Some(0.25));
        // A quarter note at 120 BPM
        let synced = values(&[("rate", 4.0), ("sync", 2.0)]);
        assert_eq!(c.period(&synced, 120.0), Some(0.5));
        // Half depth: from all of it down to half
        assert!((c.amount(&free, 0.25).unwrap() - 1.0).abs() < 1e-6);
        assert!((c.amount(&free, 0.75).unwrap() - 0.5).abs() < 1e-6);
        let stopped = values(&[("rate", 0.0)]);
        assert_eq!(c.period(&stopped, 120.0), None);
    }

    #[test]
    fn waveforms_follow_their_definitions() {
        assert!((Waveform::Triangle.at(0.25) - 1.0).abs() < 1e-6);
        assert!((Waveform::Triangle.at(0.75) + 1.0).abs() < 1e-6);
        assert_eq!(Waveform::Square.at(0.2), 1.0);
        assert_eq!(Waveform::SawDown.at(0.0), 1.0);
        // A pure sine at 0, nearly square at 1
        assert!((sine_to_square(0.1, 0.0) - Waveform::Sine.at(0.1)).abs() < 1e-6);
        assert!(sine_to_square(0.1, 1.0) > 0.99);
        assert_eq!(Waveform::named("Rising Saw"), Some(Waveform::SawUp));
        assert_eq!(Waveform::named("Falling Saw"), Some(Waveform::SawDown));
        assert_eq!(Waveform::named("Fractal"), None);
        assert_eq!(Waveform::named("Sine"), Some(Waveform::Sine));
        let choice = cycle(Wave::Choice {
            control: "wave".into(),
            options: vec![(0.0, Some(Waveform::Square)), (1.0, None)],
        });
        assert_eq!(choice.wave(&values(&[("wave", 0.0)]), 0.6), Some(-1.0));
        assert_eq!(choice.wave(&values(&[("wave", 1.0)]), 0.6), None);
    }

    #[test]
    fn a_sweep_moves_in_equal_octaves_up_or_down() {
        let sweep = Sweep {
            low: "low".into(),
            high: "high".into(),
            pedal: Some(Level {
                symbol: "pedal".into(),
                min: 0.0,
                max: 100.0,
                db: false,
            }),
            position: None,
            resonance: Some("q".into()),
        };
        let v = values(&[
            ("low", 400.0),
            ("high", 1600.0),
            ("pedal", 50.0),
            ("q", 4.0),
        ]);
        assert!((sweep.frequency(&v, 0.5).unwrap() - 800.0).abs() < 1e-2);
        assert_eq!(sweep.pedal(&v), Some(0.5));
        assert_eq!(sweep.q(&v), 4.0);
        // Downward
        let v = values(&[("low", 1600.0), ("high", 400.0)]);
        assert!((sweep.frequency(&v, 1.0).unwrap() - 400.0).abs() < 1e-2);
        // The peak is Q high at its centre, and falls away from it
        assert!((band_pass_db(800.0, 800.0, 4.0) - 20.0 * 4f32.log10()).abs() < 1e-3);
        assert!(band_pass_db(200.0, 800.0, 4.0) < -6.0);
        // Higher, the same skirts: narrower against its height
        let fall = |q: f32| band_pass_db(800.0, 800.0, q) - band_pass_db(3200.0, 800.0, q);
        assert!(fall(8.0) > fall(1.0) + 12.0);
    }

    #[test]
    fn note_values_are_read_in_beats() {
        assert_eq!(note_beats("1/4"), Some(1.0));
        assert_eq!(note_beats("1/1"), Some(4.0));
        assert_eq!(note_beats("1/8."), Some(0.75));
        assert!((note_beats("1/8T").unwrap() - 1.0 / 3.0).abs() < 1e-6);
        assert_eq!(note_beats("Off"), None);
    }

    #[test]
    fn bands_decay_in_seconds_or_against_the_middle() {
        let d = Decay {
            time: "decay".into(),
            seconds: 1.0,
            pre_delay: Some(("pre".into(), 0.001)),
            low: Some(BandDecay {
                control: "low".into(),
                seconds: None,
                crossover: None,
            }),
            high: Some(BandDecay {
                control: "high".into(),
                seconds: Some(0.001),
                crossover: None,
            }),
            swell: Some(Swell {
                rise: Some(("rise".into(), 0.001)),
                level: "swell_gain".into(),
            }),
        };
        let v = values(&[
            ("decay", 2.0),
            ("pre", 20.0),
            ("low", 1.5),
            ("high", 800.0),
            ("rise", 600.0),
        ]);
        assert_eq!(d.rt60(&v), Some(2.0));
        assert!((d.pre_delay(&v) - 0.02).abs() < 1e-6);
        assert_eq!(d.band(d.low.as_ref().unwrap(), &v), Some(3.0));
        assert!((d.band(d.high.as_ref().unwrap(), &v).unwrap() - 0.8).abs() < 1e-6);
        assert!((d.rise(&v).unwrap() - 0.6).abs() < 1e-6);
    }

    #[test]
    fn a_swell_rises_smoothly_to_full_level() {
        assert_eq!(swell_at(0.0, 0.8), 0.0);
        assert!((swell_at(0.4, 0.8) - 0.5).abs() < 1e-6);
        assert_eq!(swell_at(0.8, 0.8), 1.0);
        assert_eq!(swell_at(2.0, 0.8), 1.0);
        // No rise: at full level at once
        assert_eq!(swell_at(0.0, 0.0), 1.0);
    }

    #[test]
    fn shifts_read_in_semitones_cents_or_a_ratio() {
        let shift = |unit| Shift {
            control: "s".into(),
            unit,
        };
        let v = |x: f32| move |_: &str| Some(x);
        assert_eq!(shift(ShiftUnit::Semitones).semitones(&v(-2.0)), Some(-2.0));
        assert_eq!(shift(ShiftUnit::Cents).semitones(&v(700.0)), Some(7.0));
        let ratio = shift(ShiftUnit::Ratio);
        assert!((ratio.semitones(&v(2.0)).unwrap() - 12.0).abs() < 1e-5);
        assert!((ratio.semitones(&v(ratio.value(-5.0))).unwrap() + 5.0).abs() < 1e-4);
        assert_eq!(ratio.semitones(&v(0.0)), None);
    }

    #[test]
    fn shifts_are_named_as_a_guitarist_would() {
        assert_eq!(shift_name(0), "no shift");
        assert_eq!(shift_name(-1), "Eb standard");
        assert_eq!(shift_name(-2), "D standard");
        assert_eq!(shift_name(-12), "octave down");
        assert_eq!(shift_name(7), "fifth up");
        assert_eq!(shift_name(24), "2 octaves up");
        assert_eq!(shift_name(-19), "octave and fifth down");
        assert_eq!(note_name(STANDARD_TUNING[0] - 2), "D");
        assert_eq!(note_name(-1), "B");
    }
}
