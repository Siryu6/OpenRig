use crate::sync::{MutexExt, RwLockExt};
use anyhow::Result;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tracing::{info, warn};

use super::bundled::{self, Bundled};
use super::instance::PluginInstance;
use super::scanner::{PluginInfo, PluginScanner, NOMINAL_SAMPLE_RATE};
use super::view_infer::{self, PluginView};

/// LV2 host: owns the lilv world, the plugin catalogue, and instantiates plugins.
/// `rescan` replaces both after a plugin is installed or removed.
pub struct Lv2Host {
    current: RwLock<Arc<Catalogue>>,
    /// Catalogues replaced by a rescan, kept for the whole process: the
    /// plugins instantiated from their world may still be running, and
    /// lilv frees a plugin's library with its world
    retired: Mutex<Vec<Arc<Catalogue>>>,
    /// Where the plugins are scanned from
    sources: Sources,
    /// Sample rate the controls given in fractions of it (lv2:sampleRate)
    /// are read at, as f32 bits: the engine's once it runs
    sample_rate: AtomicU32,
    /// Where plugin states keep their files: the data directory (paths in
    /// it are portable, see `lv2_state`)
    #[cfg_attr(not(feature = "lv2"), allow(dead_code))]
    data_dir: PathBuf,
    /// The running instances whose state can be saved
    #[cfg(feature = "lv2")]
    states: super::lv2_state::Registry,
}

/// A block's saved plugin state, as the UI side gets it back
#[derive(Debug, Clone, PartialEq)]
pub struct SavedState {
    /// The plugin of the instance it was saved from
    pub uri: String,
    /// Spec generation the instance was built for
    pub generation: u64,
    /// The state (Turtle); None: the plugin keeps nothing
    pub state: Option<String>,
}

/// Set by the OS launcher when no update (system or app) is on trial: the
/// app running stays, and the store copies its bundled plugins supersede
/// can go (`bundled::remove_superseded`)
const UPDATE_SETTLED: &str = "PEDALBOARD_UPDATE_SETTLED";

fn update_settled() -> bool {
    std::env::var_os(UPDATE_SETTLED).is_some_and(|v| v == "1")
}

/// Where a scan looks for LV2 bundles
#[derive(Debug, Clone, Default)]
struct Sources {
    /// LV2 path scanned instead of the default one (`LV2_PATH`), for tests
    path: Option<String>,
    /// The LV2 folder of the data directory (store installs, copies by
    /// hand): loaded even when the LV2 path does not list it
    data: Option<PathBuf>,
    /// The plugins shipped with the app (see `bundled`)
    bundled: Vec<Bundled>,
}

impl Sources {
    /// The app's: `LV2_PATH`, the data folder, the bundled plugins
    fn app() -> Self {
        Self {
            path: None,
            data: Some(crate::state::data_dir().join("lv2")),
            bundled: bundled::installed(),
        }
    }
}

/// The plugins found by one scan, and the lilv world they come from
pub struct Catalogue {
    scanner: PluginScanner,
    #[cfg(feature = "lv2")]
    world: Option<lilv::World>,
    /// The view of each plugin, read from its ports the first time it is
    /// asked for: a rescan starts afresh
    views: Mutex<HashMap<String, Option<Arc<PluginView>>>>,
}

impl std::ops::Deref for Catalogue {
    type Target = PluginScanner;

    fn deref(&self) -> &PluginScanner {
        &self.scanner
    }
}

impl Catalogue {
    /// Discover installed LV2 plugins. Falls back to the demo catalogue when
    /// none is usable, so the UI still works on a development machine.
    fn scan(sources: &Sources, sample_rate: f32) -> Self {
        #[cfg(feature = "lv2")]
        {
            let world = world(sources);
            let plugins = discovery::scan(&world, sample_rate);
            if !plugins.is_empty() {
                info!(plugins = plugins.len(), "LV2 host ready");
                return Self {
                    scanner: PluginScanner::from_plugins(
                        plugins.into_iter().chain(super::scanner::builtin_plugins()),
                    ),
                    world: Some(world),
                    views: Mutex::default(),
                };
            }
            warn!("No usable LV2 plugin found (check LV2_PATH), using demo plugins");
        }

        #[cfg(not(feature = "lv2"))]
        {
            let _ = (sources, sample_rate);
            warn!("Built without the `lv2` feature, using demo plugins");
        }

        Self::demo()
    }

    /// The view drawn above the parameters of plugin `uri`
    pub fn view(&self, uri: &str) -> Option<Arc<PluginView>> {
        let mut views = self.views.locked();
        if let Some(view) = views.get(uri) {
            return view.clone();
        }
        let view = self
            .find_by_uri(uri)
            .and_then(view_infer::infer)
            .map(Arc::new);
        views.insert(uri.to_string(), view.clone());
        view
    }

    fn demo() -> Self {
        Self {
            scanner: PluginScanner::demo(),
            #[cfg(feature = "lv2")]
            world: None,
            views: Mutex::default(),
        }
    }
}

impl Lv2Host {
    pub fn new() -> Result<Self> {
        info!("Initializing LV2 host");
        let sources = Sources::app();
        if !sources.bundled.is_empty() {
            info!(
                bundles = sources.bundled.len(),
                "Plugins bundled with the app"
            );
            if let Some(data) = sources.data.as_deref().filter(|_| update_settled()) {
                bundled::remove_superseded(&sources.bundled, data);
            }
        }
        let host = Self::with(Catalogue::scan(&sources, NOMINAL_SAMPLE_RATE), sources);
        // Left by a run that did not end cleanly; no instance yet
        #[cfg(feature = "lv2")]
        super::lv2_state::clean_scratch(&host.data_dir);
        Ok(host)
    }

    /// Host with the demo catalogue only (no LV2 world)
    pub fn demo() -> Self {
        Self::with(Catalogue::demo(), Sources::default())
    }

    fn with(catalogue: Catalogue, sources: Sources) -> Self {
        // The data folder holds the LV2 one; without it (tests), a
        // temporary folder
        let data_dir = sources
            .data
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::temp_dir().join("openrig-lv2-state"));
        Self {
            current: RwLock::new(Arc::new(catalogue)),
            retired: Mutex::new(Vec::new()),
            sources,
            sample_rate: AtomicU32::new(NOMINAL_SAMPLE_RATE.to_bits()),
            data_dir,
            #[cfg(feature = "lv2")]
            states: super::lv2_state::Registry::default(),
        }
    }

    /// `instance` runs block `instance_id` in the chain built for spec
    /// `generation`: its state can be saved from now on
    pub fn register_state(&self, instance_id: usize, generation: u64, instance: &PluginInstance) {
        #[cfg(feature = "lv2")]
        if let Some(live) = instance.live_state() {
            self.states.register(instance_id, generation, live);
        }
        let _ = (instance_id, generation, instance);
    }

    /// Save the state of the running blocks whose plugin has one, from
    /// chains built for spec `since` or later. Not real-time safe; runs
    /// while the chain plays.
    pub fn save_states(&self, since: u64) -> HashMap<usize, SavedState> {
        #[cfg(feature = "lv2")]
        {
            self.states
                .save_all(since)
                .into_iter()
                .map(|(id, saved)| {
                    let saved = SavedState {
                        uri: saved.uri,
                        generation: saved.generation,
                        state: saved.state,
                    };
                    (id, saved)
                })
                .collect()
        }
        #[cfg(not(feature = "lv2"))]
        {
            let _ = since;
            HashMap::new()
        }
    }

    /// Host with a given catalogue (no LV2 world), for tests
    #[cfg(test)]
    pub(crate) fn with_scanner(scanner: PluginScanner) -> Self {
        Self::with(
            Catalogue {
                scanner,
                #[cfg(feature = "lv2")]
                world: None,
                views: Mutex::default(),
            },
            Sources::default(),
        )
    }

    /// Scan the LV2 bundles again (after an install or a removal) and
    /// return the number of plugins found. Running instances are left
    /// alone; new blocks use the new scan. Not real-time safe: call it off
    /// the audio thread.
    pub fn rescan(&self) -> usize {
        info!("Rescanning LV2 plugins");
        let fresh = Arc::new(Catalogue::scan(&self.sources, self.sample_rate()));
        let count = fresh.plugins().len();
        let old = std::mem::replace(&mut *self.current.write_locked(), fresh);
        self.retired.locked().push(old);
        count
    }

    /// Sample rate the plugins were scanned at
    pub fn sample_rate(&self) -> f32 {
        f32::from_bits(self.sample_rate.load(Ordering::Relaxed))
    }

    /// Set the engine's sample rate. The ranges of controls given in
    /// fractions of it (lv2:sampleRate) depend on it, so a rate other than
    /// the one scanned at scans again. Not real-time safe.
    pub fn set_sample_rate(&self, rate: f32) {
        if !rate.is_finite() || rate <= 0.0 {
            return;
        }
        if self.sample_rate.swap(rate.to_bits(), Ordering::Relaxed) != rate.to_bits() {
            self.rescan();
        }
    }

    /// The plugins of the latest scan
    pub fn scanner(&self) -> Arc<Catalogue> {
        self.current.read_locked().clone()
    }

    /// The plugins shipped with the app
    pub fn bundled(&self) -> &[Bundled] {
        &self.sources.bundled
    }

    /// True when only demo plugins are available
    pub fn is_demo(&self) -> bool {
        self.scanner().is_demo()
    }

    /// Instantiate and activate a plugin. `file` is the model of blocks
    /// that load one. Not real-time safe: call it off the audio thread.
    pub fn instantiate(
        &self,
        uri: &str,
        instance_id: usize,
        sample_rate: f32,
        max_block: usize,
        file: Option<&Path>,
    ) -> Result<PluginInstance> {
        self.instantiate_channel(uri, instance_id, sample_rate, max_block, file, None, None)
    }

    /// Like `instantiate`; impulse response blocks load the given channel
    /// of their file (one side of a stereo response), LV2 plugins get
    /// their saved `state` (see `lv2_state`)
    #[allow(clippy::too_many_arguments)]
    pub fn instantiate_channel(
        &self,
        uri: &str,
        instance_id: usize,
        sample_rate: f32,
        max_block: usize,
        file: Option<&Path>,
        channel: Option<usize>,
        state: Option<&str>,
    ) -> Result<PluginInstance> {
        let catalogue = self.scanner();
        let info = catalogue
            .find_by_uri(uri)
            .ok_or_else(|| anyhow::anyhow!("Plugin not found: {}", uri))?
            .clone();

        use super::scanner::FileKind;
        match super::scanner::file_block(uri).map(|b| b.kind) {
            Some(FileKind::ImpulseResponse) => {
                return PluginInstance::ir(
                    info,
                    instance_id,
                    sample_rate,
                    max_block,
                    file,
                    channel,
                );
            }
            #[cfg(feature = "nam")]
            Some(FileKind::Neural) => {
                return PluginInstance::nam(info, instance_id, sample_rate, max_block, file);
            }
            _ => {}
        }
        let _ = (file, channel);

        if catalogue.is_demo() {
            return Ok(PluginInstance::passthrough(
                info,
                instance_id,
                sample_rate,
                max_block,
            ));
        }

        #[cfg(feature = "lv2")]
        if let Some(world) = &catalogue.world {
            return PluginInstance::lv2(
                world,
                info,
                instance_id,
                sample_rate,
                max_block,
                &self.data_dir,
                state,
            );
        }

        let _ = (sample_rate, state);
        Err(anyhow::anyhow!("No LV2 world to instantiate {}", uri))
    }
}

/// Build an LV2 host restricted to the bundles in `path` (used by tests).
/// Unlike the default host, it does not fall back to the demo plugins.
#[cfg(feature = "lv2")]
pub fn host_from_path(path: &str) -> Lv2Host {
    host_on(Sources {
        path: Some(path.to_string()),
        ..Sources::default()
    })
}

/// Like `host_from_path`, with `data_dir` as the data directory (where
/// plugin states keep their files), for tests
#[cfg(feature = "lv2")]
pub fn host_with_data(path: &str, data_dir: &Path) -> Lv2Host {
    host_on(Sources {
        path: Some(path.to_string()),
        data: Some(data_dir.join("lv2")),
        ..Sources::default()
    })
}

/// Like `host_from_path`, with the data folder `data` and the plugins
/// bundled in the folder `bundled` (an app's `lv2`), for tests
#[cfg(feature = "lv2")]
pub fn host_with_bundled(path: &str, data: &Path, bundled: &Path) -> Lv2Host {
    host_on(Sources {
        path: Some(path.to_string()),
        data: Some(data.to_path_buf()),
        bundled: bundled::list(bundled),
    })
}

#[cfg(feature = "lv2")]
fn host_on(sources: Sources) -> Lv2Host {
    let world = world(&sources);
    let plugins = discovery::scan(&world, NOMINAL_SAMPLE_RATE);
    Lv2Host::with(
        Catalogue {
            scanner: PluginScanner::from_plugins(plugins),
            world: Some(world),
            views: Mutex::default(),
        },
        sources,
    )
}

/// The lilv world of `sources`. A plugin found twice keeps its newest
/// version (lv2:minorVersion, lv2:microVersion), else the copy loaded
/// first: the bundled plugins go first unless the data folder holds a
/// newer copy or one put there by hand (`bundled::load_order`).
#[cfg(feature = "lv2")]
fn world(sources: &Sources) -> lilv::World {
    let world = lilv::World::new();
    if let Some(path) = &sources.path {
        world.set_option(
            "http://drobilla.net/ns/lilv#lv2-path",
            &world.new_string(path),
        );
    }
    let (first, last) = bundled::load_order(&sources.bundled, sources.data.as_deref());
    for bundle in first {
        load_bundle(&world, &bundle.path);
    }
    world.load_all();
    if let Some(data) = &sources.data {
        load_data_bundles(&world, data, sources.path.as_deref());
    }
    for bundle in last {
        load_bundle(&world, &bundle.path);
    }
    world
}

/// The LV2 folder of the data directory, where the store installs and the
/// owner may copy bundles by hand: loaded even when the LV2 path (`path`,
/// else `LV2_PATH`, set by the OS image to include it) does not list it,
/// as on a desktop
#[cfg(feature = "lv2")]
fn load_data_bundles(world: &lilv::World, dir: &Path, path: Option<&str>) {
    let separator = if cfg!(windows) { ';' } else { ':' };
    let path = path
        .map(str::to_string)
        .or_else(|| std::env::var("LV2_PATH").ok());
    let listed = path.is_some_and(|path| {
        path.split(separator)
            .any(|p| Path::new(p).canonicalize().ok() == dir.canonicalize().ok())
    });
    if listed {
        return;
    }
    for bundle in super::lv2_dir::bundles(dir) {
        load_bundle(world, &dir.join(bundle));
    }
}

#[cfg(feature = "lv2")]
fn load_bundle(world: &lilv::World, bundle: &Path) {
    let mut uri = bundle.display().to_string();
    if !uri.ends_with(std::path::MAIN_SEPARATOR) {
        uri.push(std::path::MAIN_SEPARATOR);
    }
    world.load_bundle(&world.new_file_uri(None, &uri));
}

#[cfg(feature = "lv2")]
mod discovery {
    use super::super::faceplate::{self, Terms};
    use super::super::lv2_features::SUPPORTED_FEATURES;
    use super::super::scanner::{
        control_range, FactoryPreset, FileParam, PluginCategory, PluginInfo, PortInfo, PortType,
        Stream,
    };
    use lilv::node::Node;
    use lilv::World;
    use tracing::{debug, warn};

    const LV2: &str = "http://lv2plug.in/ns/lv2core#";

    fn number(node: &Node) -> Option<f32> {
        node.as_float().or_else(|| node.as_int().map(|i| i as f32))
    }

    /// A place from 1 (`openrig:order`, `openrig:primary`)
    fn rank(node: Option<Node>) -> Option<u32> {
        node.as_ref()
            .and_then(number)
            .filter(|o| *o >= 1.0 && o.fract() == 0.0)
            .map(|o| o as u32)
    }

    /// Short symbol for the common lv2 units
    fn unit_symbol(world: &World, unit: &Node) -> Option<String> {
        let uri = unit.as_uri()?;
        let known = match uri.rsplit('#').next()? {
            "db" => "dB",
            "hz" => "Hz",
            "khz" => "kHz",
            "ms" => "ms",
            "s" => "s",
            "pc" => "%",
            "bpm" => "BPM",
            "cent" => "ct",
            "semitone12TET" => "st",
            "degree" => "°",
            "oct" => "oct",
            "frame" => "smp",
            "beat" => "beats",
            _ => "",
        };
        if !known.is_empty() {
            return Some(known.to_string());
        }
        // Custom unit: units:symbol on the unit resource
        let symbol = world.new_uri("http://lv2plug.in/ns/extensions/units#symbol");
        world
            .get(Some(unit), Some(&symbol), None)
            .and_then(|n| n.as_str().map(str::to_string))
    }

    /// An `openrig:stream` description; `None` without a content, or with
    /// no value in a frame
    fn stream(world: &World, node: &Node) -> Option<Stream> {
        let term = |name: &str| {
            world.get(
                Some(node),
                Some(&world.new_uri(&format!("{}{name}", faceplate::NS))),
                None,
            )
        };
        let count = |name: &str| {
            term(name)
                .as_ref()
                .and_then(number)
                .filter(|n| n.is_finite() && *n >= 1.0 && *n <= u32::MAX as f32)
                .map(|n| n as u32)
        };
        Some(Stream {
            content: term("content")?
                .as_uri()?
                .strip_prefix(faceplate::NS)?
                .to_string(),
            length: count("length")?,
            channels: count("channels")?,
            rate: term("rate")
                .as_ref()
                .and_then(number)
                .filter(|r| r.is_finite() && *r > 0.0)
                .unwrap_or(30.0),
        })
    }

    /// Files a plugin loads: its `patch:writable` parameters whose range is
    /// `atom:Path`, with the file types MOD's `mod:fileTypes` gives them
    fn file_params(world: &World, plugin: &lilv::plugin::Plugin) -> Vec<FileParam> {
        let uri = |s: &str| world.new_uri(s);
        let writable = uri("http://lv2plug.in/ns/ext/patch#writable");
        let range = uri("http://www.w3.org/2000/01/rdf-schema#range");
        let label = uri("http://www.w3.org/2000/01/rdf-schema#label");
        let path = uri("http://lv2plug.in/ns/ext/atom#Path");
        let file_types = uri("http://moddevices.com/ns/mod#fileTypes");
        let mut params = Vec::new();
        for param in plugin.value(&writable).iter() {
            let Some(param_uri) = param.as_uri().map(str::to_string) else {
                continue;
            };
            if world.get(Some(&param), Some(&range), None).as_ref() != Some(&path) {
                continue;
            }
            let text = |predicate| {
                world
                    .get(Some(&param), Some(predicate), None)
                    .and_then(|n| n.as_str().map(str::to_string))
            };
            params.push(FileParam {
                label: text(&label).unwrap_or_else(|| {
                    param_uri
                        .rsplit(['#', '/', ':'])
                        .next()
                        .unwrap_or("File")
                        .to_string()
                }),
                extensions: text(&file_types)
                    .map(|t| super::super::scanner::file_type_extensions(&t))
                    .unwrap_or_default(),
                uri: param_uri,
            });
        }
        params
    }

    /// The presets of a plugin's bundle: control values by port symbol,
    /// and the files of its file parameters from their `state:state`
    fn presets(
        world: &World,
        plugin: &lilv::plugin::Plugin,
        file_params: &[FileParam],
    ) -> Vec<FactoryPreset> {
        let uri = |s: &str| world.new_uri(s);
        let preset_class = uri("http://lv2plug.in/ns/ext/presets#Preset");
        let value = uri("http://lv2plug.in/ns/ext/presets#value");
        let port = uri(&format!("{LV2}port"));
        let symbol = uri(&format!("{LV2}symbol"));
        let label = uri("http://www.w3.org/2000/01/rdf-schema#label");
        let state = uri("http://lv2plug.in/ns/ext/state#state");
        let number = |n: &lilv::node::Node| n.as_float().or(n.as_int().map(|i| i as f32));
        let mut presets: Vec<FactoryPreset> = Vec::new();
        let Some(related) = plugin.related(Some(&preset_class)) else {
            return presets;
        };
        for preset in related.iter() {
            // Presets live in files of their own, loaded on demand
            let _ = world.load_resource(&preset);
            let Some(name) = world
                .get(Some(&preset), Some(&label), None)
                .and_then(|n| n.as_str().map(str::to_string))
            else {
                continue;
            };
            let values: Vec<(String, f32)> = world
                .find_nodes(Some(&preset), &port, None)
                .iter()
                .filter_map(|p| {
                    let symbol = world.get(Some(&p), Some(&symbol), None)?;
                    let value = world.get(Some(&p), Some(&value), None)?;
                    Some((symbol.as_str()?.to_string(), number(&value)?))
                })
                .collect();
            let state = world.get(Some(&preset), Some(&state), None);
            let files: Vec<(String, String)> = file_params
                .iter()
                .filter_map(|param| {
                    let file = world.get(state.as_ref(), Some(&uri(&param.uri)), None)?;
                    let path = match file.path() {
                        Some((_, path)) => path,
                        None => file.as_str()?.to_string(),
                    };
                    Some((param.uri.clone(), path))
                })
                .collect();
            // Plugin state other than files is not restored: a preset
            // made only of it would do nothing
            if values.is_empty() && files.is_empty() {
                continue;
            }
            presets.push(FactoryPreset {
                label: name,
                values,
                files,
            });
        }
        presets.sort_by_key(|p| p.label.to_lowercase());
        presets
    }

    /// The `openrig:` faceplate terms of a plugin, as written
    fn faceplate_terms(world: &World, plugin: &lilv::plugin::Plugin) -> Terms {
        let first = |term: &str| {
            plugin
                .value(&world.new_uri(&format!("{}{term}", faceplate::NS)))
                .iter()
                .next()
        };
        // A resource of the vocabulary, by its local name
        let resource = |term: &str| {
            first(term).and_then(|n| {
                n.as_uri()
                    .and_then(|u| u.strip_prefix(faceplate::NS))
                    .map(str::to_string)
            })
        };
        let text = |term: &str| first(term).and_then(|n| n.as_str().map(str::to_string));
        Terms {
            family: resource("family"),
            face_color: text("faceColor"),
            knob_style: resource("knobStyle"),
            finish: resource("finish"),
            wear: first("wear").as_ref().and_then(number),
            plate_name: text("plateName"),
            plate_style: resource("plateStyle"),
            tagline: text("tagline"),
            view: resource("view"),
            dynamics: resource("dynamics"),
            waveform: resource("waveform"),
        }
    }

    pub fn scan(world: &World, sample_rate: f32) -> Vec<PluginInfo> {
        let uri = |s: &str| world.new_uri(s);
        let audio = uri(&format!("{LV2}AudioPort"));
        let control = uri(&format!("{LV2}ControlPort"));
        let cv = uri(&format!("{LV2}CVPort"));
        let input = uri(&format!("{LV2}InputPort"));
        let atom = uri("http://lv2plug.in/ns/ext/atom#AtomPort");
        let toggled = uri(&format!("{LV2}toggled"));
        let integer = uri(&format!("{LV2}integer"));
        let enumeration = uri(&format!("{LV2}enumeration"));
        let optional = uri(&format!("{LV2}connectionOptional"));
        let logarithmic = uri("http://lv2plug.in/ns/ext/port-props#logarithmic");
        let rate_relative = uri(&format!("{LV2}sampleRate"));
        let unit = uri("http://lv2plug.in/ns/extensions/units#unit");
        let designation = uri(&format!("{LV2}designation"));
        let bpm = uri("http://lv2plug.in/ns/ext/time#beatsPerMinute");
        let reports_latency = uri(&format!("{LV2}reportsLatency"));
        let latency = uri(&format!("{LV2}latency"));
        let enabled = uri(&format!("{LV2}enabled"));
        let midi_event = uri(crate::plugins::atom::MIDI_EVENT);
        let position = uri(crate::plugins::atom::TIME_POSITION);
        let patch_message = uri(crate::plugins::atom::PATCH_MESSAGE);
        let face_order = uri(&format!("{}order", faceplate::NS));
        let face_role = uri(&format!("{}role", faceplate::NS));
        let face_primary = uri(&format!("{}primary", faceplate::NS));
        let face_stream = uri(&format!("{}stream", faceplate::NS));
        let rdf_type = uri("http://www.w3.org/1999/02/22-rdf-syntax-ns#type");

        let mut found = Vec::new();
        'plugins: for plugin in world.plugins().iter() {
            let plugin_uri = plugin.uri().as_uri().unwrap_or_default().to_string();
            if !plugin.verify() {
                debug!(uri = %plugin_uri, "Invalid plugin skipped");
                continue;
            }

            for feature in plugin.required_features().iter() {
                let feature = feature.as_uri().unwrap_or_default();
                if !SUPPORTED_FEATURES.contains(&feature) {
                    // Not debug: someone who copied the plugin wants to know
                    warn!(
                        uri = %plugin_uri,
                        feature,
                        "Plugin skipped, it needs an unsupported feature"
                    );
                    continue 'plugins;
                }
            }

            // Faceplate terms count only on OpenRig FX plugins
            let trusted = faceplate::trusted(&plugin_uri);
            let mut ports = Vec::new();
            for port in plugin.iter_ports() {
                let is_input = port.is_a(&input);
                let port_type = if port.is_a(&audio) {
                    if is_input {
                        PortType::AudioInput
                    } else {
                        PortType::AudioOutput
                    }
                } else if port.is_a(&control) {
                    if is_input {
                        PortType::ControlInput
                    } else {
                        PortType::ControlOutput
                    }
                } else if port.is_a(&atom) {
                    if is_input {
                        PortType::AtomInput
                    } else {
                        PortType::AtomOutput
                    }
                } else if port.is_a(&cv) {
                    if is_input {
                        PortType::CVInput
                    } else {
                        PortType::CVOutput
                    }
                } else if port.has_property(&optional) {
                    continue;
                } else {
                    debug!(uri = %plugin_uri, "Plugin skipped, it has a port of unknown type");
                    continue 'plugins;
                };

                // Plugin data: NaN, infinite or reversed ranges are made sane
                let range = port.range();
                let finite =
                    |n: &Option<Node>| n.as_ref().and_then(number).filter(|v| v.is_finite());
                let (min, max, default) = control_range(
                    finite(&range.minimum),
                    finite(&range.maximum),
                    finite(&range.default),
                    port.has_property(&rate_relative).then_some(sample_rate),
                );
                // By value: RDF has no order, lilv gives them as stored
                let mut scale_points: Vec<(String, f32)> = port
                    .scale_points()
                    .iter()
                    .filter_map(|sp| {
                        let value = number(&sp.value()).filter(|v| v.is_finite())?;
                        Some((sp.label().as_str()?.to_string(), value))
                    })
                    .collect();
                scale_points.sort_by(|a, b| a.1.total_cmp(&b.1));

                let unit_name = port.get(&unit).and_then(|u| unit_symbol(world, &u));
                ports.push(PortInfo {
                    index: port.index(),
                    name: port
                        .name()
                        .and_then(|n| n.as_str().map(str::to_string))
                        .unwrap_or_default(),
                    symbol: port
                        .symbol()
                        .and_then(|n| n.as_str().map(str::to_string))
                        .unwrap_or_default(),
                    port_type,
                    min,
                    max,
                    default,
                    toggled: port.has_property(&toggled),
                    integer: port.has_property(&integer),
                    enumeration: port.has_property(&enumeration),
                    logarithmic: port.has_property(&logarithmic),
                    scale_points,
                    tempo: port_type == PortType::ControlInput
                        && (port.get(&designation).is_some_and(|d| d == bpm)
                            || unit_name.as_deref() == Some("BPM")),
                    unit: unit_name,
                    off_value: None,
                    midi: port_type == PortType::AtomInput && port.supports_event(&midi_event),
                    time: port_type == PortType::AtomInput && port.supports_event(&position),
                    patch: port_type == PortType::AtomInput && port.supports_event(&patch_message),
                    latency: port_type == PortType::ControlOutput
                        && (port.has_property(&reports_latency)
                            || port.get(&designation).is_some_and(|d| d == latency)),
                    enabled: port_type == PortType::ControlInput
                        && port.get(&designation).is_some_and(|d| d == enabled),
                    order: (trusted && port_type == PortType::ControlInput)
                        .then(|| rank(port.get(&face_order)))
                        .flatten(),
                    role: trusted
                        .then(|| port.get(&face_role))
                        .flatten()
                        .and_then(|n| n.as_uri()?.strip_prefix(faceplate::NS).map(str::to_string)),
                    primary: (trusted && port_type == PortType::ControlInput)
                        .then(|| rank(port.get(&face_primary)))
                        .flatten(),
                    stream: (trusted && port_type == PortType::AtomOutput)
                        .then(|| port.get(&face_stream))
                        .flatten()
                        .and_then(|node| stream(world, &node)),
                    default_from: None,
                });
            }
            ports.sort_by_key(|p| p.index);

            let count = |t: PortType| ports.iter().filter(|p| p.port_type == t).count();
            let (audio_in, audio_out) = (count(PortType::AudioInput), count(PortType::AudioOutput));
            if audio_in == 0 || audio_out == 0 {
                debug!(uri = %plugin_uri, "Plugin skipped, not an audio effect");
                continue;
            }

            // lilv gives one of the plugin's classes, maybe a broad one (a
            // pitch shifter that is also a spectral plugin): the first of
            // them that names a family wins
            let class_uri = plugin
                .value(&rdf_type)
                .iter()
                .filter_map(|n| n.as_uri().map(str::to_string))
                .find(|uri| {
                    uri.starts_with(LV2)
                        && PluginCategory::from_lv2_class(uri) != PluginCategory::Unknown
                })
                .or_else(|| {
                    plugin
                        .class()
                        .uri()
                        .and_then(|n| n.as_uri().map(str::to_string))
                })
                .unwrap_or_default();
            let category = match class_uri.as_str() {
                "" => PluginCategory::Unknown,
                uri => PluginCategory::from_lv2_class(uri),
            };
            let class = class_uri.rsplit('#').next().unwrap_or_default().to_string();

            let file_params = file_params(world, &plugin);
            let name = plugin
                .name()
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| plugin_uri.clone());
            let faceplate = trusted
                .then(|| faceplate_terms(world, &plugin).faceplate(&plugin_uri, &name))
                .flatten();
            found.push(PluginInfo {
                name,
                author: plugin
                    .author_name()
                    .and_then(|n| n.as_str().map(str::to_string))
                    .unwrap_or_default(),
                uri: plugin_uri,
                category,
                class,
                num_audio_inputs: audio_in,
                num_audio_outputs: audio_out,
                num_control_ports: count(PortType::ControlInput),
                ports,
                presets: presets(world, &plugin, &file_params),
                file_params,
                faceplate,
            });
        }
        found
    }
}

/// Plugin info lookup helper for callers holding only a host reference
pub fn plugin_name(host: &Lv2Host, uri: &str) -> String {
    host.scanner()
        .find_by_uri(uri)
        .map(|info: &PluginInfo| info.name.clone())
        .unwrap_or_else(|| {
            uri.rsplit(['/', '#', ':'])
                .next()
                .unwrap_or(uri)
                .to_string()
        })
}
