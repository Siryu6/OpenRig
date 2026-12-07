//! Views the app draws for a plugin, read from the plugin's own ports: no
//! plugin needs to describe them. The LV2 class says what kind of view fits
//! (an EQ for `ParaEQPlugin`, a level curve for `CompressorPlugin`…); the names, units and properties of the
//! controls say what each one does ("Frequency 1" in Hz, "Gain 1" in dB) and
//! which ones belong together. A plugin read wrongly gets no view, and keeps
//! its knobs.
//!
//! An OpenRig FX plugin may state its view (`openrig:view`) and what its
//! controls mean (`openrig:role`, see [`super::faceplate`]): what it states
//! wins over what is inferred, the rest is inferred as for any plugin.

use super::dynamics::{Dynamics, Kind};
use super::eq_curve::{Band, Display, QUnit, Shape, ShapeChoice, Value};
use super::faceplate::View;
use super::scanner::{PluginCategory, PluginInfo, PortInfo, PortType, Stream, IR_SPACE_URI};
use super::scope::{
    note_beats, BandDecay, Cutoff, Cycle, Decay, Division, Drawn, Echoes, Level, Scope, ScopeKind,
    Shift, ShiftUnit, Sweep, Swell, Tone, ToneBand, ToneStack, Wave, Waveform,
};

/// LV2 classes drawn as an EQ
const EQ_CLASSES: [&str; 7] = [
    "EQPlugin",
    "ParaEQPlugin",
    "MultiEQPlugin",
    "FilterPlugin",
    "LowpassPlugin",
    "HighpassPlugin",
    "BandpassPlugin",
];

const FREQ_WORDS: [&str; 5] = ["freq", "frequency", "cutoff", "fc", "hz"];
const GAIN_WORDS: [&str; 3] = ["gain", "boost", "level"];
/// Words for a band's width, and how they are read
const Q_WORDS: [&str; 7] = [
    "q",
    "bandwidth",
    "bw",
    "resonance",
    "res",
    "slope",
    "quality",
];
/// Words of an on/off control, besides the band it turns on
const SWITCH_WORDS: [&str; 7] = [
    "enable", "enabled", "on", "active", "section", "band", "use",
];
/// Words of a filter type list
const TYPE_WORDS: [&str; 4] = ["type", "mode", "filter", "shape"];
/// Words of controls that belong to no band
const OTHER_WORDS: [&str; 12] = [
    "input",
    "output",
    "master",
    "volume",
    "dry",
    "wet",
    "mix",
    "reset",
    "hold",
    "meter",
    "threshold",
    "makeup",
];

/// What a control does in an EQ
#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    Freq,
    Gain,
    Q(QWord),
    Switch,
    Type,
}

/// The word naming a band's width, which tells how to read it
#[derive(Debug, Clone, Copy, PartialEq)]
enum QWord {
    Q,
    Bandwidth,
    Resonance,
    Slope,
}

/// Words of a name, lower case: "HPfreq" → hp freq, "Gain1" → gain 1
fn words(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut prev: Option<char> = None;
    for c in name.chars() {
        let split = match prev {
            None => false,
            Some(p) => {
                !c.is_alphanumeric()
                    || !p.is_alphanumeric()
                    || (p.is_ascii_digit() != c.is_ascii_digit())
                    || (p.is_lowercase() && c.is_uppercase())
            }
        };
        if split && !word.is_empty() {
            out.push(std::mem::take(&mut word).to_lowercase());
        }
        if c.is_alphanumeric() {
            word.push(c);
        }
        prev = Some(c);
    }
    if !word.is_empty() {
        out.push(word.to_lowercase());
    }
    out
}

/// One of the words is one of `names`
fn has_any(words: &[String], names: &[&str]) -> bool {
    words.iter().any(|w| names.contains(&w.as_str()))
}

/// Unit of a port, lower case ("" for none)
fn unit(port: &PortInfo) -> String {
    port.unit.as_deref().unwrap_or("").to_lowercase()
}

/// Shape a band's name gives ("Lowshelf", "Low Cut", "HPF"…)
fn shape_of(words: &[String]) -> Option<Shape> {
    let joined: String = words.concat();
    let has = |names: &[&str]| {
        names
            .iter()
            .any(|n| joined == *n || words.iter().any(|w| w == n))
    };
    if has(&["highpass", "hipass", "hp", "hpf", "lowcut", "locut", "lc"]) {
        Some(Shape::Highpass)
    } else if has(&["lowpass", "lopass", "lp", "lpf", "highcut", "hicut", "hc"]) {
        Some(Shape::Lowpass)
    } else if has(&[
        "lowshelf",
        "loshelf",
        "lowshelve",
        "loshelve",
        "ls",
        "lsh",
        "lowshelving",
    ]) {
        Some(Shape::Lowshelf)
    } else if has(&[
        "highshelf",
        "hishelf",
        "highshelve",
        "hishelve",
        "hs",
        "hsh",
        "highshelving",
    ]) {
        Some(Shape::Highshelf)
    } else if has(&["notch", "bandstop", "bandreject"]) {
        Some(Shape::Notch)
    } else if has(&["bandpass", "bp", "bpf"]) {
        Some(Shape::Bandpass)
    } else if has(&["bell", "peak", "peaking", "parametric", "para"]) {
        Some(Shape::Peak)
    } else {
        None
    }
}

/// Shapes of a filter type list, if it is one: each choice is a filter
/// shape or "off"
fn shape_choices(port: &PortInfo) -> Option<Vec<(f32, Option<Shape>)>> {
    if port.scale_points.len() < 2 {
        return None;
    }
    let mut shapes = 0;
    let options: Option<Vec<_>> = port
        .scale_points
        .iter()
        .map(|(label, value)| {
            let w = words(label);
            if has_any(&w, &["off", "none", "bypass"]) {
                return Some((*value, None));
            }
            // CAPS calls its bell "Band"
            let shape = shape_of(&w).or_else(|| (w == ["band"]).then_some(Shape::Peak))?;
            shapes += 1;
            Some((*value, Some(shape)))
        })
        .collect();
    options.filter(|_| shapes >= 2)
}

/// Role of a control and the words naming its band
fn role(port: &PortInfo) -> Option<(Role, Vec<String>)> {
    let w = words(&port.name);
    let unit = unit(port);
    let without = |list: &[&str]| -> Vec<String> {
        w.iter()
            .filter(|x| !list.contains(&x.as_str()))
            .cloned()
            .collect()
    };
    if port.enumeration && shape_choices(port).is_some() {
        return Some((Role::Type, without(&TYPE_WORDS)));
    }
    if port.toggled {
        return Some((Role::Switch, without(&SWITCH_WORDS)));
    }
    if has_any(&w, &OTHER_WORDS) {
        return None;
    }
    // A dB control named after its frequency is a graphic EQ band's gain
    if unit == "db" {
        return Some((Role::Gain, without(&GAIN_WORDS)));
    }
    if unit == "hz" || unit == "khz" || has_any(&w, &FREQ_WORDS) {
        return Some((Role::Freq, without(&FREQ_WORDS)));
    }
    if let Some(q) = w.iter().find_map(|x| match x.as_str() {
        "q" | "quality" => Some(QWord::Q),
        "bandwidth" | "bw" => Some(QWord::Bandwidth),
        "resonance" | "res" => Some(QWord::Resonance),
        "slope" => Some(QWord::Slope),
        _ => None,
    }) {
        return Some((Role::Q(q), without(&Q_WORDS)));
    }
    if has_any(&w, &GAIN_WORDS) {
        return Some((Role::Gain, without(&GAIN_WORDS)));
    }
    None
}

/// Controls found for one band
#[derive(Default)]
struct Parts {
    words: Vec<String>,
    /// The frequency control, and Hz per unit of it
    freq: Option<(String, f32)>,
    gain: Option<String>,
    q: Option<(String, QWord)>,
    switch: Option<String>,
    choice: Option<ShapeChoice>,
}

/// Frequency a band's name gives, for a graphic EQ ("125", "1 kHz", "2k")
fn fixed_freq(words: &[String]) -> Option<f32> {
    // "1.6 kHz" comes as 1, 6, k, hz: the point split the number
    let digits = words
        .iter()
        .take_while(|w| w.chars().all(|c| c.is_ascii_digit()))
        .count();
    let number: f32 = match words.get(..digits)? {
        [int] => int.parse().ok()?,
        [int, fraction] => format!("{int}.{fraction}").parse().ok()?,
        _ => return None,
    };
    let unit = words.get(digits..).unwrap_or_default();
    let kilo = unit.iter().any(|w| w == "k" || w == "khz");
    let rest_ok = unit
        .iter()
        .all(|w| ["k", "khz", "hz"].contains(&w.as_str()));
    let f = if kilo { number * 1000.0 } else { number };
    (rest_ok && (16.0..=22_000.0).contains(&f)).then_some(f)
}

/// The plugin as an EQ: one band per group of controls sharing a name
pub fn eq(info: &PluginInfo) -> Option<Display> {
    // A plugin without a class falls back on its category
    let unclassed_filter = info.class.is_empty() && info.category == PluginCategory::Filter;
    let fits = match stated_view(info) {
        Some(view) => view == View::Eq,
        None => EQ_CLASSES.contains(&info.class.as_str()) || unclassed_filter,
    };
    if !fits {
        return None;
    }
    let mut parts: Vec<Parts> = Vec::new();
    let (mut enable, mut gain) = (None, None);
    for port in info.control_inputs() {
        let Some((role, key)) = role(port) else {
            continue;
        };
        let symbol = port.symbol.clone();
        if key.is_empty() {
            // A control of the whole plugin
            match role {
                Role::Switch
                    if words(&port.name)
                        .iter()
                        .any(|w| w.starts_with("enable") || w == "on" || w == "active") =>
                {
                    enable = Some(symbol)
                }
                Role::Gain => gain = Some(symbol),
                _ => {}
            }
            continue;
        }
        let i = match parts.iter().position(|p| p.words == key) {
            Some(i) => i,
            None => {
                parts.push(Parts {
                    words: key,
                    ..Default::default()
                });
                parts.len() - 1
            }
        };
        let part = &mut parts[i];
        match role {
            Role::Freq => {
                let scale = if unit(port) == "khz" { 1000.0 } else { 1.0 };
                part.freq = Some((symbol, scale))
            }
            Role::Gain => part.gain = Some(symbol),
            Role::Q(word) => part.q = Some((symbol, word)),
            Role::Switch => part.switch = Some(symbol),
            Role::Type => {
                part.choice = shape_choices(port).map(|options| ShapeChoice {
                    control: symbol,
                    options,
                })
            }
        }
    }

    // A band gain the curve cannot place (Airwindows EQ's bass, mid and
    // treble have no frequency) would be drawn as missing: no EQ curve then
    if parts
        .iter()
        .any(|p| p.gain.is_some() && p.freq.is_none() && fixed_freq(&p.words).is_none())
    {
        return None;
    }
    let bands: Vec<Band> = parts
        .into_iter()
        .filter_map(|p| {
            let (freq, freq_scale) = match (&p.freq, fixed_freq(&p.words)) {
                (Some((symbol, scale)), _) => (Value::Control(symbol.clone()), *scale),
                (None, Some(f)) if p.gain.is_some() => (Value::Fixed(f), 1.0),
                _ => return None,
            };
            let named = shape_of(&p.words);
            let first_choice = p
                .choice
                .as_ref()
                .and_then(|c| c.options.iter().find_map(|o| o.1));
            let shape = named
                .or(first_choice)
                .or(p.gain.is_some().then_some(Shape::Peak))?;
            // Shelves and bells need a gain
            if matches!(shape, Shape::Peak | Shape::Lowshelf | Shape::Highshelf)
                && p.gain.is_none()
                && p.choice.is_none()
            {
                return None;
            }
            // A bandwidth is in octaves on a bell, a slope on a shelf: a
            // band with a shape list has both
            let (q_unit, q_map) = match p.q.as_ref().map(|q| q.1) {
                Some(QWord::Bandwidth) => (QUnit::Octaves, Vec::new()),
                Some(QWord::Slope) => (QUnit::Slope, Vec::new()),
                // A resonance from no bump (0) to a peak at the cutoff (1)
                Some(QWord::Resonance) => (QUnit::Q, vec![(0.0, 0.5), (0.7, 0.707), (1.0, 1.0)]),
                Some(QWord::Q) | None => (QUnit::Q, Vec::new()),
            };
            let shelf_q_unit = match p.q.as_ref().map(|q| q.1) {
                Some(QWord::Bandwidth) => QUnit::Slope,
                _ => q_unit,
            };
            Some(Band {
                shape,
                shape_choice: p.choice,
                switch: p.switch,
                freq,
                freq_scale,
                gain: p.gain,
                q: p.q.map(|q| Value::Control(q.0)),
                q_unit,
                shelf_q_unit,
                q_map,
            })
        })
        .collect();
    (!bands.is_empty()).then_some(Display {
        enable,
        gain,
        bands,
    })
}

/// The plugin as a compressor, limiter or gate: its class gives the kind,
/// the names of its controls their part
pub fn dynamics(info: &PluginInfo) -> Option<Dynamics> {
    let ratio_named = info
        .control_inputs()
        .any(|p| has_any(&words(&p.name), &["ratio"]));
    let kind = match (stated_view(info), info.class.as_str()) {
        (Some(View::Compressor), _) => Kind::Compressor,
        (Some(View::Limiter), _) => Kind::Limiter,
        (Some(View::Gate), _) => Kind::Gate,
        (Some(_), _) => return None,
        (None, "CompressorPlugin") => Kind::Compressor,
        (None, "LimiterPlugin") => Kind::Limiter,
        (None, "GatePlugin" | "ExpanderPlugin") => Kind::Gate,
        (None, "DynamicsPlugin") if ratio_named => Kind::Compressor,
        // A gate filed as a utility ("Noisegate")
        (None, _) if has_any(&words(&info.name), &["gate", "noisegate"]) => Kind::Gate,
        _ => return None,
    };
    let mut d = Dynamics {
        kind,
        threshold: String::new(),
        ratio: None,
        ratio_scale: Vec::new(),
        knee: None,
        makeup: None,
        input_gain: None,
        range: None,
        enable: None,
        reduction: None,
    };
    // The lv2:enabled port is the bypass, not the view's on switch; the
    // interface level is not the input gain
    for port in info.ports.iter().filter(|p| !p.host_driven()) {
        let w = words(&port.name);
        let has = |names: &[&str]| has_any(&w, names);
        let db = unit(port) == "db";
        let symbol = Some(port.symbol.clone());
        if let Some(role) = port.role.as_deref() {
            match role {
                "threshold" => d.threshold = port.symbol.clone(),
                "ratio" => {
                    d.ratio = symbol;
                    d.ratio_scale = ratio_scale(port);
                }
                "knee" => d.knee = symbol,
                "makeup" => d.makeup = symbol,
                "inputGain" => d.input_gain = symbol,
                "range" => d.range = symbol,
                "gainReduction" => d.reduction = symbol,
                _ => {}
            }
            continue;
        }
        match port.port_type {
            PortType::ControlOutput => {
                // Read as dB: not a reading in another unit, or a 0..1 factor
                let factor = port.min >= 0.0 && port.max > 0.0 && port.max <= 1.0;
                let in_db = db || (unit(port).is_empty() && !factor);
                if in_db && has(&["reduction", "gr", "gainr", "attenuation"]) {
                    d.reduction = symbol;
                }
            }
            PortType::ControlInput if port.toggled => {
                if has(&["enable", "enabled", "active"]) && w.len() == 1 {
                    d.enable = symbol;
                }
            }
            PortType::ControlInput => {
                if has(&["threshold", "thresh", "thr", "thres"])
                    || (kind == Kind::Gate && db && w == ["open"])
                {
                    d.threshold = port.symbol.clone();
                } else if has(&["ratio"]) {
                    d.ratio = symbol;
                    d.ratio_scale = ratio_scale(port);
                } else if has(&["knee"]) {
                    d.knee = symbol;
                } else if has(&["makeup", "make"]) || (db && has(&["output", "post"])) {
                    d.makeup = symbol;
                } else if db && has(&["input", "drive", "pre"]) {
                    d.input_gain = symbol;
                } else if db && has(&["range", "close", "floor", "depth"]) && w != ["close"] {
                    // "Max gate close" is a range, "Close" alone the level
                    // a gate closes at
                    d.range = symbol;
                } else if db && w == ["gain"] && kind != Kind::Limiter {
                    d.makeup = symbol;
                } else if db && w == ["gain"] {
                    d.input_gain = symbol;
                }
            }
            _ => {}
        }
    }
    let usable = !d.threshold.is_empty() && (kind != Kind::Compressor || d.ratio.is_some());
    usable.then_some(d)
}

/// The one view drawn above a plugin's parameters
#[derive(Debug, Clone, PartialEq)]
pub enum PluginView {
    StepGrid(Stream),
    Eq(Display),
    Dynamics(Dynamics),
    Scope(Scope),
}

/// The view of a plugin, if it gets one: a step grid, an EQ curve, a level
/// curve, or else what it does to the sound, in that order
pub fn infer(info: &PluginInfo) -> Option<PluginView> {
    step_grid(info)
        .map(PluginView::StepGrid)
        .or_else(|| eq(info).map(PluginView::Eq))
        .or_else(|| dynamics(info).map(PluginView::Dynamics))
        .or_else(|| scope(info).map(PluginView::Scope))
}

/// What kind of block a scope draws, from the view the plugin states, else
/// its class and category (see [`scope`])
fn kind(info: &PluginInfo) -> Option<ScopeKind> {
    match stated_view(info) {
        Some(View::EchoTimeline) => Some(ScopeKind::Delay),
        Some(View::Lfo) => Some(ScopeKind::Modulation),
        Some(View::Sweep) => Some(ScopeKind::Filter),
        Some(View::DecayCurve) => Some(ScopeKind::Reverb),
        Some(View::Pitch) => Some(ScopeKind::Pitch),
        Some(_) => None,
        None => match scope_kind(info) {
            Some(kind) => Some(kind),
            None if info.class == "SpatialPlugin" && cycle(info).is_some() => {
                Some(ScopeKind::Modulation)
            }
            None => None,
        },
    }
}

/// True for a block whose sound rings on after its input stops: a delay, a
/// reverb, the Space block. Switched off, it lets that tail ring out unless
/// the user turned its trails off.
pub fn rings_out(info: &PluginInfo) -> bool {
    info.uri == IR_SPACE_URI || matches!(kind(info), Some(ScopeKind::Delay | ScopeKind::Reverb))
}

/// The view of a delay, reverb, drive, modulation, cabinet, filter or pitch
/// block, from its class, else its category (and for simulators, its name
/// and controls); a panner or other spatial plugin moved by an LFO is drawn
/// as a modulation. A pitch shifter gets a view only when its shift is
/// understood.
pub fn scope(info: &PluginInfo) -> Option<Scope> {
    let kind = kind(info)?;
    let drawn = match kind {
        ScopeKind::Delay => echoes(info).map(Drawn::Echoes),
        ScopeKind::Modulation => cycle(info).map(|c| Drawn::Cycle(Box::new(c))),
        ScopeKind::Reverb => decay(info).map(|d| Drawn::Decay(Box::new(d))),
        ScopeKind::Filter => sweep(info)
            .map(Drawn::Sweep)
            .or_else(|| cutoff(info).map(Drawn::Cutoff)),
        ScopeKind::Pitch => Some(Drawn::Shift(shift(info)?)),
        ScopeKind::Drive => tone_stack(info).map(Drawn::Tone),
        _ => None,
    };
    Some(Scope { kind, drawn })
}

/// The rows of a step grid frame: level, source, speed
pub const STEP_ROWS: u32 = 3;

/// The step grid of a plugin stating `openrig:StepGridView`: its
/// `openrig:StepGrid` stream, which alone draws it (there is nothing to
/// infer). `None` without such a stream of three rows.
pub fn step_grid(info: &PluginInfo) -> Option<Stream> {
    if stated_view(info) != Some(View::StepGrid) {
        return None;
    }
    info.ports
        .iter()
        .filter(|p| p.port_type == PortType::AtomOutput)
        .filter_map(|p| p.stream.clone())
        .find(|s| s.content == "StepGrid" && s.channels == STEP_ROWS)
}

/// The view a trusted plugin states, if the app draws it
fn stated_view(info: &PluginInfo) -> Option<View> {
    info.faceplate.as_ref().and_then(|f| f.view)
}

/// The kind of scope of a plugin that states none
fn scope_kind(info: &PluginInfo) -> Option<ScopeKind> {
    let named = |names: &[&str]| has_any(&words(&info.name), names);
    let control_named = |names: &[&str]| {
        info.control_inputs()
            .any(|p| has_any(&words(&p.name), names))
    };
    // An amp or a tone stack named otherwise ("GxSVT", "ToneStack"): its
    // tone controls
    let tone_stack = || control_named(&["bass"]) && control_named(&["treble", "treb"]);
    let kind = match info.class.as_str() {
        "DelayPlugin" => ScopeKind::Delay,
        "ReverbPlugin" => ScopeKind::Reverb,
        "DistortionPlugin" | "WaveshaperPlugin" | "AmplifierPlugin" => ScopeKind::Drive,
        "ChorusPlugin" | "FlangerPlugin" | "PhaserPlugin" | "ModulatorPlugin" => {
            ScopeKind::Modulation
        }
        _ => match info.category {
            PluginCategory::Delay => ScopeKind::Delay,
            PluginCategory::Reverb => ScopeKind::Reverb,
            PluginCategory::Distortion => ScopeKind::Drive,
            PluginCategory::Modulation => ScopeKind::Modulation,
            PluginCategory::Filter => ScopeKind::Filter,
            PluginCategory::Pitch => ScopeKind::Pitch,
            // An amp with its cabinet is drawn as the amp
            PluginCategory::Simulator if named(&["amp", "amplifier", "preamp", "head"]) => {
                ScopeKind::Drive
            }
            PluginCategory::Simulator if named(&["cab", "cabs", "cabinet", "speaker"]) => {
                ScopeKind::Cabinet
            }
            PluginCategory::Simulator if named(&["leslie", "rotary", "rotor"]) => {
                ScopeKind::Modulation
            }
            PluginCategory::Simulator if tone_stack() => ScopeKind::Drive,
            _ => return None,
        },
    };
    Some(kind)
}

/// A delay's time, feedback and mix, if its time has a unit
fn echoes(info: &PluginInfo) -> Option<Echoes> {
    let mut time = None;
    let (mut feedback, mut mix, mut crossfade, mut sync) = (None, None, false, None);
    let mut ping_pong = None;
    for port in info.control_inputs() {
        let w = words(&port.name);
        let has = |names: &[&str]| has_any(&w, names);
        let unit = unit(port);
        let level = || Level {
            symbol: port.symbol.clone(),
            min: port.min,
            max: port.max,
            db: unit == "db",
        };
        let seconds = match unit.as_str() {
            "ms" => Some(0.001),
            "s" => Some(1.0),
            _ => None,
        };
        if let Some(role) = port.role.as_deref() {
            match role {
                "delayTime" => {
                    if let Some(seconds) = seconds {
                        time = Some((port.symbol.clone(), seconds));
                    }
                }
                "feedback" => feedback = Some(level()),
                "mix" | "wetLevel" => {
                    mix = Some(level());
                    crossfade = role == "mix";
                }
                "delayTempoDivision" => sync = Some(port.symbol.clone()),
                "pingPong" => ping_pong = Some(port.symbol.clone()),
                _ => {}
            }
            continue;
        }
        if port.toggled {
            if has(&["sync", "bpm", "tempo"]) {
                sync = Some(port.symbol.clone());
            } else if has(&["pingpong"]) || (has(&["ping"]) && has(&["pong"])) {
                ping_pong = Some(port.symbol.clone());
            }
        } else if has(&["time", "delay", "length"]) && !has(&["pre", "predelay"]) {
            let Some(seconds) = seconds else {
                continue;
            };
            time.get_or_insert((port.symbol.clone(), seconds));
        } else if has(&[
            "feedback",
            "feedb",
            "fb",
            "regen",
            "regeneration",
            "repeats",
        ]) {
            feedback.get_or_insert_with(level);
        } else if has(&["mix", "blend"]) || (has(&["dry"]) && has(&["wet"])) {
            mix = Some(level());
            crossfade = true;
        } else if has(&["wet"]) && mix.is_none() {
            mix = Some(level());
        }
    }
    let (time, seconds) = time?;
    Some(Echoes {
        time,
        seconds,
        feedback,
        mix,
        crossfade,
        sync,
        ping_pong,
    })
}

/// Words of an LFO's speed
const RATE_WORDS: [&str; 7] = ["rate", "speed", "frequency", "freq", "lfo", "tempo", "spin"];
/// Fastest LFO read as one, Hz: faster is a frequency of the sound
const FASTEST_LFO: f32 = 40.0;

/// Seconds per unit of a time control ("ms", "s"), if it is one
fn seconds_per_unit(port: &PortInfo) -> Option<f32> {
    match unit(port).as_str() {
        "ms" => Some(0.001),
        "s" => Some(1.0),
        _ => None,
    }
}

/// A 0 to 1 amount read from a control on its range
fn level(port: &PortInfo) -> Level {
    Level {
        symbol: port.symbol.clone(),
        min: port.min,
        max: port.max,
        db: unit(port) == "db",
    }
}

/// The waveforms of a list of them, if at least two are known (unknown
/// ones, as "Fractal", are not drawn)
fn waveform_choices(port: &PortInfo) -> Option<Vec<(f32, Option<Waveform>)>> {
    let options: Vec<_> = port
        .scale_points
        .iter()
        .map(|(label, value)| (*value, Waveform::named(label)))
        .collect();
    (options.iter().filter(|o| o.1.is_some()).count() >= 2).then_some(options)
}

/// The note values of a sync list, if at least two are ("Off": not synced)
fn division(port: &PortInfo) -> Option<Division> {
    let beats: Vec<_> = port
        .scale_points
        .iter()
        .filter_map(|(label, value)| Some((*value, note_beats(label)?)))
        .collect();
    (beats.len() >= 2).then(|| Division {
        control: port.symbol.clone(),
        beats,
    })
}

/// A modulation's LFO: its rate in Hz, and what else is understood (depth,
/// waveform, sync, stereo phase, phase meter). None without a single rate in
/// Hz slow enough to be an LFO: two LFOs (a rotary's horn and rotor) or a
/// rate without a unit are not drawn.
fn cycle(info: &PluginInfo) -> Option<Cycle> {
    let (mut rate, mut depth, mut shape, mut choice) = (None, None, None, None);
    let (mut sync, mut stereo, mut phase) = (None, None, None);
    let mut rates: Vec<&PortInfo> = Vec::new();
    let mut width = None;
    for port in info.control_inputs() {
        let w = words(&port.name);
        let has = |names: &[&str]| has_any(&w, names);
        if let Some(role) = port.role.as_deref() {
            match role {
                "lfoRate" => rate = Some(port),
                "lfoDepth" => depth = Some(level(port)),
                "lfoShape" => shape = Some(level(port)),
                "lfoWaveform" => {
                    choice = waveform_choices(port).map(|options| Wave::Choice {
                        control: port.symbol.clone(),
                        options,
                    })
                }
                "lfoTempoDivision" => sync = division(port),
                "stereoPhase" if unit(port).starts_with("deg") => {
                    stereo = Some(port.symbol.clone())
                }
                _ => {}
            }
            continue;
        }
        // A list of waveforms, marked as a list or not
        let waveforms = has(&["lfo", "wave", "waveform", "shape"])
            .then(|| waveform_choices(port))
            .flatten();
        if let Some(options) = waveforms {
            choice.get_or_insert(Wave::Choice {
                control: port.symbol.clone(),
                options,
            });
        } else if port.enumeration {
            if sync.is_none() {
                sync = division(port);
            }
        } else if port.toggled {
            continue;
        } else if unit(port).starts_with("deg") && has(&["phase", "stereo", "spread"]) {
            stereo.get_or_insert(port.symbol.clone());
        } else if has(&RATE_WORDS) {
            rates.push(port);
        } else if has(&["depth", "intensity", "amount"]) {
            depth.get_or_insert_with(|| level(port));
        } else if has(&["width"]) {
            width.get_or_insert_with(|| level(port));
        }
    }
    for port in info.ports.iter() {
        let lfo_phase = port.role.as_deref() == Some("lfoPhase")
            || (port.role.is_none() && words(&port.name) == ["lfo", "phase"]);
        if port.port_type == PortType::ControlOutput && lfo_phase {
            phase = Some(port.symbol.clone());
        }
    }
    // The one named a rate or after the LFO, else the only one
    let rate = rate.or_else(|| {
        let named: Vec<&PortInfo> = rates
            .iter()
            .copied()
            .filter(|p| has_any(&words(&p.name), &["rate", "lfo"]))
            .collect();
        match (named.as_slice(), rates.as_slice()) {
            ([one], _) | ([], [one]) => Some(*one),
            _ => None,
        }
    })?;
    if unit(rate) != "hz" || !(rate.max > 0.0 && rate.max <= FASTEST_LFO) {
        return None;
    }
    let stated = info.faceplate.as_ref().and_then(|f| f.waveform.as_deref());
    let wave = match (choice, stated, shape) {
        (Some(choice), _, _) => choice,
        (None, Some("SineToSquare"), Some(shape)) => Wave::Morph(shape),
        (None, Some(name), _) => Wave::Fixed(Waveform::named(name).unwrap_or(Waveform::Sine)),
        (None, None, _) => Wave::Fixed(Waveform::Sine),
    };
    Some(Cycle {
        rate: rate.symbol.clone(),
        depth: depth.or(width),
        wave,
        division: sync,
        stereo,
        phase,
    })
}

/// A reverb's decay: its time (RT60) in s or ms, and its pre-delay and the
/// decay of its low and high bands when it has them, and its swell when it
/// fades in after each note (an `openrig:modulationGain` meter of the
/// level it lets through, an `openrig:attack` rise). None without a decay
/// time in a unit (a "Length" from 0 to 1 says nothing of seconds).
fn decay(info: &PluginInfo) -> Option<Decay> {
    let (mut time, mut pre_delay) = (None, None);
    let (mut low, mut high) = (None, None);
    let (mut low_cross, mut high_cross) = (None, None);
    let mut rise = None;
    let band = |port: &PortInfo| BandDecay {
        control: port.symbol.clone(),
        seconds: seconds_per_unit(port),
        crossover: None,
    };
    for port in info
        .control_inputs()
        .filter(|p| !p.toggled && !p.enumeration)
    {
        let w = words(&port.name);
        let has = |names: &[&str]| has_any(&w, names);
        let hz = unit(port) == "hz";
        if let Some(role) = port.role.as_deref() {
            match role {
                "decay" => time = seconds_per_unit(port).map(|s| (port.symbol.clone(), s)),
                "preDelay" => pre_delay = seconds_per_unit(port).map(|s| (port.symbol.clone(), s)),
                "decayLow" => low = Some(band(port)),
                "decayHigh" => high = Some(band(port)),
                "crossoverLow" => low_cross = Some(port.symbol.clone()),
                "crossoverHigh" => high_cross = Some(port.symbol.clone()),
                "attack" => rise = seconds_per_unit(port).map(|s| (port.symbol.clone(), s)),
                _ => {}
            }
            continue;
        }
        let pre = has(&["predelay", "predly"]) || (has(&["pre"]) && has(&["delay"]));
        // "Low Mult" and "High Mult" (Dragonfly) multiply the decay
        let multiplier = unit(port) == "x" || has(&["mult", "multiplier"]);
        let decays = has(&["decay", "rt", "rt60"]) || multiplier;
        if pre {
            if let Some(s) = seconds_per_unit(port) {
                pre_delay.get_or_insert((port.symbol.clone(), s));
            }
        } else if hz && has(&["cross", "crossover", "xover"]) && has(&["low", "lo"]) {
            low_cross.get_or_insert(port.symbol.clone());
        } else if hz && has(&["cross", "crossover", "xover"]) && has(&["high", "hi"]) {
            high_cross.get_or_insert(port.symbol.clone());
        } else if decays && has(&["low", "lo"]) {
            low.get_or_insert_with(|| band(port));
        } else if decays && has(&["high", "hi"]) {
            high.get_or_insert_with(|| band(port));
        } else if has(&["decay", "rt60"]) && !multiplier {
            if let Some(s) = seconds_per_unit(port) {
                time.get_or_insert((port.symbol.clone(), s));
            }
        }
    }
    let (time, seconds) = time?;
    let with_cross = |band: Option<BandDecay>, cross: Option<String>| {
        band.map(|b| BandDecay {
            crossover: cross,
            ..b
        })
    };
    Some(Decay {
        time,
        seconds,
        pre_delay,
        low: with_cross(low, low_cross),
        high: with_cross(high, high_cross),
        swell: info
            .ports
            .iter()
            .find(|p| {
                p.port_type == PortType::ControlOutput
                    && p.role.as_deref() == Some("modulationGain")
            })
            .map(|p| Swell {
                rise,
                level: p.symbol.clone(),
            }),
    })
}

/// Lowest top of a cutoff's range read as one, Hz: a range ending lower is
/// a fraction of the sample rate (lv2:sampleRate), or no cutoff
const LOWEST_CUTOFF_TOP: f32 = 1000.0;

/// A filter's cutoff in Hz, and its resonance. None without a cutoff in Hz,
/// or for an EQ not read as one (several bands, one handle would mislead):
/// its response is drawn all the same, with nothing to drag.
fn cutoff(info: &PluginInfo) -> Option<Cutoff> {
    if info.class.contains("EQPlugin") {
        return None;
    }
    let (mut frequency, mut resonance) = (None, None);
    for port in info
        .control_inputs()
        .filter(|p| !p.toggled && !p.enumeration)
    {
        let w = words(&port.name);
        let has = |names: &[&str]| has_any(&w, names);
        match port.role.as_deref() {
            Some("resonance") => resonance = Some(level(port)),
            Some(_) => {}
            None if unit(port) == "hz"
                && port.max >= LOWEST_CUTOFF_TOP
                && has(&FREQ_WORDS)
                && !has(&["lfo", "rate", "speed", "max", "min", "range"]) =>
            {
                frequency.get_or_insert(port.symbol.clone());
            }
            None if has(&["res", "resonance", "q", "emphasis"]) => {
                resonance.get_or_insert_with(|| level(port));
            }
            None => {}
        }
    }
    Some(Cutoff {
        frequency: frequency?,
        resonance,
    })
}

/// A wah's or envelope filter's sweep, from the roles it states
/// (`openrig:SweepView`): its two ends in Hz, and the pedal setting it or
/// a meter of where it is. None without them: a sweep has no names to be
/// read from that a plain filter's cutoff would not match first.
fn sweep(info: &PluginInfo) -> Option<Sweep> {
    let (mut low, mut high, mut pedal, mut resonance) = (None, None, None, None);
    for port in info.control_inputs() {
        match port.role.as_deref() {
            Some("sweepLow") if unit(port) == "hz" => low = Some(port.symbol.clone()),
            Some("sweepHigh") if unit(port) == "hz" => high = Some(port.symbol.clone()),
            Some("pedalPosition") => pedal = Some(level(port)),
            Some("resonance") => resonance = Some(port.symbol.clone()),
            _ => {}
        }
    }
    let position = info
        .ports
        .iter()
        .find(|p| {
            p.port_type == PortType::ControlOutput && p.role.as_deref() == Some("sweepPosition")
        })
        .map(|p| p.symbol.clone());
    if pedal.is_none() && position.is_none() {
        return None;
    }
    Some(Sweep {
        low: low?,
        high: high?,
        pedal,
        position,
        resonance,
    })
}

/// A drive's or amp's tone stack: its controls named bass, mid, treble, or
/// tone, each found once (two basses, as on a two-channel amp, are not
/// drawn). Low and high are the bass and treble of a stack with a mid
/// ("Low", "Middle", "High"); alone they say too little. A tone knob beside a
/// treble is not drawn (it is something else: a cabinet's, a switch's
/// amount). Frequencies ("Mid Freq"), cuts and switches are not tone knobs.
fn tone_stack(info: &PluginInfo) -> Option<ToneStack> {
    // Each band once, with its port (none if named twice), low and high
    // apart until a mid is known
    let mut found: Vec<(Tone, bool, Option<&PortInfo>)> = Vec::new();
    for port in info
        .control_inputs()
        .filter(|p| !p.toggled && !p.enumeration && p.max > p.min && unit(p) != "hz")
    {
        let w = words(&port.name);
        let has = |names: &[&str]| has_any(&w, names);
        if has(&FREQ_WORDS) || has(&["cut", "pass", "shelf"]) {
            continue;
        }
        let (band, plain) = if has(&["bass"]) {
            (Tone::Bass, true)
        } else if has(&["mid", "mids", "middle"]) {
            (Tone::Mid, true)
        } else if has(&["treble", "treb"]) {
            (Tone::Treble, true)
        } else if has(&["tone"]) {
            (Tone::Tone, true)
        } else if has(&["low"]) {
            (Tone::Bass, false)
        } else if has(&["high"]) {
            (Tone::Treble, false)
        } else {
            continue;
        };
        match found.iter_mut().find(|(b, p, _)| *b == band && *p == plain) {
            // Twice: which one is unknown
            Some(seen) => seen.2 = None,
            None => found.push((band, plain, Some(port))),
        }
    }
    let named = |band: Tone| found.iter().any(|&(b, plain, _)| b == band && plain);
    let (mid, treble) = (named(Tone::Mid), named(Tone::Treble) || named(Tone::Bass));
    let mut bands: Vec<ToneBand> = found
        .iter()
        .filter(|&&(band, plain, _)| match (band, plain) {
            (Tone::Tone, _) => !named(Tone::Treble),
            (_, true) => true,
            // Low and high: with a mid, and no bass or treble named so
            (_, false) => mid && !treble,
        })
        .filter_map(|&(band, _, port)| {
            Some(ToneBand {
                band,
                // Where the knob is on its range, even in dB
                level: Level {
                    db: false,
                    ..level(port?)
                },
            })
        })
        .collect();
    bands.sort_by(|a, b| a.band.frequency().total_cmp(&b.band.frequency()));
    (!bands.is_empty()).then_some(ToneStack { bands })
}

/// Widest shift read as semitones: a wider range is something else
const WIDEST_SHIFT: f32 = 48.0;

/// A pitch shifter's shift: stated (`openrig:pitchShift`), else a control in
/// semitones or cents, else one named so ("Semitone Shift", "Note") on a
/// range around 0, else a frequency ratio around 1. Speeds ("Rate Shift")
/// and detune amounts without a unit are not shifts.
fn shift(info: &PluginInfo) -> Option<Shift> {
    let mut best: Option<(u8, Shift)> = None;
    for port in info
        .control_inputs()
        .filter(|p| !p.toggled && !p.enumeration)
    {
        let w = words(&port.name);
        let has = |names: &[&str]| has_any(&w, names);
        let unit_name = unit(port);
        let semitone_unit =
            ["semitone12tet", "semi", "semitones", "st"].contains(&unit_name.as_str());
        let cents = ["cent", "cents"].contains(&unit_name.as_str());
        let around_zero = port.min < 0.0
            && port.max > 0.0
            && port.min >= -WIDEST_SHIFT
            && port.max <= WIDEST_SHIFT;
        let found = match port.role.as_deref() {
            Some("pitchShift") if cents => Some((0, ShiftUnit::Cents)),
            Some("pitchShift") => Some((0, ShiftUnit::Semitones)),
            Some(_) => None,
            None if has(&["rate", "speed", "time", "bend"]) => None,
            None if cents => Some((1, ShiftUnit::Cents)),
            None if semitone_unit => Some((1, ShiftUnit::Semitones)),
            None if around_zero
                && has(&["semitone", "semitones", "semi", "transpose", "interval"]) =>
            {
                Some((2, ShiftUnit::Semitones))
            }
            None if around_zero && has(&["note", "pitch", "shift"]) => {
                Some((3, ShiftUnit::Semitones))
            }
            None if has(&["ratio"]) && port.min > 0.0 && port.min < 1.0 && port.max > 1.0 => {
                Some((3, ShiftUnit::Ratio))
            }
            None => None,
        };
        let Some((rank, shift_unit)) = found else {
            continue;
        };
        if best.as_ref().is_none_or(|(r, _)| rank < *r) {
            best = Some((
                rank,
                Shift {
                    control: port.symbol.clone(),
                    unit: shift_unit,
                },
            ));
        }
    }
    best.map(|(_, shift)| shift)
}

/// Named values of a ratio control that are ratios ("1:4", "4:1", "Lim"):
/// (value, 1 / ratio), by value, if there are at least two
fn ratio_scale(port: &PortInfo) -> Vec<(f32, f32)> {
    let mut scale: Vec<(f32, f32)> = port
        .scale_points
        .iter()
        .filter_map(|(label, value)| {
            let label = label.trim().to_lowercase();
            if ["lim", "limit", "limiter", "inf", "∞"].contains(&label.as_str()) {
                return Some((*value, 0.0));
            }
            let (a, b) = label.split_once(':')?;
            let (a, b): (f32, f32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
            (a > 0.0 && b > 0.0).then(|| (*value, a.min(b) / a.max(b)))
        })
        .collect();
    scale.sort_by(|a, b| a.0.total_cmp(&b.0));
    if scale.len() < 2 {
        scale.clear();
    }
    scale
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::scanner::PortType;

    fn control(name: &str, symbol: &str, unit: Option<&str>) -> PortInfo {
        PortInfo {
            name: name.into(),
            symbol: symbol.into(),
            port_type: PortType::ControlInput,
            unit: unit.map(str::to_string),
            max: 1.0,
            ..Default::default()
        }
    }

    fn plugin(class: &str, ports: Vec<PortInfo>) -> PluginInfo {
        PluginInfo {
            uri: "urn:test".into(),
            name: "Test".into(),
            author: String::new(),
            // As the scan reads it
            category: PluginCategory::from_lv2_class(class),
            class: class.into(),
            num_audio_inputs: 1,
            num_audio_outputs: 1,
            num_control_ports: ports.len(),
            ports,
            file_params: Vec::new(),
            presets: Vec::new(),
            faceplate: None,
        }
    }

    #[test]
    fn words_split_names_and_symbols() {
        assert_eq!(words("HPfreq"), ["hpfreq"]);
        assert_eq!(words("LowPass"), ["low", "pass"]);
        assert_eq!(words("Gain 1"), ["gain", "1"]);
        assert_eq!(words("Gain1"), ["gain", "1"]);
        assert_eq!(words("Lowshelf Frequency"), ["lowshelf", "frequency"]);
        assert_eq!(words("1 kHz"), ["1", "k", "hz"]);
    }

    #[test]
    fn fil4_is_read_as_its_eight_bands() {
        let fil4 = catalog::entries()
            .iter()
            .find(|e| e.id == "x42-fil4")
            .unwrap();
        let eq = eq(&fil4.info).expect("fil4 is an EQ");
        let shapes: Vec<Shape> = eq.bands.iter().map(|b| b.shape).collect();
        assert_eq!(
            shapes,
            [
                Shape::Highpass,
                Shape::Lowpass,
                Shape::Lowshelf,
                Shape::Peak,
                Shape::Peak,
                Shape::Peak,
                Shape::Peak,
                Shape::Highshelf
            ]
        );
        assert_eq!(eq.enable.as_deref(), Some("enable"));
        assert_eq!(eq.gain.as_deref(), Some("gain"));
        let peak = &eq.bands[3];
        assert_eq!(
            (
                peak.freq.control(),
                peak.gain.as_deref(),
                peak.switch.as_deref(),
                peak.q_unit
            ),
            (Some("freq1"), Some("gain1"), Some("sec1"), QUnit::Octaves)
        );
        assert_eq!(eq.bands[2].shelf_q_unit, QUnit::Slope);
    }

    #[test]
    fn a_frequency_in_khz_is_read_in_hz() {
        let ports = vec![
            control("Freq", "f", Some("kHz")),
            control("Gain", "g", Some("dB")),
        ];
        let ports = ports
            .into_iter()
            .map(|p| PortInfo {
                name: format!("Peak {}", p.name),
                ..p
            })
            .collect();
        let eq = eq(&plugin("ParaEQPlugin", ports)).unwrap();
        let band = &eq.bands[0];
        assert_eq!(band.freq_scale, 1000.0);
        let state = band.state(&|s: &str| (s == "f").then_some(2.0));
        assert_eq!(state.freq, 2000.0);
    }

    #[test]
    fn graphic_eq_bands_have_fixed_frequencies() {
        let ports = ["63 Hz", "250 Hz", "1 kHz", "4k"]
            .iter()
            .enumerate()
            .map(|(i, n)| control(n, &format!("g{i}"), Some("dB")))
            .collect();
        let eq = eq(&plugin("MultiEQPlugin", ports)).unwrap();
        let freqs: Vec<Value> = eq.bands.iter().map(|b| b.freq.clone()).collect();
        assert_eq!(
            freqs,
            [63.0, 250.0, 1000.0, 4000.0].map(Value::Fixed).to_vec()
        );
    }

    #[test]
    fn a_type_list_gives_the_band_its_shapes() {
        let mut kind = control("Filter type 0", "ft_0", None);
        kind.enumeration = true;
        kind.scale_points = vec![
            ("Off".into(), 0.0),
            ("Bell".into(), 1.0),
            ("Hi-pass".into(), 2.0),
            ("Lo-shelf".into(), 3.0),
        ];
        let ports = vec![
            kind,
            control("Frequency 0", "f_0", Some("Hz")),
            control("Gain 0", "g_0", Some("dB")),
            control("Quality 0", "q_0", None),
        ];
        let eq = eq(&plugin("ParaEQPlugin", ports)).unwrap();
        assert_eq!(eq.bands.len(), 1);
        assert_eq!(eq.bands[0].shape_choice.as_ref().unwrap().options.len(), 4);
    }

    #[test]
    fn only_eqs_the_curve_can_draw_whole_get_one() {
        let mut eqs: Vec<&str> = catalog::entries()
            .iter()
            .filter(|e| eq(&e.info).is_some())
            .map(|e| e.id.as_str())
            .collect();
        eqs.sort_unstable();
        // Airwindows EQ is an EQ, but its bass, mid and treble have no
        // frequency to place them at: its measured response shows instead
        assert_eq!(eqs, ["caps-eq4p", "orfx-graphic-eq", "x42-fil4"]);
        let find = |id: &str| &catalog::entries().iter().find(|e| e.id == id).unwrap().info;
        assert!(matches!(
            infer(find("airwindows-eq")),
            Some(PluginView::Scope(_))
        ));
    }

    #[test]
    fn a_cutoff_given_in_fractions_of_the_sample_rate_gets_its_handle() {
        let find = |id: &str| &catalog::entries().iter().find(|e| e.id == id).unwrap().info;
        let ladder = find("fomp-moogladder");
        let freq = ladder
            .control_inputs()
            .find(|p| p.symbol == "freq")
            .unwrap();
        assert_eq!((freq.max, freq.default), (24_000.0, 440.0));
        let Some(PluginView::Scope(scope)) = infer(ladder) else {
            panic!("no scope for the ladder");
        };
        assert_eq!(scope.cutoff().map(|c| c.frequency.as_str()), Some("freq"));
    }

    #[test]
    fn band_names_with_a_decimal_frequency_are_placed() {
        let find = |id: &str| &catalog::entries().iter().find(|e| e.id == id).unwrap().info;
        let graphic = eq(find("orfx-graphic-eq")).expect("OR Graphic EQ");
        let freqs: Vec<f32> = graphic
            .bands
            .iter()
            .map(|b| match b.freq {
                Value::Fixed(f) => f,
                Value::Control(_) => 0.0,
            })
            .collect();
        assert_eq!(freqs, [100.0, 200.0, 400.0, 800.0, 1600.0, 3200.0, 6400.0]);
    }

    #[test]
    fn a_band_mode_list_gives_the_shape_and_its_bandwidth_unit() {
        let find = |id: &str| &catalog::entries().iter().find(|e| e.id == id).unwrap().info;
        let eq4p = eq(find("caps-eq4p")).expect("CAPS Eq4p");
        let a = &eq4p.bands[0];
        let at = |mode: f32| a.state(&move |s: &str| (s == "a_mode").then_some(mode));
        assert_eq!(
            (at(0.0).shape, at(0.0).q_unit),
            (Shape::Lowshelf, QUnit::Slope)
        );
        assert_eq!(
            (at(1.0).shape, at(1.0).q_unit),
            (Shape::Peak, QUnit::Octaves)
        );
        assert_eq!(
            (at(2.0).shape, at(2.0).q_unit),
            (Shape::Highshelf, QUnit::Slope)
        );
        assert!(!at(-1.0).on);
    }

    #[test]
    fn dynamics_plugins_are_read_as_their_curve() {
        let find = |id: &str| &catalog::entries().iter().find(|e| e.id == id).unwrap().info;
        let comp = dynamics(find("zam-comp")).expect("ZamComp");
        assert_eq!(
            (
                comp.kind,
                comp.threshold.as_str(),
                comp.ratio.as_deref(),
                comp.knee.as_deref(),
                comp.makeup.as_deref()
            ),
            (
                Kind::Compressor,
                "thr",
                Some("rat"),
                Some("kn"),
                Some("mak")
            )
        );
        let gate = dynamics(find("zam-gate")).expect("ZamGate");
        assert_eq!(
            (gate.kind, gate.range.as_deref()),
            (Kind::Gate, Some("close"))
        );
        let dpl = dynamics(find("x42-dpl")).expect("dpl");
        assert_eq!(
            (dpl.kind, dpl.input_gain.as_deref(), dpl.enable.as_deref()),
            (Kind::Limiter, Some("gain"), Some("enable"))
        );
        assert!(dynamics(find("x42-fil4")).is_none());
    }

    #[test]
    fn a_reduction_output_is_found() {
        let mut gr = control("Gain Reduction", "gr", None);
        gr.port_type = PortType::ControlOutput;
        gr.max = 20.0;
        let ports = vec![
            control("Threshold", "thr", Some("dB")),
            control("Ratio", "rat", None),
            gr,
        ];
        let d = dynamics(&plugin("CompressorPlugin", ports.clone())).unwrap();
        assert_eq!(d.reduction.as_deref(), Some("gr"));
        // A 0..1 factor is not a reduction in dB: it is measured instead
        let mut ports = ports;
        ports[2].max = 1.0;
        let d = dynamics(&plugin("CompressorPlugin", ports)).unwrap();
        assert_eq!(d.reduction, None);
    }

    #[test]
    fn a_ratio_named_by_its_values_is_mapped() {
        // x42-darc: a 0 to 1 control, its values named as ratios
        let mut ratio = control("Ratio", "Ratio", None);
        ratio.scale_points = [("Lim", 1.0), ("1:4", 0.75), ("1:2", 0.5), ("soft", 0.1)]
            .map(|(l, v)| (l.to_string(), v))
            .to_vec();
        let ports = vec![
            control("Input Gain", "inputgain", Some("dB")),
            control("Threshold", "threshold", Some("dB")),
            ratio,
        ];
        let d = dynamics(&plugin("CompressorPlugin", ports)).unwrap();
        assert_eq!(d.input_gain.as_deref(), Some("inputgain"));
        assert_eq!(d.ratio_scale, [(0.5, 0.5), (0.75, 0.25), (1.0, 0.0)]);
    }

    #[test]
    fn a_delay_with_a_time_in_ms_gets_its_echoes() {
        let find = |id: &str| &catalog::entries().iter().find(|e| e.id == id).unwrap().info;
        let delay = scope(find("zam-delay")).expect("ZamDelay");
        let echoes = delay.echoes().cloned().expect("echoes");
        assert_eq!(
            (
                echoes.time.as_str(),
                echoes.seconds,
                echoes.feedback.map(|f| f.symbol),
                echoes.mix.map(|m| m.symbol),
                echoes.crossfade,
                echoes.sync.as_deref()
            ),
            (
                "time",
                0.001,
                Some("feedb".into()),
                Some("drywet".into()),
                true,
                Some("sync")
            )
        );
        let kinds: Vec<_> = [
            "mverb",
            "gx-tubescreamer",
            "caps-phaser2",
            "caps-cabinet4",
            "caps-ampvts",
        ]
        .iter()
        .map(|id| scope(find(id)).map(|s| s.kind))
        .collect();
        use ScopeKind::*;
        assert_eq!(
            kinds,
            [
                Some(Reverb),
                Some(Drive),
                Some(Modulation),
                Some(Cabinet),
                Some(Drive)
            ]
        );
        // An EQ is drawn as one, before its response
        assert!(matches!(infer(find("x42-fil4")), Some(PluginView::Eq(_))));
    }

    /// An OpenRig FX plugin stating `view`, its ports with their roles
    fn stated(view: Option<View>, ports: Vec<(PortInfo, Option<&str>)>) -> PluginInfo {
        let ports = ports
            .into_iter()
            .map(|(port, role)| PortInfo {
                role: role.map(str::to_string),
                ..port
            })
            .collect();
        PluginInfo {
            uri: "https://openrig.eu/plugins/test".into(),
            faceplate: Some(crate::plugins::faceplate::Faceplate {
                plate: None,
                name: "Test".into(),
                short_name: "Test".into(),
                tagline: String::new(),
                view,
                waveform: None,
            }),
            ..plugin("", ports)
        }
    }

    #[test]
    fn stated_views_get_their_scope() {
        let kind = |view| scope(&stated(Some(view), Vec::new())).map(|s| s.kind);
        assert_eq!(kind(View::Lfo), Some(ScopeKind::Modulation));
        assert_eq!(kind(View::Sweep), Some(ScopeKind::Filter));
        assert_eq!(kind(View::DecayCurve), Some(ScopeKind::Reverb));
        assert_eq!(kind(View::Pitch), None);
    }

    /// A control with its range
    fn ranged(name: &str, symbol: &str, unit: Option<&str>, min: f32, max: f32) -> PortInfo {
        PortInfo {
            min,
            max,
            ..control(name, symbol, unit)
        }
    }

    #[test]
    fn lfos_are_read_from_a_single_rate_in_hz() {
        // TAP Tremolo
        let tremolo = plugin(
            "ModulatorPlugin",
            vec![
                ranged("Frequency", "freq", Some("hz"), 0.0, 20.0),
                ranged("Depth", "depth", Some("pc"), 0.0, 100.0),
                ranged("Gain", "gain", Some("db"), -70.0, 20.0),
            ],
        );
        let c = scope(&tremolo)
            .and_then(|s| s.cycle().cloned())
            .expect("TAP Tremolo");
        assert_eq!(c.rate, "freq");
        assert_eq!(c.depth.map(|d| d.symbol).as_deref(), Some("depth"));
        assert_eq!(c.wave, Wave::Fixed(Waveform::Sine));

        // CS Phaser: the sweep's "Frequency" has no unit, the LFO's is in
        // Hz, and its waveforms are listed without lv2:enumeration
        let mut waveform = ranged("LFO waveform", "wave", None, -1.0, 1.0);
        waveform.scale_points = vec![
            ("Falling Saw".into(), -1.0),
            ("Triangle".into(), 0.0),
            ("Rising Saw".into(), 1.0),
        ];
        let phaser = plugin(
            "PhaserPlugin",
            vec![
                ranged("Frequency", "freq", None, -6.0, 6.0),
                ranged("LFO frequency", "lfo", Some("hz"), 0.01, 30.0),
                waveform,
                ranged("Modulation gain", "mod", None, 0.0, 10.0),
            ],
        );
        let c = scope(&phaser)
            .and_then(|s| s.cycle().cloned())
            .expect("CS Phaser");
        assert_eq!(c.rate, "lfo");
        assert!(matches!(c.wave, Wave::Choice { ref control, .. } if control == "wave"));

        // TAP AutoPanner: a spatial plugin moved by an LFO
        let autopan = plugin(
            "SpatialPlugin",
            vec![
                ranged("Frequency", "freq", Some("hz"), 0.0, 20.0),
                ranged("Depth", "depth", Some("pc"), 0.0, 100.0),
            ],
        );
        assert!(scope(&autopan).is_some_and(|s| s.cycle().is_some()));
        let width = plugin(
            "SpatialPlugin",
            vec![ranged("Width", "w", Some("pc"), 0.0, 100.0)],
        );
        assert_eq!(scope(&width), None);
    }

    #[test]
    fn two_lfos_or_a_rate_without_unit_draw_no_cycle() {
        // TAP Rotary Speaker: a horn and a rotor
        let rotary = plugin(
            "ModulatorPlugin",
            vec![
                ranged("Horn Frequency", "horn", Some("hz"), 0.0, 30.0),
                ranged("Rotor Frequency", "rotor", Some("hz"), 0.0, 30.0),
            ],
        );
        let s = scope(&rotary).expect("a modulation");
        assert_eq!(s.cycle(), None);
        // CAPS PhaserII: a rate from 0 to 1
        let find = |id: &str| &catalog::entries().iter().find(|e| e.id == id).unwrap().info;
        assert!(scope(find("caps-phaser2")).is_some_and(|s| s.cycle().is_none()));
        // A frequency of the sound is no LFO
        let filter = plugin(
            "ModulatorPlugin",
            vec![ranged("Frequency", "f", Some("hz"), 20.0, 20000.0)],
        );
        assert!(scope(&filter).is_some_and(|s| s.cycle().is_none()));
    }

    #[test]
    fn reverbs_are_read_from_a_decay_in_seconds() {
        // Dragonfly Hall: multipliers of the decay for the low and high
        // bands, with their crossovers
        let hall = plugin(
            "ReverbPlugin",
            vec![
                ranged("Size", "size", Some("m"), 10.0, 60.0),
                ranged("Predelay", "delay", Some("ms"), 0.0, 100.0),
                ranged("Low Cross", "low_xo", Some("hz"), 200.0, 1200.0),
                ranged("Low Mult", "low_mult", Some("X"), 0.5, 2.5),
                ranged("High Cross", "high_xo", Some("hz"), 1000.0, 16000.0),
                ranged("High Mult", "high_mult", Some("X"), 0.2, 1.2),
                ranged("Spin", "spin", Some("hz"), 0.0, 10.0),
                ranged("Decay", "decay", Some("s"), 0.1, 10.0),
            ],
        );
        let d = scope(&hall)
            .and_then(|s| s.decay().cloned())
            .expect("Dragonfly Hall");
        assert_eq!((d.time.as_str(), d.seconds), ("decay", 1.0));
        assert_eq!(d.pre_delay, Some(("delay".into(), 0.001)));
        let low = d.low.expect("low band");
        assert_eq!(
            (low.control.as_str(), low.seconds, low.crossover.as_deref()),
            ("low_mult", None, Some("low_xo"))
        );
        assert_eq!(d.high.map(|h| h.control).as_deref(), Some("high_mult"));

        // TAP Reverberator: a decay in ms, nothing else
        let tap = plugin(
            "ReverbPlugin",
            vec![
                ranged("Decay", "decay", Some("ms"), 0.0, 10000.0),
                ranged("Dry Level", "dry", Some("db"), -70.0, 10.0),
            ],
        );
        let d = scope(&tap)
            .and_then(|s| s.decay().cloned())
            .expect("TAP Reverberator");
        assert_eq!((d.seconds, d.pre_delay, d.low), (0.001, None, None));

        // MVerb: a decay in percent says nothing of seconds
        let mverb = plugin(
            "ReverbPlugin",
            vec![ranged("Decay", "decay", Some("pc"), 0.0, 100.0)],
        );
        assert!(scope(&mverb).is_some_and(|s| s.decay().is_none()));
    }

    #[test]
    fn or_fx_state_their_lfo_and_decay_by_roles() {
        // OR Tremolo: a sine morphed to a square by its shape
        let mut tremolo = stated(
            Some(View::Lfo),
            vec![
                (
                    ranged("Speed", "rate", Some("hz"), 0.1, 20.0),
                    Some("lfoRate"),
                ),
                (
                    ranged("Amount", "depth", Some("pc"), 0.0, 100.0),
                    Some("lfoDepth"),
                ),
                (
                    ranged("Shape", "shape", Some("pc"), 0.0, 100.0),
                    Some("lfoShape"),
                ),
            ],
        );
        if let Some(face) = tremolo.faceplate.as_mut() {
            face.waveform = Some("SineToSquare".into());
        }
        let c = scope(&tremolo)
            .and_then(|s| s.cycle().cloned())
            .expect("OR Tremolo");
        assert!(matches!(c.wave, Wave::Morph(ref l) if l.symbol == "shape"));
        // OR Plate: band decays multiplying the decay
        let plate = stated(
            Some(View::DecayCurve),
            vec![
                (ranged("Time", "decay", Some("s"), 0.3, 20.0), Some("decay")),
                (ranged("Lows", "low", None, 0.25, 2.0), Some("decayLow")),
                (ranged("Highs", "high", None, 0.1, 1.0), Some("decayHigh")),
                (
                    ranged("Split", "xo", Some("hz"), 50.0, 1000.0),
                    Some("crossoverLow"),
                ),
            ],
        );
        let d = scope(&plate)
            .and_then(|s| s.decay().cloned())
            .expect("OR Plate");
        assert_eq!(d.low.and_then(|b| b.crossover).as_deref(), Some("xo"));
        assert!(d.high.is_some_and(|b| b.seconds.is_none()));
        assert!(d.swell.is_none());
        // OR Swell: a rise in ms and a meter of the level it lets through
        let mut level = ranged("Swell level", "swell_gain", None, 0.0, 1.0);
        level.port_type = PortType::ControlOutput;
        let swell = stated(
            Some(View::DecayCurve),
            vec![
                (
                    ranged("Rise", "rise", Some("ms"), 50.0, 4000.0),
                    Some("attack"),
                ),
                (
                    ranged("Decay", "decay", Some("s"), 0.5, 20.0),
                    Some("decay"),
                ),
                (level, Some("modulationGain")),
            ],
        );
        let s = scope(&swell)
            .and_then(|s| s.decay()?.swell.clone())
            .expect("OR Swell");
        assert_eq!(s.level, "swell_gain");
        assert_eq!(s.rise, Some(("rise".into(), 0.001)));
    }

    #[test]
    fn or_fx_state_their_sweep_by_roles() {
        let sweep_ports = |pedal: bool| {
            let mut ports = vec![
                (
                    ranged("Heel", "low", Some("hz"), 200.0, 800.0),
                    Some("sweepLow"),
                ),
                (
                    ranged("Toe", "high", Some("hz"), 1000.0, 4000.0),
                    Some("sweepHigh"),
                ),
                (
                    ranged("Resonance", "resonance", None, 1.0, 12.0),
                    Some("resonance"),
                ),
            ];
            if pedal {
                ports.push((
                    ranged("Pedal", "pedal", Some("pc"), 0.0, 100.0),
                    Some("pedalPosition"),
                ));
            }
            let mut meter = ranged("Sweep", "sweep", None, 0.0, 1.0);
            meter.port_type = PortType::ControlOutput;
            ports.push((meter, Some("sweepPosition")));
            ports
        };
        // OR Wah: a pedal, and a meter of where its smoothing has it
        let wah = scope(&stated(Some(View::Sweep), sweep_ports(true)))
            .and_then(|s| s.sweep().cloned())
            .expect("OR Wah");
        assert_eq!(wah.pedal.map(|p| p.symbol).as_deref(), Some("pedal"));
        assert_eq!(wah.position.as_deref(), Some("sweep"));
        assert_eq!(wah.resonance.as_deref(), Some("resonance"));
        // OR Envelope Filter: the envelope moves it, no pedal
        let envelope = scope(&stated(Some(View::Sweep), sweep_ports(false)))
            .and_then(|s| s.sweep().cloned())
            .expect("OR Envelope Filter");
        assert!(envelope.pedal.is_none());
        // Without either end, no sweep
        let mut ends = sweep_ports(true);
        ends.remove(1);
        assert!(scope(&stated(Some(View::Sweep), ends)).is_some_and(|s| s.sweep().is_none()));
    }

    #[test]
    fn a_step_grid_is_drawn_from_its_stream_alone() {
        // OR Splinter: a stutter whose grid port streams one bar in 96 cells
        let grid = |content: &str, channels| PortInfo {
            index: 21,
            symbol: "grid".into(),
            port_type: PortType::AtomOutput,
            stream: Some(Stream {
                content: content.into(),
                length: 96,
                channels,
                rate: 30.0,
            }),
            ..PortInfo::default()
        };
        let slice = control("Slice", "slice", None);
        let splinter = stated(
            Some(View::StepGrid),
            vec![(slice.clone(), None), (grid("StepGrid", 3), None)],
        );
        let stream = step_grid(&splinter).expect("step grid");
        assert_eq!((stream.length, stream.rate), (96, 30.0));
        // Its class says delay: no echoes drawn from guesses
        assert_eq!(scope(&splinter), None);
        assert_eq!((eq(&splinter), dynamics(&splinter)), (None, None));
        // Stated without such a stream: no view at all
        for ports in [
            vec![(slice.clone(), None)],
            vec![(slice.clone(), None), (grid("ModulationCycle", 3), None)],
            vec![(slice.clone(), None), (grid("StepGrid", 2), None)],
        ] {
            assert_eq!(step_grid(&stated(Some(View::StepGrid), ports)), None);
        }
        // A stream alone does not make a step grid
        assert_eq!(
            step_grid(&stated(None, vec![(grid("StepGrid", 3), None)])),
            None
        );
    }

    #[test]
    fn a_stated_view_and_roles_win_over_inference() {
        // Names that say nothing, a class that says something else: the
        // view and roles stated are what count
        let comp = stated(
            Some(View::Compressor),
            vec![
                (control("A", "a", Some("db")), Some("threshold")),
                (control("B", "b", None), Some("ratio")),
                (control("Output", "c", Some("db")), Some("mix")),
                (control("Level", "d", Some("db")), Some("makeup")),
            ],
        );
        let d = dynamics(&comp).expect("stated compressor");
        assert_eq!((d.kind, d.threshold.as_str()), (Kind::Compressor, "a"));
        assert_eq!(
            (d.ratio.as_deref(), d.makeup.as_deref()),
            (Some("b"), Some("d"))
        );
        assert_eq!(eq(&comp), None);
        assert_eq!(scope(&comp), None);

        let toggle = |name: &str, symbol: &str| PortInfo {
            toggled: true,
            ..control(name, symbol, None)
        };
        let echo = stated(
            Some(View::EchoTimeline),
            vec![
                (control("Time", "time", Some("ms")), Some("delayTime")),
                (control("Level", "level", Some("%")), Some("wetLevel")),
                (control("Repeats", "fb", Some("%")), Some("feedback")),
                (toggle("Wide", "wide"), Some("pingPong")),
            ],
        );
        let echoes = scope(&echo)
            .and_then(|s| s.echoes().cloned())
            .expect("echoes");
        assert_eq!(echoes.mix.map(|m| m.symbol).as_deref(), Some("level"));
        assert!(!echoes.crossfade);
        assert_eq!(echoes.ping_pong.as_deref(), Some("wide"));

        // A view the app does not draw leaves it to inference
        let lfo = stated(
            None,
            vec![(control("Rate", "rate", Some("hz")), Some("lfoRate"))],
        );
        assert_eq!(dynamics(&lfo), None);
    }

    #[test]
    fn a_ping_pong_switch_is_read_from_its_name() {
        let toggle = |name: &str, symbol: &str| PortInfo {
            toggled: true,
            ..control(name, symbol, None)
        };
        let delay = plugin(
            "DelayPlugin",
            vec![
                control("Time", "time", Some("ms")),
                toggle("Ping-Pong", "pp"),
            ],
        );
        let echoes = scope(&delay)
            .and_then(|s| s.echoes().cloned())
            .expect("echoes");
        assert_eq!(echoes.ping_pong.as_deref(), Some("pp"));
    }

    #[test]
    fn built_in_blocks_get_their_scope() {
        let kinds: Vec<_> = crate::plugins::scanner::builtin_plugins()
            .iter()
            .map(|p| (p.name.clone(), scope(p).map(|s| s.kind)))
            .collect();
        for (name, kind) in kinds {
            let expected = match name.as_str() {
                "Cabinet" => Some(ScopeKind::Cabinet),
                "Space" => Some(ScopeKind::Reverb),
                "Amp" | "Amp + Cab" | "Pedal" => Some(ScopeKind::Drive),
                _ => None,
            };
            assert_eq!(kind, expected, "{name}");
        }
    }

    fn simulator(name: &str, ports: Vec<PortInfo>) -> PluginInfo {
        PluginInfo {
            name: name.into(),
            category: PluginCategory::Simulator,
            ..plugin("SimulatorPlugin", ports)
        }
    }

    #[test]
    fn simulators_are_read_from_their_name_and_tone_controls() {
        let knob = |name: &str| control(name, &name.to_lowercase(), None);
        let kind = |p: PluginInfo| scope(&p).map(|s| s.kind);
        let tone = || vec![knob("BASS"), knob("MIDDLE"), knob("TREBLE")];
        assert_eq!(kind(simulator("GxSVT", tone())), Some(ScopeKind::Drive));
        assert_eq!(kind(simulator("ToneStack", tone())), Some(ScopeKind::Drive));
        assert_eq!(
            kind(simulator("Cabs", vec![knob("Cab Size")])),
            Some(ScopeKind::Cabinet)
        );
        assert_eq!(
            kind(simulator("Leslie", vec![knob("Speed")])),
            Some(ScopeKind::Modulation)
        );
        // Bass alone is not a tone stack
        assert_eq!(kind(simulator("Thing", vec![knob("Bass")])), None);
    }

    #[test]
    fn a_gate_filed_as_a_utility_is_a_gate() {
        let db = |name: &str, min: f32| PortInfo {
            min,
            max: 0.0,
            ..control(name, &name.to_lowercase(), Some("dB"))
        };
        let gate = PluginInfo {
            name: "Noisegate".into(),
            ..plugin("UtilityPlugin", vec![db("Open", -55.0), db("Close", -80.0)])
        };
        let d = dynamics(&gate).expect("a gate");
        assert_eq!(
            (d.kind, d.threshold.as_str(), d.range),
            (Kind::Gate, "open", None)
        );
        // Not a name alone
        let utility = PluginInfo {
            name: "Splitter".into(),
            ..gate.clone()
        };
        assert_eq!(dynamics(&utility), None);
    }

    #[test]
    fn filters_are_drawn_from_their_cutoff_in_hz() {
        // CAPS AutoFilter
        let autofilter = plugin(
            "FilterPlugin",
            vec![
                ranged("Frequency", "frequency", Some("hz"), 20.0, 3800.0),
                control("Q", "Q", None),
                control("Rate", "rate", None),
            ],
        );
        let scope = scope(&autofilter).expect("a filter");
        assert_eq!(scope.kind, ScopeKind::Filter);
        let cutoff = scope.cutoff().expect("its cutoff");
        assert_eq!(cutoff.frequency, "frequency");
        assert_eq!(
            cutoff.resonance.as_ref().map(|r| r.symbol.as_str()),
            Some("Q")
        );
        // Fomp Moog ladder: bounds as fractions of the sample rate; its
        // response alone is drawn
        let ladder = plugin(
            "LowpassPlugin",
            vec![
                ranged("Frequency", "freq", Some("hz"), 3.1e-5, 0.5),
                control("Resonance", "res", None),
            ],
        );
        let scope = super::scope(&ladder).expect("a filter");
        assert_eq!((scope.kind, scope.drawn), (ScopeKind::Filter, None));
    }

    #[test]
    fn tone_stacks_are_read_from_bass_mid_treble_or_tone() {
        let bands = |info: &PluginInfo| -> Vec<(Tone, String)> {
            scope(info)
                .and_then(|s| s.tone().cloned())
                .map(|t| {
                    t.bands
                        .into_iter()
                        .map(|b| (b.band, b.level.symbol))
                        .collect()
                })
                .unwrap_or_default()
        };
        let tone = |band: Tone, symbol: &str| (band, symbol.to_string());
        // ZamTube: the tone stack's model is no knob of it
        let zamtube = plugin(
            "DistortionPlugin",
            vec![
                ranged("Tube Drive", "tubedrive", None, 0.1, 11.0),
                ranged("Bass", "bass", None, 0.0, 10.0),
                ranged("Mids", "middle", None, 0.0, 10.0),
                ranged("Treble", "treble", None, 0.0, 10.0),
                ranged("Tone Stack Model", "tonestack", None, 0.0, 24.0),
            ],
        );
        assert_eq!(
            bands(&zamtube),
            [
                tone(Tone::Bass, "bass"),
                tone(Tone::Mid, "middle"),
                tone(Tone::Treble, "treble")
            ]
        );
        // MetalTone: low, middle and high, beside the mid's frequency
        let metaltone = plugin(
            "DistortionPlugin",
            vec![
                control("dist", "dist", None),
                control("high", "high", None),
                control("low", "low", None),
                control("midfreq", "midfreq", None),
                control("middle", "middle", None),
            ],
        );
        assert_eq!(
            bands(&metaltone),
            [
                tone(Tone::Bass, "low"),
                tone(Tone::Mid, "middle"),
                tone(Tone::Treble, "high")
            ]
        );
        // OR Drive: a tone and a bass in dB, read where they are turned
        let drive = plugin(
            "DistortionPlugin",
            vec![
                ranged("Drive", "drive", Some("pc"), 0.0, 100.0),
                ranged("Tone", "tone", Some("pc"), 0.0, 100.0),
                ranged("Bass", "bass", Some("db"), -12.0, 12.0),
            ],
        );
        assert_eq!(
            bands(&drive),
            [tone(Tone::Bass, "bass"), tone(Tone::Tone, "tone")]
        );
        let bass = scope(&drive)
            .and_then(|s| s.tone().cloned())
            .and_then(|t| t.bands.into_iter().next())
            .expect("its bass");
        assert_eq!(bass.level.read(&|_| Some(0.0)), Some(0.5));
        // Two channels, a high gain and a low cut: nothing sure
        let two = plugin(
            "AmplifierPlugin",
            vec![
                control("Bass 1", "bass1", None),
                control("Bass 2", "bass2", None),
                control("High", "high", None),
                control("Low Cut", "lowcut", None),
            ],
        );
        assert_eq!(bands(&two), []);
        // A delay's high damping is no tone
        let delay = plugin(
            "DelayPlugin",
            vec![
                ranged("Time", "time", Some("ms"), 1.0, 2000.0),
                control("Treble", "treble", None),
            ],
        );
        assert_eq!(bands(&delay), []);
    }

    #[test]
    fn pitch_shifters_are_read_from_their_shift() {
        let pitch = |ports| plugin("PitchPlugin", ports);
        let shift_of = |info: &PluginInfo| {
            let scope = scope(info)?;
            assert_eq!(scope.kind, ScopeKind::Pitch);
            scope.shift().map(|s| (s.control.clone(), s.unit))
        };
        // TAP Pitch Shifter: the semitones, not the rate shift
        let tap = pitch(vec![
            ranged("Rate Shift [%]", "Rate", None, -50.0, 100.0),
            ranged("Semitone Shift", "Semitone", None, -12.0, 12.0),
        ]);
        assert_eq!(
            shift_of(&tap),
            Some(("Semitone".into(), ShiftUnit::Semitones))
        );
        // Airwindows PitchNasty: the note, not the bend
        let nasty = pitch(vec![
            ranged("Bend", "bend", None, -12.0, 12.0),
            ranged("Note", "note", None, -12.0, 12.0),
        ]);
        assert_eq!(
            shift_of(&nasty),
            Some(("note".into(), ShiftUnit::Semitones))
        );
        // DPF MaPitchshift: a ratio
        let ratio = pitch(vec![ranged("ratio", "ratio", None, 0.25, 4.0)]);
        assert_eq!(shift_of(&ratio), Some(("ratio".into(), ShiftUnit::Ratio)));
        // OR Drop states it
        let drop = pitch(vec![PortInfo {
            role: Some("pitchShift".into()),
            ..ranged("Shift", "shift", Some("semitone12TET"), -24.0, 12.0)
        }]);
        assert_eq!(
            shift_of(&drop),
            Some(("shift".into(), ShiftUnit::Semitones))
        );
        // An octaver's levels and a detune amount say no shift: no view
        let octaver = pitch(vec![control("OCTAVE1", "OCTAVE1", None)]);
        assert_eq!(scope(&octaver), None);
        let detune = pitch(vec![control("Detune", "detune", None)]);
        assert_eq!(scope(&detune), None);
    }

    #[test]
    fn one_view_per_plugin_in_order() {
        let eq_plugin = plugin(
            "ParaEQPlugin",
            vec![
                control("Freq 1", "f1", Some("Hz")),
                control("Gain 1", "g1", Some("dB")),
            ],
        );
        assert!(matches!(infer(&eq_plugin), Some(PluginView::Eq(_))));
        let mut gate = plugin("GatePlugin", vec![control("Threshold", "t", Some("dB"))]);
        assert!(matches!(infer(&gate), Some(PluginView::Dynamics(_))));
        gate.class = "ReverbPlugin".into();
        assert!(matches!(infer(&gate), Some(PluginView::Scope(_))));
        gate.class = "UtilityPlugin".into();
        assert_eq!(infer(&gate), None);
    }

    /// The view each catalog plugin gets: `cargo test views_of_the_catalog -- --nocapture`
    #[test]
    fn views_of_the_catalog() {
        for e in catalog::entries() {
            let view = match infer(&e.info) {
                Some(PluginView::Eq(d)) => format!("EQ, {} bands", d.bands.len()),
                Some(PluginView::Dynamics(d)) => format!("{:?}", d.kind),
                Some(PluginView::Scope(s)) if s.echoes().is_some() => {
                    format!("{:?}, echoes", s.kind)
                }
                Some(PluginView::Scope(s)) if s.cycle().is_some() => format!("{:?}, LFO", s.kind),
                Some(PluginView::Scope(s)) if s.decay().is_some() => format!("{:?}, decay", s.kind),
                Some(PluginView::Scope(s)) if s.cutoff().is_some() => {
                    format!("{:?}, cutoff", s.kind)
                }
                Some(PluginView::Scope(s)) if s.shift().is_some() => format!("{:?}, shift", s.kind),
                Some(PluginView::Scope(s)) if s.tone().is_some() => {
                    let bands: Vec<_> = s
                        .tone()
                        .iter()
                        .flat_map(|t| &t.bands)
                        .map(|b| b.band.name())
                        .collect();
                    format!("{:?}, tone {}", s.kind, bands.join("/"))
                }
                Some(PluginView::Scope(s)) => format!("{:?}", s.kind),
                Some(PluginView::StepGrid(_)) => "step grid".into(),
                None => "knobs".into(),
            };
            println!("{:<20} {:<18} {}", e.id, e.info.class, view);
        }
    }

    /// Plugins of the store catalog, as the LV2 scan would read them once
    /// installed: their ports, from a copy of the catalog index
    /// (tests/fixtures/catalog_index.json)
    mod catalog {
        use std::sync::OnceLock;

        use crate::plugins::scanner::{
            control_range, PluginCategory, PluginInfo, PortInfo, PortType, NOMINAL_SAMPLE_RATE,
        };

        #[derive(serde::Deserialize)]
        struct Index {
            packages: Vec<Package>,
        }

        #[derive(serde::Deserialize)]
        struct Package {
            plugins: Vec<Plugin>,
        }

        #[derive(serde::Deserialize)]
        struct Plugin {
            id: String,
            uri: String,
            name: String,
            audio: Audio,
            /// LV2 classes, by local name
            #[serde(default)]
            classes: Vec<String>,
            controls: Vec<Control>,
        }

        #[derive(serde::Deserialize)]
        struct Audio {
            inputs: usize,
            outputs: usize,
        }

        #[derive(serde::Deserialize)]
        struct Control {
            symbol: String,
            name: String,
            min: Option<f32>,
            max: Option<f32>,
            default: Option<f32>,
            unit: Option<String>,
            #[serde(default)]
            properties: Vec<String>,
            #[serde(default)]
            scale_points: Vec<ScalePoint>,
        }

        #[derive(serde::Deserialize)]
        struct ScalePoint {
            value: Option<f32>,
            label: Option<String>,
        }

        /// A catalog plugin: its id in the index, and its ports
        pub struct Entry {
            pub id: String,
            pub info: PluginInfo,
        }

        pub fn entries() -> &'static [Entry] {
            static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
            ENTRIES.get_or_init(|| {
                let index: Index =
                    serde_json::from_str(include_str!("../../tests/fixtures/catalog_index.json"))
                        .expect("catalog fixture");
                index
                    .packages
                    .into_iter()
                    .flat_map(|pkg| pkg.plugins)
                    .map(|p| Entry {
                        info: info(&p),
                        id: p.id,
                    })
                    .collect()
            })
        }

        /// Audio ports first, then the controls, in the plugin's order
        fn info(p: &Plugin) -> PluginInfo {
            let mut ports: Vec<PortInfo> = (0..p.audio.inputs)
                .map(|_| PortType::AudioInput)
                .chain((0..p.audio.outputs).map(|_| PortType::AudioOutput))
                .enumerate()
                .map(|(index, port_type)| PortInfo {
                    index,
                    port_type,
                    max: 1.0,
                    ..Default::default()
                })
                .collect();
            for c in &p.controls {
                let has = |prop: &str| c.properties.iter().any(|p| p == prop);
                let (min, max, default) = control_range(
                    c.min,
                    c.max,
                    c.default,
                    has("sample_rate").then_some(NOMINAL_SAMPLE_RATE),
                );
                ports.push(PortInfo {
                    index: ports.len(),
                    name: c.name.clone(),
                    symbol: c.symbol.clone(),
                    port_type: PortType::ControlInput,
                    min,
                    max,
                    default,
                    toggled: has("toggled"),
                    integer: has("integer"),
                    enumeration: has("enumeration"),
                    logarithmic: has("logarithmic"),
                    scale_points: c
                        .scale_points
                        .iter()
                        .filter_map(|s| Some((s.label.clone()?, s.value?)))
                        .collect(),
                    unit: c.unit.clone(),
                    ..Default::default()
                });
            }
            let class = p.classes.first().cloned().unwrap_or_default();
            PluginInfo {
                uri: p.uri.clone(),
                name: p.name.clone(),
                author: String::new(),
                // As the LV2 scan reads it
                category: PluginCategory::from_lv2_class(&class),
                class,
                num_audio_inputs: p.audio.inputs,
                num_audio_outputs: p.audio.outputs,
                num_control_ports: p.controls.len(),
                ports,
                file_params: Vec::new(),
                presets: Vec::new(),
                faceplate: None,
            }
        }
    }
}
