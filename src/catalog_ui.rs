//! Plugin store page: the signed catalog index (kept on the board, so it
//! can be browsed offline), search and families, the page of an entry,
//! installing, updating and removing. Downloads and installs run on a
//! worker thread; once a bundle is in place the LV2 plugins are scanned
//! again, so the new plugin can be added to the chain at once.

use pedalboard::sync::MutexExt;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use slint::{Color, ComponentHandle, Image, Weak};
use tracing::{info, warn};

use pedalboard::state::AppState;
use pedalboard::store::index::{Index, Package, Plugin};
use pedalboard::store::install::Installed;
use pedalboard::store::{self, Status, Store};
use pedalboard::ui::search;
use pedalboard::ui::slint_bridge::{block_color, rack_color};

use crate::{job, model, plates, rgb, spawn, ui, App, CatalogFamily, CatalogItem, Steps};

/// Families in the order of the Add effect page
const FAMILIES: [&str; 9] = [
    "Distortion",
    "Simulator",
    "Dynamics",
    "Filter",
    "Modulation",
    "Pitch",
    "Delay",
    "Reverb",
    "Utility",
];
/// The catalog is checked again when the Store page opens past this age
const REFRESH_AFTER: Duration = Duration::from_secs(6 * 3600);

/// What is going on with an entry right now
#[derive(Debug, Clone)]
enum Job {
    Installing(f32),
    Removing,
}

struct Page {
    store: Store,
    index: Option<Index>,
    installed: Vec<Installed>,
    jobs: HashMap<String, Job>,
    /// Last error per entry
    notes: HashMap<String, String>,
    pictures: HashMap<String, Image>,
    /// The same pictures by plugin URI, for the rack and the browser, and
    /// whether each shows the gear's face
    faces: HashMap<String, (Image, bool)>,
    /// Pictures arrived since the page was last redrawn, and whether one of
    /// them is of an installed plugin (so the rack and browser show it too)
    arrived: Option<bool>,
    /// Pictures being downloaded
    loading: HashSet<String>,
    query: String,
    family: String,
    busy: bool,
    /// Last refresh error, shown under the search field
    error: Option<String>,
    refreshed: Option<Instant>,
}

thread_local! {
    static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
}

fn with_page<R>(f: impl FnOnce(&mut Page) -> R) -> Option<R> {
    PAGE.with(|p| crate::borrow_page(p, "Store page")?.as_mut().map(f))
}

/// Pictures downloaded at once
const PICTURE_WORKERS: usize = 4;

/// The store picture of plugin `uri`, once downloaded, and whether it shows
/// the gear's face (so may stand for its block in the rack)
pub fn picture_for(uri: &str) -> Option<(Image, bool)> {
    with_page(|p| p.faces.get(uri).cloned()).flatten()
}

fn colour(plugin: &Plugin) -> Color {
    let name = match (plugin.kind.as_str(), plugin.family.as_str()) {
        ("cab", _) => "orange",
        ("amp" | "combo", _) | (_, "Simulator") => "red",
        (_, "Distortion") => "yellow",
        (_, "Dynamics") => "pink",
        (_, "Filter") => "purple",
        (_, "Modulation") => "blue",
        (_, "Pitch") => "lime",
        (_, "Delay") => "green",
        (_, "Reverb") => "teal",
        _ => "silver",
    };
    rgb(block_color(name).unwrap_or(0x696c72))
}

/// The words the search looks in: name, maker, family, tags, inspiration…
fn search_words(plugin: &Plugin) -> String {
    format!(
        "{} {} {} {} {} {} {}",
        plugin.name,
        plugin.author,
        plugin.family,
        plugin.subcategory,
        plugin.inspired_by,
        plugin.tags.join(" "),
        plugin.summary
    )
}

/// Whether the entry matches every word of the search
fn matches(plugin: &Plugin, query: &str) -> bool {
    search::matches(&search::fold(&search_words(plugin)), query)
}

/// The store's words for installed plugin `uri` (family, tags, inspiration…),
/// so the Add effect page finds it by them too; empty if the store has no
/// entry for it
pub fn search_words_for(uri: &str) -> String {
    with_page(|p| {
        p.index
            .as_ref()?
            .entries()
            .find(|(_, e)| e.uri == uri)
            .map(|(_, e)| search_words(e))
    })
    .flatten()
    .unwrap_or_default()
}

impl Page {
    fn status(&self, state: &AppState, package: &Package, plugin: &Plugin) -> Status {
        let loaded = state.lv2_host.scanner().find_by_uri(&plugin.uri).is_some();
        store::status(
            package,
            plugin,
            &self.installed,
            state.lv2_host.bundled(),
            loaded,
        )
    }

    /// The entry of `plugin`; an installed OpenRig FX plugin shows its face,
    /// its plate drawn at `plate_size`
    fn item(
        &self,
        state: &AppState,
        package: &Package,
        plugin: &Plugin,
        plate_size: Option<(u32, u32)>,
    ) -> CatalogItem {
        let status = self.status(state, package, plugin);
        let built_in = store::built_in(package, plugin, state.lv2_host.bundled()).is_some();
        let scanner = state.lv2_host.scanner();
        let info = scanner.find_by_uri(&plugin.uri);
        let face = info.and_then(|i| i.faceplate.as_ref());
        let (name, progress) = match self.jobs.get(&plugin.id) {
            Some(Job::Installing(p)) => ("installing", *p),
            Some(Job::Removing) => ("removing", 0.0),
            None => (status.name(), 0.0),
        };
        let note = self
            .notes
            .get(&plugin.id)
            .cloned()
            .unwrap_or_else(|| match &status {
                Status::Unavailable(reason) => reason.clone(),
                Status::Update {
                    installed,
                    built_in: true,
                } => format!("Version {installed} comes with OpenRig."),
                Status::Update { installed, .. } => format!("Version {installed} is installed."),
                Status::Manual => {
                    "Found on this pedalboard, not installed by the store: it is left as it is."
                        .to_string()
                }
                _ => String::new(),
            });
        let picture = self.pictures.get(&plugin.id);
        CatalogItem {
            id: plugin.id.as_str().into(),
            name: plugin.name.as_str().into(),
            author: plugin.author.as_str().into(),
            family: plugin.family.as_str().into(),
            subcategory: plugin.subcategory.as_str().into(),
            summary: plugin.summary.as_str().into(),
            description: plugin.description.as_str().into(),
            inspired_by: plugin.inspired_by.as_str().into(),
            tags: plugin.tags.join(" ").into(),
            version: package.version.as_str().into(),
            license: plugin.license.as_str().into(),
            source: package.source.url.as_str().into(),
            official: package.origin == "upstream",
            size: package
                .artifact()
                .map(|a| pedalboard::ui::text::size(a.size))
                .unwrap_or_default()
                .into(),
            controls: plugin.controls.len() as i32,
            state: name.into(),
            built_in,
            note: note.into(),
            progress,
            kind: plugin.kind.as_str().into(),
            // Once installed, as its block in the rack
            color: match info {
                Some(info) => rgb(rack_color(None, &info.uri, Some(info)).1),
                None => colour(plugin),
            },
            picture: picture.cloned().unwrap_or_default(),
            has_picture: picture.is_some(),
            picture_credit: plugin
                .media
                .picture
                .as_ref()
                .map(|p| format!("{}, {}", p.credit, p.license))
                .unwrap_or_default()
                .into(),
            faceplate: plates::block_face(&plugin.uri, face, info.map(|i| &i.category), plate_size),
        }
    }

    fn status_line(&self) -> String {
        let Some(index) = &self.index else {
            return self.error.clone().unwrap_or_default();
        };
        let date = index.generated.get(..10).unwrap_or(&index.generated);
        let mut line = format!("Catalog of {date}");
        if index.is_stale() {
            line.push_str(" · out of date: refresh it to install");
        }
        if let Some(error) = &self.error {
            line = format!("{error} · showing the {}", line.to_lowercase());
        }
        line
    }

    fn show(&self, app: &App, state: &AppState) {
        // Plates are drawn up to twice their rack size on the entry's page
        let plate_size = plates::block_size(app, 2.0);
        let entries: Vec<(&Package, &Plugin)> =
            self.index.iter().flat_map(|i| i.entries()).collect();
        let found: Vec<&(&Package, &Plugin)> = entries
            .iter()
            .filter(|(_, p)| matches(p, &self.query))
            .collect();
        let mut families = vec![CatalogFamily {
            name: "All".into(),
            count: found.len() as i32,
        }];
        // While searching, only the families that have a match (and the picked one)
        families.extend(
            FAMILIES
                .iter()
                .map(|f| CatalogFamily {
                    name: (*f).into(),
                    count: found.iter().filter(|(_, p)| p.family == *f).count() as i32,
                })
                .filter(|f| {
                    self.query.trim().is_empty() || f.count > 0 || f.name == self.family.as_str()
                }),
        );
        let items: Vec<CatalogItem> = found
            .iter()
            .filter(|(_, p)| self.family == "All" || p.family == self.family)
            .map(|(package, plugin)| self.item(state, package, plugin, plate_size))
            .collect();
        app.set_catalog_items(model(items));
        app.set_catalog_families(model(families));
        app.set_catalog_query(self.query.as_str().into());
        app.set_catalog_family(self.family.as_str().into());
        app.set_catalog_total(entries.len() as i32);
        app.set_catalog_status(self.status_line().into());
        app.set_catalog_busy(self.busy);
    }
}

/// Show the page again from its current state
fn redraw(app: &App, state: &AppState) {
    with_page(|p| p.show(app, state));
}

pub fn setup(app: &App, state: &Arc<AppState>) {
    app.global::<crate::Features>().set_store(true);
    let store = Store::new(&pedalboard::state::data_dir());
    store::install::clean(&store.lv2_dir);
    let index = store.cached();
    let page = Page {
        installed: store.installed(),
        index,
        store,
        jobs: HashMap::new(),
        notes: HashMap::new(),
        pictures: HashMap::new(),
        faces: HashMap::new(),
        arrived: None,
        loading: HashSet::new(),
        query: String::new(),
        family: "All".into(),
        busy: false,
        error: None,
        refreshed: None,
    };
    PAGE.with(|p| *p.borrow_mut() = Some(page));
    load_pictures(app, state);
    redraw(app, state);
    // The Add effect page also searches by the store's words
    crate::browser_ui::set_plugins(app, state);

    let weak = app.as_weak();
    let st = state.clone();
    app.on_catalog_search(move |q| {
        let Some(app) = weak.upgrade() else { return };
        with_page(|p| p.query = q.to_string());
        redraw(&app, &st);
    });

    let weak = app.as_weak();
    let st = state.clone();
    app.on_catalog_pick_family(move |f| {
        let Some(app) = weak.upgrade() else { return };
        with_page(|p| p.family = f.to_string());
        redraw(&app, &st);
    });

    let weak = app.as_weak();
    let st = state.clone();
    app.on_catalog_opened(move || {
        let Some(app) = weak.upgrade() else { return };
        let due = with_page(|p| {
            p.index.is_none()
                || p.index.as_ref().is_some_and(Index::is_stale)
                || p.refreshed.is_none_or(|t| t.elapsed() > REFRESH_AFTER)
        });
        redraw(&app, &st);
        if due == Some(true) {
            refresh(&app, &st, false);
        }
    });

    let weak = app.as_weak();
    let st = state.clone();
    app.on_catalog_refresh(move || {
        let Some(app) = weak.upgrade() else { return };
        refresh(&app, &st, true);
    });

    let weak = app.as_weak();
    let st = state.clone();
    app.on_catalog_install(move |id| {
        let Some(app) = weak.upgrade() else { return };
        install(&app, &st, id.to_string());
    });

    let weak = app.as_weak();
    let st = state.clone();
    app.on_catalog_remove(move |id| {
        let Some(app) = weak.upgrade() else { return };
        remove(&app, &st, id.to_string());
    });

    let st = state.clone();
    app.on_catalog_uri(move |id| {
        with_page(|p| {
            let (_, plugin) = p.index.as_ref()?.find(&id)?;
            st.lv2_host
                .scanner()
                .find_by_uri(&plugin.uri)
                .map(|_| plugin.uri.clone())
        })
        .flatten()
        .unwrap_or_default()
        .into()
    });
}

/// Download the index again, on a worker thread; asked from the refresh
/// button, also look again for plugins copied by hand into the LV2 folder
fn refresh(app: &App, state: &Arc<AppState>, rescan: bool) {
    let Some(store) = with_page(|p| {
        if p.busy {
            return None;
        }
        p.busy = true;
        Some(p.store.clone())
    })
    .flatten() else {
        return;
    };
    redraw(app, state);
    let st = state.clone();
    let work = move |_: &Weak<App>| {
        let result = store.refresh();
        if rescan {
            st.lv2_host.rescan();
        }
        result
    };
    let st = state.clone();
    job(app, "store-refresh", work, move |app, result| {
        let result = result.unwrap_or_else(|| Err(anyhow::anyhow!("cannot start it now")));
        with_page(|p| {
            p.busy = false;
            p.installed = p.store.installed();
            match result {
                Ok(index) => {
                    info!(serial = %index.serial, "Plugin catalog loaded");
                    p.index = Some(index);
                    p.error = None;
                    p.refreshed = Some(Instant::now());
                }
                Err(e) => {
                    warn!(
                        error = format_args!("{e:#}"),
                        "Plugin catalog not refreshed"
                    );
                    p.error = Some(format!("Cannot refresh the catalog: {e}"));
                }
            }
        });
        // New plugins after a rescan; new store words to search by
        crate::browser_ui::set_plugins(app, &st);
        redraw(app, &st);
        load_pictures(app, &st);
    });
}

/// Pictures of the entries: from the media cache, else downloaded by a few
/// worker threads and shown as they arrive. Plugins already on the board
/// come first: their picture also shows in the rack and the Add effect page.
/// How long pictures arriving together wait to be shown in one redraw
const PICTURE_BATCH: Duration = Duration::from_millis(150);

/// A picture is ready: redraw once for every picture of the next moment,
/// not once per picture (the page, and with `here` the browser and rack)
fn picture_arrived(app: &App, state: &Arc<AppState>, here: bool) {
    let Some(first) = with_page(|p| {
        let first = p.arrived.is_none();
        p.arrived = Some(p.arrived.unwrap_or(false) || here);
        first
    }) else {
        return;
    };
    if !first {
        return;
    }
    let (weak, st) = (app.as_weak(), state.clone());
    slint::Timer::single_shot(PICTURE_BATCH, move || {
        let Some(app) = weak.upgrade() else { return };
        let here = with_page(|p| p.arrived.take()).flatten().unwrap_or(false);
        redraw(&app, &st);
        if here {
            crate::browser_ui::set_plugins(&app, &st);
            crate::refresh_chain(&app, &st);
        }
    });
}

fn load_pictures(app: &App, state: &Arc<AppState>) {
    let scanner = state.lv2_host.scanner();
    let Some((store, wanted)) = with_page(|p| {
        let mut wanted: Vec<(Plugin, bool)> = p
            .index
            .iter()
            .flat_map(|i| i.entries())
            .filter(|(_, e)| {
                e.media.picture.is_some()
                    && !p.pictures.contains_key(&e.id)
                    && !p.loading.contains(&e.id)
            })
            .map(|(_, e)| (e.clone(), scanner.find_by_uri(&e.uri).is_some()))
            .collect();
        wanted.sort_by_key(|(_, here)| !here);
        p.loading.extend(wanted.iter().map(|(e, _)| e.id.clone()));
        (p.store.clone(), wanted)
    }) else {
        return;
    };
    if wanted.is_empty() {
        return;
    }
    let workers = wanted.len().min(PICTURE_WORKERS);
    let queue = Arc::new(Mutex::new(VecDeque::from(wanted)));
    let mut started = 0;
    for _ in 0..workers {
        let (queue, store, weak, st) = (queue.clone(), store.clone(), app.as_weak(), state.clone());
        started += usize::from(spawn("store-pictures", move || loop {
            let Some((plugin, here)) = queue.locked().pop_front() else {
                return;
            };
            let path = store.picture(&plugin);
            let st = st.clone();
            ui(&weak, move |app| {
                with_page(|p| p.loading.remove(&plugin.id));
                let Some(path) = path else { return };
                match Image::load_from_path(&path) {
                    Ok(image) => {
                        let face = plugin.media.picture.as_ref().is_some_and(|m| m.block_face);
                        with_page(|p| {
                            p.faces.insert(plugin.uri.clone(), (image.clone(), face));
                            p.pictures.insert(plugin.id.clone(), image);
                        });
                        picture_arrived(app, &st, here);
                    }
                    Err(e) => warn!(path = %path.display(), error = %e, "Store picture unreadable"),
                }
            });
        }));
    }
    if started == 0 {
        // Asked again the next time the pictures are loaded
        let ids: Vec<String> = queue.locked().drain(..).map(|(p, _)| p.id).collect();
        with_page(|p| {
            for id in &ids {
                p.loading.remove(id);
            }
        });
    }
}

/// Install (or update) entry `id`, on a worker thread
fn install(app: &App, state: &Arc<AppState>, id: String) {
    let Some((store, index)) = with_page(|p| {
        if p.jobs.contains_key(&id) {
            return None;
        }
        let index = p.index.clone()?;
        p.jobs.insert(id.clone(), Job::Installing(0.0));
        p.notes.remove(&id);
        Some((p.store.clone(), index))
    })
    .flatten() else {
        return;
    };
    redraw(app, state);
    let (st, job_id) = (state.clone(), id.clone());
    let work = move |weak: &Weak<App>| {
        let mut steps = Steps::default();
        let result = store.install(&index, &id, |received, total| {
            // Downloading is most of the work; unpacking takes the rest
            if let Some(percent) = steps.next(received, total, 95) {
                let (id, st) = (id.clone(), st.clone());
                ui(weak, move |app| {
                    with_page(|p| p.jobs.insert(id, Job::Installing(percent as f32 / 100.0)));
                    redraw(app, &st);
                });
            }
        });
        if result.is_ok() {
            st.lv2_host.rescan();
        }
        result
    };
    let st = state.clone();
    job(app, "store-install", work, move |app, result| {
        let result = result.unwrap_or_else(|| Err(anyhow::anyhow!("cannot start the download")));
        finish(app, &st, job_id, result, "installed");
    });
}

/// Remove the bundle of entry `id`, on a worker thread
fn remove(app: &App, state: &Arc<AppState>, id: String) {
    let Some((store, index)) = with_page(|p| {
        if p.jobs.contains_key(&id) {
            return None;
        }
        let index = p.index.clone()?;
        p.jobs.insert(id.clone(), Job::Removing);
        p.notes.remove(&id);
        Some((p.store.clone(), index))
    })
    .flatten() else {
        return;
    };
    redraw(app, state);
    let (st, job_id) = (state.clone(), id.clone());
    let work = move |_: &Weak<App>| {
        let result = store.remove(&index, &id);
        if result.is_ok() {
            // Blocks already in the chain keep running until it is rebuilt;
            // a preset that uses the plugin keeps its settings for it
            st.lv2_host.rescan();
        }
        result
    };
    let st = state.clone();
    job(app, "store-remove", work, move |app, result| {
        let result = result.unwrap_or_else(|| Err(anyhow::anyhow!("cannot start the removal")));
        finish(app, &st, job_id, result, "removed");
    });
}

/// Back on the UI thread after an install or a removal
fn finish(
    app: &App,
    state: &Arc<AppState>,
    id: String,
    result: anyhow::Result<()>,
    done: &'static str,
) {
    let name = with_page(|p| {
        p.jobs.remove(&id);
        p.installed = p.store.installed();
        let name = p
            .index
            .as_ref()
            .and_then(|i| i.find(&id))
            .map(|(_, e)| e.name.clone())
            .unwrap_or_else(|| id.clone());
        if let Err(e) = &result {
            warn!(id = %id, action = done, error = format_args!("{e:#}"), "Store job failed");
            p.notes.insert(id.clone(), format!("{e}"));
        }
        name
    })
    .unwrap_or_default();
    crate::browser_ui::set_plugins(app, state);
    redraw(app, state);
    let message = match &result {
        Ok(()) => format!("{name} {done}"),
        Err(e) => format!("{name}: {e}"),
    };
    crate::show_status(app, message.into());
}
