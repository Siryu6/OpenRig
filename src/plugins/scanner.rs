use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::presets::SymbolValues;

/// Port type enumeration
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum PortType {
    AudioInput,
    AudioOutput,
    #[default]
    ControlInput,
    ControlOutput,
    AtomInput,
    AtomOutput,
    CVInput,
    CVOutput,
}

/// Sample rate plugin ranges are read at until the engine gives its own
pub const NOMINAL_SAMPLE_RATE: f32 = 48_000.0;

/// `openrig:role`s (local names) of a control an expression pedal drives,
/// heel down at its minimum and toe down at its maximum (see
/// `state::expression`)
pub const PEDAL_ROLES: &[&str] = &["pedalPosition"];

/// A control's (min, max, default) from what the plugin states, made sane:
/// missing bounds are 0 and 1, reversed ones swapped, the default kept
/// inside. With `sample_rate`, the bounds were given in fractions of it
/// (lv2:sampleRate) and come out in Hz. Hosts scale only the bounds: a
/// default outside the fraction range (Fomp's ladder cutoff says 440) is
/// already in Hz.
pub fn control_range(
    min: Option<f32>,
    max: Option<f32>,
    default: Option<f32>,
    sample_rate: Option<f32>,
) -> (f32, f32, f32) {
    let (a, b) = (min.unwrap_or(0.0), max.unwrap_or(1.0));
    let (mut min, mut max) = (a.min(b), a.max(b));
    let mut default = default.unwrap_or(min);
    if let Some(rate) = sample_rate {
        if (min..=max).contains(&default) {
            default *= rate;
        }
        (min, max) = (min * rate, max * rate);
    }
    (min, max, default.clamp(min, max))
}

/// Port information
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PortInfo {
    pub index: usize,
    pub name: String,
    pub symbol: String,
    pub port_type: PortType,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    /// lv2:toggled — on/off switch
    #[serde(default)]
    pub toggled: bool,
    /// lv2:integer — stepped values
    #[serde(default)]
    pub integer: bool,
    /// lv2:enumeration — only the scale points are valid values
    #[serde(default)]
    pub enumeration: bool,
    /// pprops:logarithmic — knob should move on a log scale
    #[serde(default)]
    pub logarithmic: bool,
    /// Named values (label, value), used for enumerations
    #[serde(default)]
    pub scale_points: Vec<(String, f32)>,
    /// Unit symbol ("dB", "ms", "Hz"…)
    #[serde(default)]
    pub unit: Option<String>,
    /// Value shown as "Off" (a filter at the end of its range)
    #[serde(default)]
    pub off_value: Option<f32>,
    /// Follows the global tempo (lv2:designation time:beatsPerMinute, or a
    /// BPM unit)
    #[serde(default)]
    pub tempo: bool,
    /// Atom input taking MIDI events (atom:supports midi:MidiEvent)
    #[serde(default)]
    pub midi: bool,
    /// Atom input taking the transport (atom:supports time:Position)
    #[serde(default)]
    pub time: bool,
    /// Atom input taking patch messages (atom:supports patch:Message), the
    /// one file parameters are set through
    #[serde(default)]
    pub patch: bool,
    /// Control output giving the plugin's latency in frames
    /// (lv2:reportsLatency, or lv2:designation lv2:latency)
    #[serde(default)]
    pub latency: bool,
    /// Control input the host sets to 0 to bypass the plugin
    /// (lv2:designation lv2:enabled): not a parameter, the plugin keeps
    /// running bypassed and plays its own tail
    #[serde(default)]
    pub enabled: bool,
    /// Place on an OpenRig FX faceplate (`openrig:order`, from 1): read
    /// only for trusted plugins (see [`super::faceplate`]), set by some
    /// built-in blocks
    #[serde(default)]
    pub order: Option<u32>,
    /// Symbol of the control whose saved value this one takes when a
    /// preset has none for it: a control split in two keeps the presets
    /// saved before the split sounding the same (built-in blocks only)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_from: Option<String>,
    /// What the control means to the plugin's view (`openrig:role`, by its
    /// local name: "threshold", "delayTime"…): read only for trusted
    /// plugins, it wins over what the view infers from the name
    #[serde(default)]
    pub role: Option<String>,
    /// Rank in the rack's knob strip (`openrig:primary`, from 1): read only
    /// for trusted plugins
    #[serde(default)]
    pub primary: Option<u32>,
    /// Frames this atom output sends for a view (`openrig:stream`): read
    /// only for trusted plugins
    #[serde(default)]
    pub stream: Option<Stream>,
}

/// What an atom output sends for a view (`openrig:stream`): `openrig:Frame`
/// objects, at most `rate` a second, of `channels` rows of `length` values
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stream {
    /// `openrig:content`, by its local name ("StepGrid", "ModulationCycle"…)
    pub content: String,
    pub length: u32,
    pub channels: u32,
    /// Hz
    pub rate: f32,
}

impl PortInfo {
    /// A control input the host sets itself, never a parameter shown,
    /// saved or learned: the bypass (lv2:enabled) and the interface input
    /// level (see [`super::interface_level`])
    pub fn host_driven(&self) -> bool {
        self.port_type == PortType::ControlInput
            && (self.enabled || super::interface_level::is_calibration_port(self))
    }

    /// A control an expression pedal drives: it states one of
    /// [`PEDAL_ROLES`]
    pub fn is_pedal(&self) -> bool {
        self.port_type == PortType::ControlInput
            && self
                .role
                .as_deref()
                .is_some_and(|role| PEDAL_ROLES.contains(&role))
    }

    fn audio(index: usize, symbol: &str, port_type: PortType) -> Self {
        Self {
            index,
            name: symbol.to_string(),
            symbol: symbol.to_string(),
            port_type,
            max: 1.0,
            ..Default::default()
        }
    }

    /// A control of a built-in block. Its symbol, made from the name, is
    /// what presets save: renaming a control must keep its symbol.
    fn control(index: usize, name: &str, min: f32, max: f32, default: f32) -> Self {
        Self {
            index,
            name: name.to_string(),
            symbol: name.to_lowercase().replace(' ', "_"),
            port_type: PortType::ControlInput,
            min,
            max,
            default,
            ..Default::default()
        }
    }

    /// Value of a tempo port at `bpm`, in the port's own unit: one beat as
    /// a rate or a time when the plugin asks for one, kept in its range
    pub fn tempo_value(&self, bpm: f32) -> f32 {
        let value = match self.unit.as_deref() {
            Some("Hz") => bpm / 60.0,
            Some("kHz") => bpm / 60_000.0,
            Some("ms") => 60_000.0 / bpm,
            Some("s") => 60.0 / bpm,
            _ => bpm,
        };
        value.max(self.min).min(self.max)
    }
}

/// Plugin metadata from LV2 discovery
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginInfo {
    pub uri: String,
    pub name: String,
    pub author: String,
    pub category: PluginCategory,
    /// LV2 class, by its local name ("ParaEQPlugin", "CompressorPlugin"…)
    #[serde(default)]
    pub class: String,
    pub num_audio_inputs: usize,
    pub num_audio_outputs: usize,
    pub num_control_ports: usize,
    pub ports: Vec<PortInfo>,
    /// Files the plugin loads (LV2 parameters with an atom:Path range)
    #[serde(default)]
    pub file_params: Vec<FileParam>,
    /// Presets shipped in the plugin's bundle (`pset:Preset`), by label
    #[serde(default)]
    pub presets: Vec<FactoryPreset>,
    /// The OpenRig FX look (basic or signature); `None`: the generic look
    #[serde(default)]
    pub faceplate: Option<super::faceplate::Faceplate>,
}

/// A preset an LV2 bundle ships (`pset:Preset`), shown as a factory setting
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FactoryPreset {
    pub label: String,
    /// Control values by port symbol
    pub values: Vec<(String, f32)>,
    /// Files by parameter URI (`state:state`), as absolute paths
    pub files: Vec<(String, String)>,
}

/// A file an LV2 plugin loads: a `patch:writable` parameter whose range is
/// `atom:Path`, set with a `patch:Set` message (NAM LV2, Ratatouille…)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileParam {
    /// URI of the parameter, the key presets save the file under
    pub uri: String,
    pub label: String,
    /// Extensions it takes, lowercase without the dot; empty: any file
    pub extensions: Vec<String>,
}

impl FileParam {
    /// True if the plugin takes `path` for this parameter
    pub fn accepts(&self, path: &std::path::Path) -> bool {
        path.file_name()
            .is_some_and(|n| n != TONE_INFO_FILE && n != TONE_PICTURE_FILE)
            && (self.extensions.is_empty()
                || path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| self.extensions.contains(&e.to_ascii_lowercase())))
    }
}

/// Extensions of a `mod:fileTypes` list ("nam,nammodel,json"): the names
/// MOD gives to kinds of files become their extensions, anything else is
/// taken as an extension
pub fn file_type_extensions(types: &str) -> Vec<String> {
    let mut extensions: Vec<String> = Vec::new();
    for kind in types
        .split(',')
        .map(|t| t.trim().trim_start_matches('.').to_ascii_lowercase())
    {
        let known: &[&str] = match kind.as_str() {
            "" => &[],
            "nammodel" => &["nam"],
            "aidadspmodel" => &["json", "aidax"],
            "cabsim" | "ir" => &["wav", "flac"],
            "audio" | "audioloop" | "audiorecording" | "audiosample" | "audiotrack" => {
                &["wav", "flac", "ogg", "mp3"]
            }
            "midiclip" | "midisong" => &["mid", "midi"],
            "h2drumkit" => &["h2drumkit"],
            other => {
                if !extensions.iter().any(|e| e == other) {
                    extensions.push(other.to_string());
                }
                continue;
            }
        };
        for extension in known {
            if !extensions.iter().any(|e| e == extension) {
                extensions.push(extension.to_string());
            }
        }
    }
    extensions
}

impl PluginInfo {
    /// Control input ports, in the order they are exposed as parameters.
    /// The ports the host drives are not ones (see [`PortInfo::host_driven`]).
    pub fn control_inputs(&self) -> impl Iterator<Item = &PortInfo> {
        self.ports
            .iter()
            .filter(|p| p.port_type == PortType::ControlInput && !p.host_driven())
    }

    /// The control taking the interface input level, if the plugin has one
    /// (see [`super::interface_level`])
    pub fn calibration_port(&self) -> Option<super::interface_level::CalibrationPort> {
        self.ports
            .iter()
            .find_map(super::interface_level::CalibrationPort::of)
    }

    /// Port index of the lv2:enabled control input, if the plugin has one
    pub fn enabled_port(&self) -> Option<usize> {
        self.ports
            .iter()
            .find(|p| p.port_type == PortType::ControlInput && p.enabled)
            .map(|p| p.index)
    }

    /// Number of audio inputs and outputs
    pub fn audio_ports(&self) -> (usize, usize) {
        let count = |t| self.ports.iter().filter(|p| p.port_type == t).count();
        (count(PortType::AudioInput), count(PortType::AudioOutput))
    }

    /// Positions and values at `bpm` of the parameters that follow the
    /// global tempo
    pub fn tempo_values(&self, bpm: f32) -> Vec<(usize, f32)> {
        self.control_inputs()
            .enumerate()
            .filter(|(_, p)| p.tempo)
            .map(|(i, p)| (i, p.tempo_value(bpm)))
            .collect()
    }

    /// Default value of every parameter
    pub fn default_parameters(&self) -> Vec<f32> {
        self.control_inputs().map(|p| p.default).collect()
    }

    /// Port symbol of parameter `index`
    pub fn parameter_symbol(&self, index: usize) -> Option<&str> {
        self.control_inputs()
            .nth(index)
            .map(|p| p.symbol.as_str())
            .filter(|s| !s.is_empty())
    }

    /// Position of the parameter with port symbol `symbol`
    pub fn parameter_index(&self, symbol: &str) -> Option<usize> {
        if symbol.is_empty() {
            return None;
        }
        self.control_inputs().position(|p| p.symbol == symbol)
    }

    /// Position of the parameter an expression pedal drives: the first
    /// control stating one of [`PEDAL_ROLES`]
    pub fn pedal_parameter(&self) -> Option<usize> {
        self.control_inputs().position(PortInfo::is_pedal)
    }

    /// The meter (control output) stating `role`, if the plugin has one
    pub fn meter(&self, role: &str) -> Option<&PortInfo> {
        self.ports
            .iter()
            .find(|p| p.port_type == PortType::ControlOutput && p.role.as_deref() == Some(role))
    }

    /// Parameter values (in order) by port symbol, as presets save them
    pub fn values_by_symbol(&self, values: &[f32]) -> SymbolValues {
        self.control_inputs()
            .zip(values)
            .filter(|(port, _)| !port.symbol.is_empty())
            .map(|(port, value)| (port.symbol.clone(), *value))
            .collect()
    }

    /// Parameter values (in order) from a preset: by symbol when it has
    /// them, else by position as older presets saved them. Ports the
    /// preset does not know take their default; saved symbols the plugin
    /// no longer has are ignored. Older presets also saved the ports the host
    /// drives (lv2:enabled): they still count in their positions, and are
    /// skipped.
    pub fn values_from_saved(
        &self,
        by_position: Option<&[f32]>,
        by_symbol: Option<&SymbolValues>,
    ) -> Vec<f32> {
        let by_position = by_position.unwrap_or(&[]);
        let controls: Vec<(usize, &PortInfo)> = self
            .ports
            .iter()
            .filter(|p| p.port_type == PortType::ControlInput)
            .enumerate()
            .collect();
        let saved = |index: usize, port: &PortInfo| match by_symbol {
            Some(saved) if !port.symbol.is_empty() => saved.get(&port.symbol).copied(),
            _ => by_position.get(index).copied(),
        };
        controls
            .iter()
            .filter(|(_, port)| !port.host_driven())
            .map(|&(index, port)| {
                saved(index, port)
                    .or_else(|| {
                        let source = port.default_from.as_deref()?;
                        let &(at, from) = controls.iter().find(|(_, p)| p.symbol == source)?;
                        saved(at, from)
                    })
                    .unwrap_or(port.default)
            })
            .collect()
    }
}

/// Plugin categories (LV2 classes)
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum PluginCategory {
    Dynamics,   // Compressor, Limiter, Gate
    Distortion, // Overdrive, Fuzz, Distortion
    Filter,     // EQ, Wah, Filter
    Modulation, // Chorus, Flanger, Phaser, Tremolo
    Pitch,      // Pitch shifter, Harmonizer, Octaver
    Delay,      // Delay, Echo
    Reverb,     // Reverb, Room, Hall
    Simulator,  // Amp sim, Cabinet sim
    Utility,    // Tuner, Analyzer, Mixer
    Generator,  // Oscillator, Noise
    Routing,    // Sends and returns (built in)
    #[default]
    Unknown,
}

impl PluginCategory {
    /// Parse from LV2 class URI
    pub fn from_lv2_class(class_uri: &str) -> Self {
        match class_uri {
            uri if uri.contains("CompressorPlugin") => Self::Dynamics,
            uri if uri.contains("LimiterPlugin") => Self::Dynamics,
            uri if uri.contains("GatePlugin") => Self::Dynamics,
            uri if uri.contains("ExpanderPlugin") => Self::Dynamics,
            uri if uri.contains("DynamicsPlugin") => Self::Dynamics,
            uri if uri.contains("DistortionPlugin") => Self::Distortion,
            uri if uri.contains("WaveshaperPlugin") => Self::Distortion,
            uri if uri.contains("EQPlugin") => Self::Filter,
            uri if uri.contains("FilterPlugin") => Self::Filter,
            // Its subclasses
            uri if uri.contains("LowpassPlugin") => Self::Filter,
            uri if uri.contains("HighpassPlugin") => Self::Filter,
            uri if uri.contains("BandpassPlugin") => Self::Filter,
            uri if uri.contains("CombPlugin") => Self::Filter,
            uri if uri.contains("AllpassPlugin") => Self::Filter,
            uri if uri.contains("ChorusPlugin") => Self::Modulation,
            uri if uri.contains("FlangerPlugin") => Self::Modulation,
            uri if uri.contains("PhaserPlugin") => Self::Modulation,
            uri if uri.contains("ModulatorPlugin") => Self::Modulation,
            uri if uri.contains("PitchPlugin") => Self::Pitch,
            uri if uri.contains("DelayPlugin") => Self::Delay,
            uri if uri.contains("ReverbPlugin") => Self::Reverb,
            uri if uri.contains("SimulatorPlugin") => Self::Simulator,
            uri if uri.contains("AmplifierPlugin") => Self::Simulator,
            uri if uri.contains("UtilityPlugin") => Self::Utility,
            uri if uri.contains("AnalyserPlugin") => Self::Utility,
            uri if uri.contains("MixerPlugin") => Self::Utility,
            uri if uri.contains("GeneratorPlugin") => Self::Generator,
            uri if uri.contains("OscillatorPlugin") => Self::Generator,
            _ => Self::Unknown,
        }
    }
}

/// Catalogue of the plugins the host can load
pub struct PluginScanner {
    plugins: HashMap<String, PluginInfo>,
    /// True when no real LV2 plugin was found and the demo catalogue is used
    demo: bool,
}

impl PluginScanner {
    /// Build a catalogue from discovered plugins
    pub fn from_plugins(plugins: impl IntoIterator<Item = PluginInfo>) -> Self {
        Self {
            plugins: plugins.into_iter().map(|p| (p.uri.clone(), p)).collect(),
            demo: false,
        }
    }

    /// Demo catalogue used when no LV2 plugin is installed. Demo plugins pass
    /// audio through unchanged; they let the UI be developed without plugins.
    pub fn demo() -> Self {
        let mut scanner = Self::from_plugins(demo_plugins().into_iter().chain(builtin_plugins()));
        scanner.demo = true;
        scanner
    }

    /// True when the catalogue holds demo plugins only
    pub fn is_demo(&self) -> bool {
        self.demo
    }

    /// Get all discovered plugins
    pub fn plugins(&self) -> &HashMap<String, PluginInfo> {
        &self.plugins
    }

    /// Get plugins by category
    #[cfg(test)]
    pub fn plugins_by_category(&self, category: PluginCategory) -> Vec<&PluginInfo> {
        self.plugins
            .values()
            .filter(|p| p.category == category)
            .collect()
    }

    /// Find plugin by URI
    pub fn find_by_uri(&self, uri: &str) -> Option<&PluginInfo> {
        self.plugins.get(uri)
    }
}

/// URI of the built-in amp block (NAM). Kept from when it was the only
/// neural block, so older presets still load.
pub const NAM_URI: &str = "urn:pedalboard:nam";

/// URI of the built-in amp + cabinet block (NAM capture of a combo or of
/// an amp with its cabinet and mic: no cabinet IR needed after it)
pub const NAM_AMP_CAB_URI: &str = "urn:pedalboard:nam-amp-cab";

/// URI of the built-in pedal / outboard block (NAM)
pub const NAM_PEDAL_URI: &str = "urn:pedalboard:nam-pedal";

/// URI of the built-in cabinet block (impulse response)
pub const IR_URI: &str = "urn:pedalboard:ir";

/// URI of the built-in space block (room / reverb impulse response)
pub const IR_SPACE_URI: &str = "urn:pedalboard:ir-space";

/// URI of the built-in send block: copies the signal at that point to a
/// send bus, which an output of the Routing & EQ page can play
pub const SEND_URI: &str = "urn:pedalboard:send";

/// URI of the built-in return block: brings an input of the interface into
/// the chain at that point
pub const RETURN_URI: &str = "urn:pedalboard:return";

/// Parameters of the send block
pub mod send {
    pub const BUS: usize = 0;
    pub const LEVEL: usize = 1;
}

/// Parameters of the return block
pub mod ret {
    pub const INPUT: usize = 0;
    pub const LEVEL: usize = 1;
    pub const MIX: usize = 2;
}

/// True for the send and return blocks, run by the chain itself
pub fn is_routing(uri: &str) -> bool {
    uri == SEND_URI || uri == RETURN_URI
}

/// Engine of a block that loads a file
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// Neural model (NAM, RTNeural)
    Neural,
    /// Impulse response (WAV)
    ImpulseResponse,
}

impl FileKind {
    const ALL: [FileKind; 2] = [FileKind::Neural, FileKind::ImpulseResponse];

    /// Extensions of the files of this kind; the first is the one of a
    /// TONE3000 download
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            FileKind::Neural => &["nam", "json", "aidax"],
            FileKind::ImpulseResponse => &["wav"],
        }
    }

    /// Extension of a TONE3000 download of this kind
    pub fn extension(self) -> &'static str {
        self.extensions()[0]
    }

    /// TONE3000 format of the files of this kind
    pub fn format(self) -> &'static str {
        match self {
            FileKind::Neural => "nam",
            FileKind::ImpulseResponse => "ir",
        }
    }

    /// Whether this build has the engine (NAM needs the `nam` feature)
    fn available(self) -> bool {
        match self {
            FileKind::Neural => cfg!(feature = "nam"),
            FileKind::ImpulseResponse => true,
        }
    }

    /// Kind of a TONE3000 format ("nam", "ir"), whether or not this build
    /// plays it: download paths do not depend on the build. `None` for the
    /// formats no block loads (AIDA-X, Proteus…)
    pub fn of_format(format: &str) -> Option<FileKind> {
        Self::ALL.into_iter().find(|k| k.format() == format)
    }

    /// Kind of a TONE3000 format when a block of this build plays it
    pub fn playable(format: &str) -> Option<FileKind> {
        Self::of_format(format).filter(|k| k.available())
    }
}

/// A built-in block that loads a model or impulse response file
#[derive(Debug)]
pub struct FileBlock {
    pub uri: &'static str,
    pub name: &'static str,
    pub kind: FileKind,
    /// TONE3000 gear types this block is made for. Only a preference: a
    /// block loads every file of its kind, whatever the gear of its tone
    pub gears: &'static [&'static str],
    /// What the file is called in the editor
    pub file_label: &'static str,
    /// Bass / middle / treble controls (amp blocks)
    pub tone_stack: bool,
    /// How the rack draws it: "amp", "combo", "cab", "pedal", "space"
    pub shape: &'static str,
    /// What to load in it, shown in the plugin browser
    pub hint: &'static str,
}

pub const FILE_BLOCKS: [FileBlock; 5] = [
    FileBlock {
        uri: NAM_URI,
        name: "Amp",
        kind: FileKind::Neural,
        gears: &["amp"],
        file_label: "Amp",
        tone_stack: true,
        shape: "amp",
        hint: "NAM · amp head only, add a cabinet after it",
    },
    FileBlock {
        uri: NAM_AMP_CAB_URI,
        name: "Amp + Cab",
        kind: FileKind::Neural,
        gears: &["amp-cab"],
        file_label: "Amp + cab",
        tone_stack: true,
        shape: "combo",
        hint: "NAM · full rig capture, no cabinet needed",
    },
    FileBlock {
        uri: NAM_PEDAL_URI,
        name: "Pedal",
        kind: FileKind::Neural,
        gears: &["pedal", "outboard", "experimental"],
        file_label: "Pedal",
        tone_stack: false,
        shape: "pedal",
        hint: "NAM · pedal, preamp or outboard capture",
    },
    FileBlock {
        uri: IR_URI,
        name: "Cabinet",
        kind: FileKind::ImpulseResponse,
        gears: &["cab"],
        file_label: "Cabinet",
        tone_stack: false,
        shape: "cab",
        hint: "IR · speaker cabinet, after an amp head",
    },
    FileBlock {
        uri: IR_SPACE_URI,
        name: "Space",
        kind: FileKind::ImpulseResponse,
        // Spring tanks, plates and rack reverbs are "outboard" on TONE3000
        gears: &["space", "outboard", "experimental"],
        file_label: "Space",
        tone_stack: false,
        shape: "space",
        hint: "IR · room or reverb, blended with the dry signal",
    },
];

/// The file block `uri`, if it is one
pub fn file_block(uri: &str) -> Option<&'static FileBlock> {
    FILE_BLOCKS.iter().find(|b| b.uri == uri)
}

impl FileBlock {
    /// Whether this block of this build loads the files of a TONE3000
    /// `format`. The gear does not matter: any IR loads in any IR block,
    /// any NAM model in any NAM block.
    pub fn loads_format(&self, format: &str) -> bool {
        FileKind::playable(format) == Some(self.kind)
    }
}

/// Block a new TONE3000 tone of `format` and `gear` goes in: the one made
/// for its gear, else Space for an IR (blended with the dry signal, safe
/// for any IR) and Pedal for a NAM model. `None` when no block of this
/// build loads the format.
pub fn block_for_tone(format: &str, gear: &str) -> Option<&'static FileBlock> {
    let kind = FileKind::playable(format)?;
    let fallback = match kind {
        FileKind::ImpulseResponse => IR_SPACE_URI,
        FileKind::Neural => NAM_PEDAL_URI,
    };
    let of_kind = || FILE_BLOCKS.iter().filter(move |b| b.kind == kind);
    of_kind()
        .find(|b| b.gears.contains(&gear))
        .or_else(|| of_kind().find(|b| b.uri == fallback))
}

/// How the rack draws block `uri`: "amp", "combo", "cab", "pedal", "space",
/// "send", "return", or "" for a plain card
pub fn shape(uri: &str) -> &'static str {
    match uri {
        SEND_URI => "send",
        RETURN_URI => "return",
        _ => file_block(uri).map_or("", |b| b.shape),
    }
}

/// What a built-in block is for, shown in the plugin browser
pub fn hint(uri: &str) -> &'static str {
    match uri {
        SEND_URI => "Copies the signal here to an output of the Routing & EQ page",
        RETURN_URI => "Brings an input of the interface in here",
        _ => file_block(uri).map_or("", |b| b.hint),
    }
}

/// Extensions of the files a block loads; empty for blocks without a file
pub fn file_extensions(uri: &str) -> &'static [&'static str] {
    file_block(uri).map_or(&[], |b| b.kind.extensions())
}

/// True for blocks that load a file chosen in the editor
pub fn uses_file(uri: &str) -> bool {
    file_block(uri).is_some()
}

/// Last control of the neural blocks: full model or a lighter size, for
/// model files that hold several (see `nam::file_has_quality`)
pub const NAM_QUALITY: &str = "Quality";
/// Tone stack before (0) or after (1, the default) the model, amp blocks only
pub const NAM_EQ_POSITION: &str = "EQ position";
/// Input gain from the capture's level and the interface's (see
/// `interface_level`), apart from Normalize (the output loudness)
pub const NAM_CALIBRATE: &str = "Calibrate";

/// Metadata kept next to downloaded models, never a model itself
pub const TONE_INFO_FILE: &str = "tone.json";
/// Picture of a downloaded tone, next to its models
pub const TONE_PICTURE_FILE: &str = "picture.png";

/// True if `path` is a file the block `uri` can load
pub fn accepts_file(uri: &str, path: &std::path::Path) -> bool {
    path.file_name().is_some_and(|n| n != TONE_INFO_FILE)
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| file_extensions(uri).contains(&e.to_ascii_lowercase().as_str()))
}

/// Blocks implemented by the pedalboard itself, available with or without
/// LV2 plugins
pub fn builtin_plugins() -> Vec<PluginInfo> {
    use super::dsp::Cuts;
    let mut plugins = Vec::new();
    for block in &FILE_BLOCKS {
        let plugin = match block.kind {
            FileKind::ImpulseResponse => {
                // Rooms are blended in, cabinets replace the signal
                let mix = if block.uri == IR_SPACE_URI {
                    35.0
                } else {
                    100.0
                };
                let mut ir = demo_plugin(
                    block.uri,
                    block.name,
                    "Impulse response",
                    if block.uri == IR_SPACE_URI {
                        PluginCategory::Reverb
                    } else {
                        PluginCategory::Simulator
                    },
                    false,
                    &[
                        ("Level", -24.0, 24.0, 0.0),
                        ("Mix", 0.0, 100.0, mix),
                        ("Normalize", 0.0, 1.0, 1.0),
                        ("Low cut", Cuts::LOW_OFF, 500.0, Cuts::LOW_OFF),
                        ("High cut", 1000.0, Cuts::HIGH_OFF, Cuts::HIGH_OFF),
                    ],
                );
                ir.ports[2].unit = Some("dB".to_string());
                ir.ports[3].unit = Some("%".to_string());
                ir.ports[4].toggled = true;
                ir.ports[5].unit = Some("Hz".to_string());
                ir.ports[6].unit = Some("Hz".to_string());
                ir.ports[5].off_value = Some(Cuts::LOW_OFF);
                ir.ports[6].off_value = Some(Cuts::HIGH_OFF);
                ir
            }
            #[cfg(feature = "nam")]
            FileKind::Neural => {
                use super::nam::{QUALITY_FULL, QUALITY_LIGHT};
                let mut controls = vec![
                    ("Input", -24.0, 24.0, 0.0),
                    ("Output", -24.0, 24.0, 0.0),
                    ("Normalize", 0.0, 1.0, 1.0),
                    // Off by default: one gate per chain is usually enough
                    ("Gate", 0.0, 1.0, 0.0),
                    ("Threshold", -100.0, 0.0, -80.0),
                ];
                if block.tone_stack {
                    let flat = super::dsp::ToneStack::FLAT;
                    controls.extend([
                        ("Bass", 0.0, 10.0, flat),
                        ("Middle", 0.0, 10.0, flat),
                        ("Treble", 0.0, 10.0, flat),
                    ]);
                }
                controls.push((NAM_QUALITY, QUALITY_LIGHT, QUALITY_FULL, QUALITY_FULL));
                // After Quality: presets read the controls by position too
                if block.tone_stack {
                    controls.push((NAM_EQ_POSITION, 0.0, 1.0, 1.0));
                }
                // Split from Normalize, which did both before: on by default,
                // and presets saved before take their Normalize value
                controls.push((NAM_CALIBRATE, 0.0, 1.0, 1.0));
                let mut nam = demo_plugin(
                    block.uri,
                    block.name,
                    "Neural Amp Modeler",
                    if block.uri == NAM_PEDAL_URI {
                        PluginCategory::Distortion
                    } else {
                        PluginCategory::Simulator
                    },
                    false,
                    &controls,
                );
                for i in [2, 3, 6] {
                    nam.ports[i].unit = Some("dB".to_string());
                }
                nam.ports[4].toggled = true;
                nam.ports[5].toggled = true;
                // The editor shows Calibrate (the last control) right after
                // Normalize; the knob strip keeps the port order, Calibrate
                // last (a setting rarely changed while playing)
                for (place, port) in (1..).zip(nam.ports.iter_mut().skip(2)) {
                    port.primary = Some(place);
                }
                let mut shown: Vec<usize> = (2..nam.ports.len()).collect();
                if let Some(calibrate) = shown.pop() {
                    shown.insert(3, calibrate);
                }
                for (place, &i) in (1..).zip(&shown) {
                    if let Some(port) = nam.ports.get_mut(i) {
                        port.order = Some(place);
                    }
                }
                for port in &mut nam.ports {
                    if port.name == NAM_CALIBRATE {
                        port.toggled = true;
                        port.default_from = Some("normalize".to_string());
                    }
                    let choices = match port.name.as_str() {
                        NAM_QUALITY => [("Full", QUALITY_FULL), ("Light", QUALITY_LIGHT)],
                        NAM_EQ_POSITION => [("Pre", 0.0), ("Post", 1.0)],
                        _ => continue,
                    };
                    port.enumeration = true;
                    port.scale_points = choices.map(|(l, v)| (l.to_string(), v)).to_vec();
                }
                nam
            }
            #[cfg(not(feature = "nam"))]
            FileKind::Neural => continue,
        };
        plugins.push(plugin);
    }
    plugins.extend(routing_plugins());
    plugins
}

/// The send and return blocks
fn routing_plugins() -> Vec<PluginInfo> {
    use crate::audio::routing::{GAIN_RANGE_DB, MAX_PORTS, MAX_SENDS};
    let (low, high) = GAIN_RANGE_DB;
    let choices = |label: &str, count: usize| -> Vec<(String, f32)> {
        (0..count)
            .map(|i| (format!("{} {}", label, i + 1), i as f32))
            .collect()
    };

    let mut send = demo_plugin(
        SEND_URI,
        "Send",
        "OpenRig",
        PluginCategory::Routing,
        false,
        &[
            ("Send", 0.0, (MAX_SENDS - 1) as f32, 0.0),
            ("Level", low, high, 0.0),
        ],
    );
    let mut ret = demo_plugin(
        RETURN_URI,
        "Return",
        "OpenRig",
        PluginCategory::Routing,
        false,
        &[
            // Input 1 is usually the guitar itself
            ("Input", 0.0, (MAX_PORTS - 1) as f32, 1.0),
            ("Level", low, high, 0.0),
            ("Mix", 0.0, 100.0, 100.0),
        ],
    );
    // Controls come after the two audio ports
    let bus = &mut send.ports[2 + send::BUS];
    bus.enumeration = true;
    bus.scale_points = choices("Send", MAX_SENDS);
    send.ports[2 + send::LEVEL].unit = Some("dB".to_string());
    let input = &mut ret.ports[2 + ret::INPUT];
    input.enumeration = true;
    input.scale_points = choices("Input", MAX_PORTS);
    ret.ports[2 + ret::LEVEL].unit = Some("dB".to_string());
    ret.ports[2 + ret::MIX].unit = Some("%".to_string());
    vec![send, ret]
}

fn demo_plugin(
    uri: &str,
    name: &str,
    author: &str,
    category: PluginCategory,
    stereo: bool,
    controls: &[(&str, f32, f32, f32)],
) -> PluginInfo {
    let mut ports = Vec::new();
    if stereo {
        ports.push(PortInfo::audio(0, "in_l", PortType::AudioInput));
        ports.push(PortInfo::audio(1, "in_r", PortType::AudioInput));
        ports.push(PortInfo::audio(2, "out_l", PortType::AudioOutput));
        ports.push(PortInfo::audio(3, "out_r", PortType::AudioOutput));
    } else {
        ports.push(PortInfo::audio(0, "in", PortType::AudioInput));
        ports.push(PortInfo::audio(1, "out", PortType::AudioOutput));
    }
    let channels = if stereo { 2 } else { 1 };
    for &(control, min, max, default) in controls {
        ports.push(PortInfo::control(ports.len(), control, min, max, default));
    }

    PluginInfo {
        uri: uri.to_string(),
        name: name.to_string(),
        author: author.to_string(),
        category,
        class: String::new(),
        num_audio_inputs: channels,
        num_audio_outputs: channels,
        num_control_ports: controls.len(),
        ports,
        file_params: Vec::new(),
        presets: Vec::new(),
        faceplate: None,
    }
}

/// Demo plugin that is late by its first control (frames) and reports it,
/// as a lookahead limiter or a pitch shifter would
pub const DEMO_LOOKAHEAD_URI: &str = "urn:pedalboard:demo:lookahead";

/// Demo wah, whose pedal an expression pedal drives
pub const DEMO_WAH_URI: &str = "urn:pedalboard:demo:wah";

fn demo_plugins() -> Vec<PluginInfo> {
    let mut lookahead = demo_plugin(
        DEMO_LOOKAHEAD_URI,
        "Demo Lookahead",
        "Pedalboard",
        PluginCategory::Dynamics,
        false,
        &[("Latency", 0.0, 4800.0, 48.0)],
    );
    if let Some(latency) = lookahead.ports.last_mut() {
        latency.integer = true;
        latency.unit = Some("frames".to_string());
    }
    lookahead.ports.push(PortInfo {
        index: lookahead.ports.len(),
        name: "latency".to_string(),
        symbol: "latency".to_string(),
        port_type: PortType::ControlOutput,
        max: 4800.0,
        integer: true,
        latency: true,
        ..Default::default()
    });
    let mut overdrive = demo_plugin(
        "urn:pedalboard:demo:overdrive",
        "Demo Overdrive",
        "Pedalboard",
        PluginCategory::Distortion,
        false,
        &[
            ("Drive", 0.0, 1.0, 0.5),
            ("Tone", 0.0, 1.0, 0.5),
            ("Level", -20.0, 20.0, 0.0),
        ],
    );
    // A toggle and an enumeration so the editor exercises every control kind
    let mut mode = PortInfo::control(overdrive.ports.len(), "Mode", 0.0, 2.0, 0.0);
    mode.integer = true;
    mode.enumeration = true;
    mode.scale_points = vec![
        ("Classic".to_string(), 0.0),
        ("Modern".to_string(), 1.0),
        ("Bright".to_string(), 2.0),
    ];
    overdrive.ports.push(mode);
    let mut boost = PortInfo::control(overdrive.ports.len(), "Boost", 0.0, 1.0, 0.0);
    boost.toggled = true;
    overdrive.ports.push(boost);
    overdrive.num_control_ports += 2;
    // An expression pedal drives its Pedal control (see `PEDAL_ROLES`)
    let mut wah = demo_plugin(
        DEMO_WAH_URI,
        "Demo Wah",
        "Pedalboard",
        PluginCategory::Filter,
        false,
        &[("Pedal", 0.0, 1.0, 0.5), ("Level", -12.0, 12.0, 0.0)],
    );
    if let Some(pedal) = wah.ports.iter_mut().find(|p| p.symbol == "pedal") {
        pedal.role = Some(PEDAL_ROLES[0].to_string());
    }

    vec![
        lookahead,
        wah,
        demo_plugin(
            "urn:pedalboard:demo:compressor",
            "Demo Compressor",
            "Pedalboard",
            PluginCategory::Dynamics,
            true,
            &[
                ("Threshold", -60.0, 0.0, -20.0),
                ("Ratio", 1.0, 20.0, 4.0),
                ("Attack", 0.1, 100.0, 10.0),
                ("Release", 10.0, 1000.0, 100.0),
            ],
        ),
        overdrive,
        demo_plugin(
            "urn:pedalboard:demo:amp",
            "Demo Amp",
            "Pedalboard",
            PluginCategory::Simulator,
            true,
            &[
                ("Gain", 0.0, 10.0, 5.0),
                ("Bass", 0.0, 10.0, 5.0),
                ("Middle", 0.0, 10.0, 5.0),
                ("Treble", 0.0, 10.0, 5.0),
                ("Master", -40.0, 6.0, -6.0),
            ],
        ),
        demo_plugin(
            "urn:pedalboard:demo:chorus",
            "Demo Chorus",
            "Pedalboard",
            PluginCategory::Modulation,
            true,
            &[
                ("Rate", 0.1, 10.0, 1.0),
                ("Depth", 0.0, 1.0, 0.5),
                ("Mix", 0.0, 1.0, 0.5),
            ],
        ),
        demo_plugin(
            "urn:pedalboard:demo:delay",
            "Demo Delay",
            "Pedalboard",
            PluginCategory::Delay,
            true,
            &[
                ("Time", 1.0, 2000.0, 400.0),
                ("Feedback", 0.0, 1.0, 0.3),
                ("Mix", 0.0, 1.0, 0.3),
            ],
        ),
        demo_plugin(
            "urn:pedalboard:demo:reverb",
            "Demo Reverb",
            "Pedalboard",
            PluginCategory::Reverb,
            true,
            &[
                ("Room Size", 0.0, 1.0, 0.5),
                ("Damping", 0.0, 1.0, 0.5),
                ("Mix", 0.0, 1.0, 0.25),
            ],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_in_fractions_of_the_sample_rate_come_out_in_hz() {
        // Fomp's ladder: bounds in fractions, the default already in Hz
        let (min, max, default) =
            control_range(Some(3.1e-5), Some(0.5), Some(440.0), Some(48_000.0));
        assert!((min - 1.488).abs() < 1e-3 && max == 24_000.0 && default == 440.0);
        // A default inside the fraction range is a fraction too
        assert_eq!(
            control_range(Some(0.0), Some(0.5), Some(0.25), Some(44_100.0)),
            (0.0, 22_050.0, 11_025.0)
        );
        // Plain ranges are only made sane
        assert_eq!(
            control_range(Some(5.0), Some(1.0), Some(9.0), None),
            (1.0, 5.0, 5.0)
        );
        assert_eq!(control_range(None, None, None, None), (0.0, 1.0, 0.0));
    }

    #[test]
    fn tempo_ports_get_a_beat_in_their_own_unit() {
        let port = |unit: Option<&str>, min: f32, max: f32| PortInfo {
            unit: unit.map(str::to_string),
            min,
            max,
            tempo: true,
            ..PortInfo::control(0, "Tempo", min, max, min)
        };
        assert_eq!(port(Some("BPM"), 20.0, 300.0).tempo_value(120.0), 120.0);
        assert_eq!(port(None, 20.0, 300.0).tempo_value(120.0), 120.0);
        assert_eq!(port(Some("Hz"), 0.0, 20.0).tempo_value(120.0), 2.0);
        assert_eq!(port(Some("ms"), 0.0, 2000.0).tempo_value(120.0), 500.0);
        assert_eq!(port(Some("s"), 0.0, 4.0).tempo_value(120.0), 0.5);
        // Kept in the port's range
        assert_eq!(port(Some("ms"), 0.0, 400.0).tempo_value(120.0), 400.0);
        assert_eq!(port(Some("Hz"), 5.0, 20.0).tempo_value(120.0), 5.0);
    }

    #[test]
    fn pitch_shifters_have_their_own_family() {
        let lv2 = "http://lv2plug.in/ns/lv2core#";
        assert_eq!(
            PluginCategory::from_lv2_class(&format!("{lv2}PitchPlugin")),
            PluginCategory::Pitch
        );
        assert_eq!(
            PluginCategory::from_lv2_class(&format!("{lv2}ChorusPlugin")),
            PluginCategory::Modulation
        );
    }

    #[test]
    fn tone3000_formats_have_one_table() {
        let nam = cfg!(feature = "nam");
        for kind in FileKind::ALL {
            assert_eq!(FileKind::of_format(kind.format()), Some(kind));
            assert!(kind.extensions().contains(&kind.extension()));
        }
        assert_eq!(FileKind::Neural.extension(), "nam");
        assert_eq!(FileKind::ImpulseResponse.extension(), "wav");
        // Paths do not depend on the build, playing does
        assert_eq!(FileKind::of_format("nam"), Some(FileKind::Neural));
        assert_eq!(FileKind::playable("nam"), nam.then_some(FileKind::Neural));
        assert_eq!(FileKind::playable("ir"), Some(FileKind::ImpulseResponse));
        for format in ["aida-x", "proteus", "", "NAM"] {
            assert_eq!(FileKind::of_format(format), None);
            assert_eq!(FileKind::playable(format), None);
        }
    }

    #[test]
    fn tone3000_files_load_in_every_block_of_their_kind() {
        let block = |uri| file_block(uri).unwrap();
        let nam = cfg!(feature = "nam");
        // The gear is a preference, not a requirement: an "outboard" spring
        // tank IR loads in Space and Cabinet, any NAM model in any NAM block
        for uri in [IR_URI, IR_SPACE_URI] {
            assert!(block(uri).loads_format("ir"));
            assert!(!block(uri).loads_format("nam"));
        }
        // A NAM block of a build without NAM (from an old preset) loads
        // nothing
        for uri in [NAM_URI, NAM_AMP_CAB_URI, NAM_PEDAL_URI] {
            assert_eq!(block(uri).loads_format("nam"), nam);
            assert!(!block(uri).loads_format("ir"));
        }
        assert!(!block(IR_SPACE_URI).loads_format("aida-x"));

        // Where a new block for a tone goes
        let target = |format, gear| block_for_tone(format, gear).map(|b| b.uri);
        assert_eq!(target("ir", "outboard"), Some(IR_SPACE_URI));
        assert_eq!(target("ir", "space"), Some(IR_SPACE_URI));
        assert_eq!(target("ir", "cab"), Some(IR_URI));
        assert_eq!(target("ir", "amp"), Some(IR_SPACE_URI));
        let neural = |uri| nam.then_some(uri);
        assert_eq!(target("nam", "amp"), neural(NAM_URI));
        assert_eq!(target("nam", "amp-cab"), neural(NAM_AMP_CAB_URI));
        assert_eq!(target("nam", "outboard"), neural(NAM_PEDAL_URI));
        assert_eq!(target("nam", "space"), neural(NAM_PEDAL_URI));
        assert_eq!(target("aida-x", "pedal"), None);
    }

    #[test]
    fn maps_mod_file_types_to_extensions() {
        use std::path::Path;
        assert_eq!(
            file_type_extensions("nam,nammodel,json,aidax,aidadspmodel"),
            ["nam", "json", "aidax"]
        );
        assert_eq!(file_type_extensions("cabsim, ir, .WAV"), ["wav", "flac"]);
        assert!(file_type_extensions("").is_empty());
        let param = FileParam {
            uri: "urn:test#ir".into(),
            label: "IR".into(),
            extensions: file_type_extensions("cabsim"),
        };
        assert!(param.accepts(Path::new("cabs/V30.WAV")));
        assert!(!param.accepts(Path::new("amp.nam")));
        let any = FileParam {
            extensions: Vec::new(),
            ..param
        };
        assert!(any.accepts(Path::new("anything.bin")));
        assert!(!any.accepts(Path::new("pack/tone.json")));
    }

    #[test]
    fn recognises_block_files() {
        use std::path::Path;
        assert!(accepts_file(NAM_URI, Path::new("amp.NAM")));
        assert!(accepts_file(NAM_URI, Path::new("dir/amp.aidax")));
        assert!(!accepts_file(NAM_URI, Path::new("cab.wav")));
        assert!(accepts_file(IR_URI, Path::new("cab.WAV")));
        assert!(!accepts_file(
            NAM_URI,
            Path::new("Tone3000/Amps/x/tone.json")
        ));
        assert!(accepts_file(NAM_PEDAL_URI, Path::new("drive.nam")));
        assert!(accepts_file(NAM_AMP_CAB_URI, Path::new("combo.nam")));
        assert!(accepts_file(IR_SPACE_URI, Path::new("hall.wav")));
        assert!(!uses_file("urn:pedalboard:demo:delay"));
    }

    #[test]
    fn routing_blocks_are_built_in() {
        let plugins = builtin_plugins();
        let find = |uri| plugins.iter().find(|p| p.uri == uri).unwrap();
        let send = find(SEND_URI);
        let options = &send.control_inputs().nth(send::BUS).unwrap().scale_points;
        assert_eq!(options[0], ("Send 1".to_string(), 0.0));
        let ret = find(RETURN_URI);
        assert_eq!(ret.default_parameters()[ret::INPUT], 1.0);
        assert_eq!(ret.audio_ports(), (1, 1));
        assert!(is_routing(SEND_URI) && !is_routing(IR_URI));
    }

    #[test]
    fn built_in_symbols_are_stable_and_unique() {
        let scanner = PluginScanner::demo();
        for plugin in scanner.plugins().values() {
            let symbols: Vec<&str> = plugin.control_inputs().map(|p| p.symbol.as_str()).collect();
            let mut unique = symbols.clone();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), symbols.len(), "{}", plugin.uri);
            assert!(symbols.iter().all(|s| !s.is_empty()), "{}", plugin.uri);
        }
        // Presets save these: renaming a control must not change them
        let symbols = |uri| -> Vec<String> {
            let plugin = scanner.find_by_uri(uri).unwrap();
            plugin.control_inputs().map(|p| p.symbol.clone()).collect()
        };
        assert_eq!(
            symbols(IR_URI),
            ["level", "mix", "normalize", "low_cut", "high_cut"]
        );
        assert_eq!(symbols(SEND_URI), ["send", "level"]);
        assert_eq!(symbols(RETURN_URI), ["input", "level", "mix"]);
        #[cfg(feature = "nam")]
        assert_eq!(
            symbols(NAM_URI),
            [
                "input",
                "output",
                "normalize",
                "gate",
                "threshold",
                "bass",
                "middle",
                "treble",
                "quality",
                "eq_position",
                "calibrate"
            ]
        );
    }

    #[test]
    fn values_are_read_by_symbol_or_position() {
        let plugin = PluginScanner::demo()
            .find_by_uri("urn:pedalboard:demo:delay")
            .unwrap()
            .clone();
        assert_eq!(plugin.parameter_symbol(1), Some("feedback"));
        assert_eq!(plugin.parameter_index("mix"), Some(2));
        assert_eq!(plugin.parameter_index(""), None);
        let saved = plugin.values_by_symbol(&[500.0, 0.6, 0.1]);
        assert_eq!(
            plugin.values_from_saved(None, Some(&saved)),
            [500.0, 0.6, 0.1]
        );
        // Symbols win; unknown ones are ignored, missing ones are defaults
        let partial = SymbolValues::from([("mix".to_string(), 0.9), ("gone".to_string(), 1.0)]);
        assert_eq!(
            plugin.values_from_saved(Some(&[1.0, 1.0, 1.0]), Some(&partial)),
            [400.0, 0.3, 0.9]
        );
        assert_eq!(
            plugin.values_from_saved(Some(&[700.0]), None),
            [700.0, 0.3, 0.3]
        );
    }

    #[cfg(feature = "nam")]
    #[test]
    fn neural_presets_saved_before_calibrate_keep_their_sound() {
        for uri in [NAM_URI, NAM_PEDAL_URI] {
            let plugin = builtin_plugins()
                .into_iter()
                .find(|p| p.uri == uri)
                .unwrap();
            let at = |symbol| plugin.parameter_index(symbol).unwrap();
            let (normalize, calibrate) = (at("normalize"), at("calibrate"));
            // A new block: both on
            let defaults = plugin.default_parameters();
            assert_eq!((defaults[normalize], defaults[calibrate]), (1.0, 1.0));
            for old in [0.0, 1.0] {
                // Saved by symbol, before Calibrate existed: it follows
                // the old Normalize, which did both
                let mut saved = plugin.values_by_symbol(&defaults);
                saved.remove("calibrate");
                saved.insert("normalize".to_string(), old);
                let values = plugin.values_from_saved(None, Some(&saved));
                assert_eq!((values[normalize], values[calibrate]), (old, old), "{uri}");
                // Saved by position, older still
                let mut by_position = defaults[..calibrate].to_vec();
                by_position[normalize] = old;
                let values = plugin.values_from_saved(Some(&by_position), None);
                assert_eq!((values[normalize], values[calibrate]), (old, old), "{uri}");
            }
            // The editor shows Calibrate after Normalize; the knob strip
            // keeps the other controls where they were
            let sorted = |key: fn(&PortInfo) -> Option<u32>| {
                let mut ports: Vec<&PortInfo> = plugin.control_inputs().collect();
                ports.sort_by_key(|p| key(p));
                ports.iter().map(|p| p.symbol.clone()).collect::<Vec<_>>()
            };
            let editor = sorted(|p| p.order);
            assert_eq!(editor[2..4], ["normalize", "calibrate"], "{uri}");
            let strip = sorted(|p| p.primary);
            assert_eq!(
                strip[..5],
                ["input", "output", "normalize", "gate", "threshold"]
            );
            assert_eq!(strip.last().map(String::as_str), Some("calibrate"));
            // Saved with both: each keeps its own value
            let mut saved = plugin.values_by_symbol(&defaults);
            saved.insert("calibrate".to_string(), 0.0);
            let values = plugin.values_from_saved(None, Some(&saved));
            assert_eq!((values[normalize], values[calibrate]), (1.0, 0.0));
        }
    }

    #[test]
    fn test_demo_catalogue() {
        let scanner = PluginScanner::demo();
        assert!(scanner.is_demo());
        assert!(!scanner.plugins().is_empty());
    }

    #[test]
    fn test_category_filtering() {
        let scanner = PluginScanner::demo();
        assert!(!scanner
            .plugins_by_category(PluginCategory::Distortion)
            .is_empty());
    }

    #[test]
    fn test_port_information() {
        let scanner = PluginScanner::demo();

        for plugin in scanner.plugins().values() {
            let count = |t: PortType| plugin.ports.iter().filter(|p| p.port_type == t).count();
            assert_eq!(count(PortType::AudioInput), plugin.num_audio_inputs);
            assert_eq!(count(PortType::AudioOutput), plugin.num_audio_outputs);
            assert_eq!(count(PortType::ControlInput), plugin.num_control_ports);
            // Port indices must be contiguous: hosts connect every index
            for (i, port) in plugin.ports.iter().enumerate() {
                assert_eq!(port.index, i);
            }
        }
    }
}
