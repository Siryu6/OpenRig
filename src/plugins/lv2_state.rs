//! LV2 plugin state (the `state:` extension): what a plugin keeps besides
//! its control ports, saved with lilv as Turtle and given back to new
//! instances of the plugin.
//!
//! - **Saving** runs on the UI thread while the chain plays: the state
//!   extension allows `save()` at the same time as `run()`. Each instance
//!   with the state interface gets a [`Live`] handle, registered with the
//!   host once its chain is built; dropping the instance waits for a save
//!   in progress.
//! - **Restoring** runs on the chain builder thread, on a new instance
//!   before its chain goes to the audio thread (`restore()` must not run
//!   at the same time as anything else on the instance).
//! - **Files** the state refers to are written under a virtual root,
//!   `/openrig-data/`, standing for the data directory: a state saved on
//!   one board finds its files on another. A file the plugin made at run
//!   time (`state:makePath`) is copied into `lv2-state/files/` first. Any
//!   other path stays absolute: it only works on the board that saved it.
//! - lilv's world is not thread-safe and the `lilv` crate does not lock it
//!   for every call: [`lock`] is held around everything that touches the
//!   world of a running catalogue (instantiation, freeing an instance,
//!   saving, restoring).

use super::lv2_state_dir::{FILES_DIR, SCRATCH_DIR, STATE_DIR};
use crate::sync::MutexExt;
use lilv::sys as lib;
use lv2_raw::core::LV2Feature;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use tracing::warn;

pub const INTERFACE: &str = "http://lv2plug.in/ns/ext/state#interface";
pub const MAP_PATH: &str = "http://lv2plug.in/ns/ext/state#mapPath";
pub const MAKE_PATH: &str = "http://lv2plug.in/ns/ext/state#makePath";
pub const FREE_PATH: &str = "http://lv2plug.in/ns/ext/state#freePath";

/// Where the data directory stands in a saved state
pub const VIRTUAL_ROOT: &str = "/openrig-data/";
/// Subject of the state descriptions written
const STATE_URI: &str = "urn:openrig:state";
/// A state larger than this is not kept (presets stay small to load)
pub const MAX_STATE_BYTES: usize = 256 * 1024;

// LV2_State_Flags
const IS_POD: u32 = 1;
const IS_PORTABLE: u32 = 2;

/// The lock around every use of a running catalogue's lilv world
pub fn lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.locked()
}

/// Remove what instances of a previous run made at run time and no state
/// copied (their scratch folders). At start-up, before any instance.
pub fn clean_scratch(data_dir: &Path) {
    let scratch = data_dir.join(STATE_DIR).join(SCRATCH_DIR);
    if scratch.exists() {
        if let Err(e) = std::fs::remove_dir_all(&scratch) {
            warn!(path = %scratch.display(), error = %e, "Cannot clean the LV2 scratch folder");
        }
    }
}

// --- Paths -----------------------------------------------------------------

/// Lexically normalized absolute path (`.` and `..` resolved, no symlink
/// followed); None for a relative path
fn normalize(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    Some(out)
}

/// A relative path made only of plain names (no `..`, no root)
fn safe_relative(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    let plain = !path.as_os_str().is_empty()
        && path.components().all(|c| matches!(c, Component::Normal(_)));
    plain.then(|| path.to_path_buf())
}

/// The path written in a state for the file at `path`: under
/// [`VIRTUAL_ROOT`] when it is in `data_dir`, unchanged otherwise
pub fn abstract_path(data_dir: &Path, path: &Path) -> String {
    let data = normalize(data_dir);
    if let (Some(data), Some(path)) = (data, normalize(path)) {
        if let Ok(rel) = path.strip_prefix(&data) {
            if let Some(rel) = rel.to_str().filter(|r| !r.is_empty()) {
                return format!("{VIRTUAL_ROOT}{rel}");
            }
        }
    }
    path.to_string_lossy().into_owned()
}

/// The file a path read from a state stands for: in `data_dir` for one
/// under [`VIRTUAL_ROOT`] (None if it tries to leave it), unchanged
/// otherwise
pub fn absolute_path(data_dir: &Path, path: &str) -> Option<PathBuf> {
    match path.strip_prefix(VIRTUAL_ROOT) {
        Some(rel) => safe_relative(rel).map(|rel| data_dir.join(rel)),
        None => Some(PathBuf::from(path)),
    }
}

/// Copy a file a plugin made at run time where states keep their files,
/// named after its content (the same file saved twice is kept once);
/// returns the copy
fn keep_made_file(data_dir: &Path, file: &Path) -> std::io::Result<PathBuf> {
    use std::hash::{Hash, Hasher};
    let bytes = std::fs::read(file)?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    let name = file
        .file_name()
        .ok_or_else(|| std::io::Error::other("no file name"))?;
    let dir = data_dir
        .join(STATE_DIR)
        .join(FILES_DIR)
        .join(format!("{:016x}", hasher.finish()));
    let copy = dir.join(name);
    if !copy.exists() {
        std::fs::create_dir_all(&dir)?;
        // `.tmp`: never taken by a backup half written
        let partial = dir.join(".partial.tmp");
        std::fs::write(&partial, &bytes)?;
        std::fs::rename(&partial, &copy)?;
    }
    Ok(copy)
}

/// What the path features of one instance work with
struct PathContext {
    data_dir: PathBuf,
    /// Where `state:makePath` puts the files the plugin makes (created
    /// on first use, removed with the instance)
    scratch: PathBuf,
}

impl PathContext {
    fn abstract_path(&self, path: &Path) -> String {
        let made = normalize(path).is_some_and(|p| p.starts_with(&self.scratch));
        if made && path.is_file() {
            match keep_made_file(&self.data_dir, path) {
                Ok(copy) => return abstract_path(&self.data_dir, &copy),
                Err(e) => {
                    warn!(path = %path.display(), error = %e, "Cannot keep a file of a plugin state")
                }
            }
        }
        abstract_path(&self.data_dir, path)
    }

    fn make_path(&self, path: &str) -> PathBuf {
        // Plugins give a relative name; anything else is reduced to one
        let rel = safe_relative(path).unwrap_or_else(|| {
            let name = Path::new(path)
                .file_name()
                .map_or_else(|| "file".into(), |n| n.to_owned());
            PathBuf::from(name)
        });
        let full = self.scratch.join(rel);
        if let Some(parent) = full.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                warn!(path = %parent.display(), error = %e, "Cannot make a folder for a plugin");
            }
        }
        full
    }
}

impl Drop for PathContext {
    fn drop(&mut self) {
        if self.scratch.exists() {
            if let Err(e) = std::fs::remove_dir_all(&self.scratch) {
                warn!(path = %self.scratch.display(), error = %e, "Cannot remove a plugin's scratch folder");
            }
        }
    }
}

/// A copy of `s` allocated with malloc: plugins without `state:freePath`
/// free the paths they get with `free()`
fn malloc_string(s: &str) -> *mut c_char {
    let bytes = s.as_bytes();
    // SAFETY: malloc of len + 1 bytes, checked for null, filled with the
    // bytes (no NUL inside: they come from a str made from paths) and a NUL
    unsafe {
        let ptr = libc::malloc(bytes.len() + 1).cast::<u8>();
        if ptr.is_null() {
            return std::ptr::null_mut();
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        *ptr.add(bytes.len()) = 0;
        ptr.cast()
    }
}

/// # Safety
/// `handle` is the `PathContext` of the feature (alive with the instance),
/// `path` null or a NUL-terminated string (the LV2 contract)
unsafe fn with_path(
    handle: *mut c_void,
    path: *const c_char,
    f: impl FnOnce(&PathContext, &str) -> String,
) -> *mut c_char {
    if handle.is_null() || path.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: see the function's contract
    let (context, path) = unsafe { (&*(handle as *const PathContext), CStr::from_ptr(path)) };
    match path.to_str() {
        Ok(path) => malloc_string(&f(context, path)),
        Err(_) => malloc_string(&path.to_string_lossy()),
    }
}

/// `LV2_State_Map_Path::abstract_path`
unsafe extern "C" fn map_abstract(handle: *mut c_void, path: *const c_char) -> *mut c_char {
    // SAFETY: called by the plugin with the handle of the feature
    unsafe { with_path(handle, path, |c, p| c.abstract_path(Path::new(p))) }
}

/// `LV2_State_Map_Path::absolute_path`
unsafe extern "C" fn map_absolute(handle: *mut c_void, path: *const c_char) -> *mut c_char {
    // SAFETY: called by the plugin with the handle of the feature
    unsafe {
        with_path(handle, path, |c, p| {
            absolute_path(&c.data_dir, p)
                .map(|p| p.to_string_lossy().into_owned())
                // A path trying to leave the data directory leads nowhere
                .unwrap_or_else(|| format!("{VIRTUAL_ROOT}.invalid"))
        })
    }
}

/// `LV2_State_Make_Path::path`
unsafe extern "C" fn make_path(handle: *mut c_void, path: *const c_char) -> *mut c_char {
    // SAFETY: called by the plugin with the handle of the feature
    unsafe {
        with_path(handle, path, |c, p| {
            c.make_path(p).to_string_lossy().into_owned()
        })
    }
}

/// `LV2_State_Free_Path::free_path`
unsafe extern "C" fn free_path(_handle: *mut c_void, path: *mut c_char) {
    // SAFETY: a path returned by one of the functions above, malloc'd
    unsafe { libc::free(path.cast()) }
}

#[repr(C)]
struct MapPath {
    handle: *mut c_void,
    abstract_path: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char,
    absolute_path: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char,
}

#[repr(C)]
struct MakePath {
    handle: *mut c_void,
    path: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char,
}

#[repr(C)]
struct FreePath {
    handle: *mut c_void,
    free_path: unsafe extern "C" fn(*mut c_void, *mut c_char),
}

/// The `state:mapPath`, `state:makePath` and `state:freePath` features of
/// one instance, given at instantiation and to every save and restore.
/// Owned by the instance's `FeatureSet`: plugins may keep the pointers.
pub struct PathFeatures {
    _context: Box<PathContext>,
    map: Box<MapPath>,
    make: Box<MakePath>,
    free: Box<FreePath>,
}

impl PathFeatures {
    pub fn new(data_dir: &Path) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // A folder per instance made, never reused: an instance dropped
        // after its replacement was made does not remove its files
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let scratch = data_dir
            .join(STATE_DIR)
            .join(SCRATCH_DIR)
            .join(format!("{}-{n}", std::process::id()));
        let context = Box::new(PathContext {
            data_dir: normalize(data_dir).unwrap_or_else(|| data_dir.to_path_buf()),
            scratch: normalize(&scratch).unwrap_or(scratch),
        });
        let handle = &*context as *const PathContext as *mut c_void;
        Self {
            map: Box::new(MapPath {
                handle,
                abstract_path: map_abstract,
                absolute_path: map_absolute,
            }),
            make: Box::new(MakePath {
                handle,
                path: make_path,
            }),
            free: Box::new(FreePath { handle, free_path }),
            _context: context,
        }
    }

    /// (URI, data) of each feature
    pub fn data(&self) -> [(&'static str, *mut c_void); 3] {
        [
            (MAP_PATH, &*self.map as *const MapPath as *mut c_void),
            (MAKE_PATH, &*self.make as *const MakePath as *mut c_void),
            (FREE_PATH, &*self.free as *const FreePath as *mut c_void),
        ]
    }
}

// --- Saving and restoring --------------------------------------------------

/// URID map and unmap handed to lilv (the process-wide table)
struct Urids {
    map: lv2_raw::LV2UridMap,
    unmap: super::lv2_features::UridUnmap,
}

impl Urids {
    fn new() -> Self {
        Self {
            map: super::lv2_features::lilv_urid_map(),
            unmap: super::lv2_features::UridUnmap::new(),
        }
    }
}

/// What lilv needs to reach one instance
struct Target {
    world: *mut lib::LilvWorld,
    plugin: *const lib::LilvPlugin,
    instance: lib::LilvInstanceImpl,
    /// Null-terminated features for `save()` (no worker: saving runs at
    /// the same time as `run()`); they point into the instance's
    /// `FeatureSet`
    features: Vec<*const LV2Feature>,
    /// Keeps the world (and so the plugin) alive
    _plugin: lilv::plugin::Plugin,
}

// SAFETY: the pointers lead to the lilv world (kept alive by `_plugin`,
// used under `lock()`) and to the instance and its features, which outlive
// the target (see `LiveGuard`)
unsafe impl Send for Target {}

/// A running instance whose state can be saved from another thread
pub struct Live {
    uri: String,
    target: Mutex<Option<Target>>,
}

impl Live {
    /// # Safety
    /// `instance` is an instance of `plugin` from `world`, and it and the
    /// features stay valid until the [`LiveGuard`] returned is dropped.
    pub unsafe fn new(
        uri: &str,
        world: &lilv::World,
        plugin: lilv::plugin::Plugin,
        instance: &lilv::instance::Instance,
        features: Vec<*const LV2Feature>,
    ) -> Option<(Arc<Live>, LiveGuard)> {
        let descriptor = instance.descriptor()? as *const _;
        let uri_c = CString::new(uri).ok()?;
        let _world = lock();
        let world_ptr = world.as_ptr();
        // SAFETY: under the lock; the node is freed right after the lookup
        let plugin_ptr = unsafe {
            let node = lib::lilv_new_uri(world_ptr, uri_c.as_ptr());
            if node.is_null() {
                return None;
            }
            let found =
                lib::lilv_plugins_get_by_uri(lib::lilv_world_get_all_plugins(world_ptr), node);
            lib::lilv_node_free(node);
            found
        };
        if plugin_ptr.is_null() {
            return None;
        }
        let mut features = features;
        features.push(std::ptr::null());
        let live = Arc::new(Live {
            uri: uri.to_string(),
            target: Mutex::new(Some(Target {
                world: world_ptr,
                plugin: plugin_ptr,
                instance: lib::LilvInstanceImpl {
                    lv2_descriptor: descriptor,
                    lv2_handle: instance.handle(),
                    pimpl: std::ptr::null_mut(),
                },
                features,
                _plugin: plugin,
            })),
        });
        let guard = LiveGuard(live.clone());
        Some((live, guard))
    }

    /// URI of the plugin
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// Save the state of the instance: the Turtle, None when the plugin
    /// saved nothing; Err when the instance is gone or saving failed
    pub fn save(&self) -> anyhow::Result<Option<String>> {
        let mut target = self.target.locked();
        let target = target
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Instance gone"))?;
        let mut urids = Urids::new();
        let subject = CString::new(STATE_URI)?;
        let _world = lock();
        // SAFETY: the instance is alive (the guard clears the target before
        // it goes, and waits for this lock), the world too (`_plugin`); the
        // world is used under `lock()`; the state is freed below
        unsafe {
            let state = lib::lilv_state_new_from_instance(
                target.plugin,
                &mut target.instance,
                &mut urids.map,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                None,
                std::ptr::null_mut(),
                IS_POD | IS_PORTABLE,
                target.features.as_ptr(),
            );
            if state.is_null() {
                anyhow::bail!("lilv made no state");
            }
            let empty = lib::lilv_state_get_num_properties(state) == 0;
            let text = (!empty).then(|| {
                lib::lilv_state_to_string(
                    target.world,
                    &mut urids.map,
                    (&mut urids.unmap as *mut super::lv2_features::UridUnmap).cast(),
                    state,
                    subject.as_ptr(),
                    std::ptr::null(),
                )
            });
            lib::lilv_state_free(state);
            match text {
                None => Ok(None),
                Some(text) if text.is_null() => anyhow::bail!("lilv could not write the state"),
                Some(text) => {
                    let out = CStr::from_ptr(text).to_str().map(str::to_string);
                    lib::lilv_free(text.cast());
                    Ok(Some(out?))
                }
            }
        }
    }
}

/// Held by the instance: clears its [`Live`] before the instance goes,
/// waiting for a save in progress
pub struct LiveGuard(Arc<Live>);

impl Drop for LiveGuard {
    fn drop(&mut self) {
        *self.0.target.locked() = None;
    }
}

/// Restore `turtle` (made by [`Live::save`]) into a new instance of `uri`.
///
/// # Safety
/// `instance` is an instance of the plugin `uri` from `world`, not running
/// anywhere else (restoring is in the instantiation threading class);
/// `features` is null-terminated and valid for the call.
pub unsafe fn restore(
    world: &lilv::World,
    uri: &str,
    instance: &lilv::instance::Instance,
    features: &[*const LV2Feature],
    turtle: &str,
) -> anyhow::Result<()> {
    let text = CString::new(turtle)?;
    let descriptor = instance
        .descriptor()
        .ok_or_else(|| anyhow::anyhow!("no descriptor"))? as *const _;
    let mut instance = lib::LilvInstanceImpl {
        lv2_descriptor: descriptor,
        lv2_handle: instance.handle(),
        pimpl: std::ptr::null_mut(),
    };
    let mut urids = Urids::new();
    let _world = lock();
    let world = world.as_ptr();
    // SAFETY: the world is used under `lock()`; the state is freed below;
    // see the function's contract for the instance and features
    unsafe {
        let state = lib::lilv_state_new_from_string(world, &mut urids.map, text.as_ptr());
        if state.is_null() {
            anyhow::bail!("not a state lilv can read");
        }
        let applies_to = lib::lilv_state_get_plugin_uri(state);
        let same = !applies_to.is_null()
            && CStr::from_ptr(lib::lilv_node_as_uri(applies_to)).to_bytes() == uri.as_bytes();
        if same {
            lib::lilv_state_restore(
                state,
                &mut instance,
                None,
                std::ptr::null_mut(),
                0,
                features.as_ptr(),
            );
        }
        lib::lilv_state_free(state);
        if !same {
            anyhow::bail!("the state is for another plugin");
        }
    }
    Ok(())
}

// --- Registry --------------------------------------------------------------

/// The instances whose state can be saved, by block: the host keeps one,
/// the chain builder fills it, the UI side saves from it
#[derive(Default)]
pub struct Registry {
    live: Mutex<HashMap<usize, Vec<Registered>>>,
}

/// An instance of a block and the spec generation it was built for
type Registered = (u64, Weak<Live>);

/// The state saved from a block's instance
pub struct Saved {
    pub uri: String,
    /// Spec generation the instance was built for
    pub generation: u64,
    /// None: the plugin keeps nothing (or nothing small enough)
    pub state: Option<String>,
}

impl Registry {
    /// `live` is the instance of block `instance_id` in the chain built for
    /// spec `generation`
    pub fn register(&self, instance_id: usize, generation: u64, live: &Arc<Live>) {
        let mut map = self.live.locked();
        let entries = map.entry(instance_id).or_default();
        entries.retain(|(_, live)| live.strong_count() > 0);
        entries.push((generation, Arc::downgrade(live)));
    }

    /// Save the state of every block whose newest instance still runs and
    /// comes from spec `since` or later (older ones belong to a chain that
    /// was replaced, a preset loaded since for instance)
    pub fn save_all(&self, since: u64) -> HashMap<usize, Saved> {
        let lives: Vec<(usize, u64, Arc<Live>)> = {
            let mut map = self.live.locked();
            map.retain(|_, entries| {
                entries.retain(|(_, live)| live.strong_count() > 0);
                !entries.is_empty()
            });
            map.iter()
                .filter_map(|(&id, entries)| {
                    let (generation, live) = entries.iter().max_by_key(|(g, _)| *g)?;
                    (*generation >= since).then(|| Some((id, *generation, live.upgrade()?)))?
                })
                .collect()
        };
        let mut saved = HashMap::new();
        for (id, generation, live) in lives {
            match live.save() {
                Ok(state) => {
                    let state = state.filter(|s| {
                        let fits = s.len() <= MAX_STATE_BYTES;
                        if !fits {
                            warn!(plugin = %live.uri(), bytes = s.len(), "Plugin state too large to keep");
                        }
                        fits
                    });
                    saved.insert(
                        id,
                        Saved {
                            uri: live.uri().to_string(),
                            generation,
                            state,
                        },
                    );
                }
                Err(e) => {
                    // A chain dropped meanwhile: what was saved last stays
                    tracing::debug!(plugin = %live.uri(), error = format_args!("{e:#}"), "Plugin state not saved");
                }
            }
        }
        saved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_in_the_data_dir_are_portable() {
        let data = Path::new("/data/pedalboard");
        assert_eq!(
            abstract_path(data, Path::new("/data/pedalboard/models/Amp/a b.nam")),
            "/openrig-data/models/Amp/a b.nam"
        );
        assert_eq!(
            abstract_path(data, Path::new("/data/pedalboard/./models/../lv2/x.wav")),
            "/openrig-data/lv2/x.wav"
        );
        // Outside: unchanged, not portable
        assert_eq!(
            abstract_path(data, Path::new("/usr/lib/lv2/ir.wav")),
            "/usr/lib/lv2/ir.wav"
        );
        assert_eq!(
            abstract_path(data, Path::new("/data/pedalboard-2/x")),
            "/data/pedalboard-2/x"
        );
        // The folder itself is no file
        assert_eq!(
            abstract_path(data, Path::new("/data/pedalboard")),
            "/data/pedalboard"
        );
    }

    #[test]
    fn virtual_paths_cannot_leave_the_data_dir() {
        let data = Path::new("/home/me/pb");
        assert_eq!(
            absolute_path(data, "/openrig-data/models/a.nam"),
            Some(PathBuf::from("/home/me/pb/models/a.nam"))
        );
        assert_eq!(absolute_path(data, "/openrig-data/../etc/passwd"), None);
        assert_eq!(absolute_path(data, "/openrig-data/models/../../x"), None);
        assert_eq!(absolute_path(data, "/openrig-data/"), None);
        assert_eq!(
            absolute_path(data, "/usr/share/x.wav"),
            Some(PathBuf::from("/usr/share/x.wav"))
        );
    }

    #[test]
    fn made_files_are_kept_by_content() {
        let dir = std::env::temp_dir().join(format!("openrig-state-test-{}", std::process::id()));
        let features = PathFeatures::new(&dir);
        let context = &features._context;
        let made = context.make_path("rec/take.wav");
        assert!(made.starts_with(&context.scratch));
        std::fs::write(&made, b"audio").unwrap();
        let saved = context.abstract_path(&made);
        assert!(
            saved.starts_with("/openrig-data/lv2-state/files/"),
            "{saved}"
        );
        assert!(saved.ends_with("/take.wav"));
        let copy = absolute_path(&dir, &saved).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"audio");
        // Same content, same copy
        assert_eq!(context.abstract_path(&made), saved);
        // A name trying to leave the scratch folder stays in it
        assert!(context
            .make_path("../../evil")
            .starts_with(&context.scratch));
        let scratch = context.scratch.clone();
        drop(features);
        assert!(!scratch.exists());
        assert!(copy.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
