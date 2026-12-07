//! Model, IR and other files a block loads: packs, choices and slots

use super::*;

/// The folder holding a tone's folder, for the folder view of the lists
fn pack_location(pack: &ModelPack) -> &str {
    let dir = pack
        .files
        .first()
        .and_then(|f| f.rsplit_once('/'))
        .map_or("", |(dir, _)| dir);
    dir.rsplit_once('/').map_or("", |(location, _)| location)
}

/// Picture saved with a downloaded tone (none without TONE3000)
pub(super) fn pack_picture(pack: Option<&ModelPack>) -> slint::Image {
    #[cfg(feature = "tone3000")]
    if let Some(path) = pack.and_then(|p| p.picture.as_deref()) {
        return tone3000_ui::local_picture(path);
    }
    let _ = pack;
    slint::Image::default()
}

/// A choice of the model chooser: `file` of a tone
pub(super) fn pack_choice(
    pack: &ModelPack,
    file: &str,
    title: SharedString,
    subtitle: SharedString,
    current: bool,
) -> ModelChoice {
    ModelChoice {
        title,
        subtitle,
        image: pack_picture(Some(pack)),
        t3k: pack.tone3000,
        current,
        file: file.into(),
        location: pack_location(pack).into(),
        folder: false,
    }
}

/// Show the choices of the model chooser
pub(super) fn show_model_choices(app: &App, state: &AppState, choices: Vec<ModelChoice>) {
    app.set_available_packs_pictures(choices.iter().any(|p| p.t3k));
    app.set_available_packs(model(choices));
    app.set_models_dir(state.models_dir().display().to_string().into());
}

/// The file parameters of an LV2 block, with the file each one loads
pub(super) fn file_slots(
    state: &AppState,
    chain: &EffectChainState,
    instance_id: usize,
) -> Vec<FileSlot> {
    let Some(ChainNode::Plugin { uri, .. }) = chain.find(instance_id) else {
        return Vec::new();
    };
    let Some(info) = state.lv2_host.scanner().find_by_uri(uri).cloned() else {
        return Vec::new();
    };
    let files = chain.param_files.get(&instance_id);
    info.file_params
        .iter()
        .map(|param| {
            let file = files
                .and_then(|f| f.get(&param.uri))
                .cloned()
                .unwrap_or_default();
            FileSlot {
                param: param.uri.as_str().into(),
                label: param.label.as_str().into(),
                name: ModelPack::preset_name(&file).into(),
                // The tone (folder) of the file
                folder: state
                    .model_pack(uri, &file)
                    .filter(|_| file.contains('/'))
                    .map(|p| p.title)
                    .unwrap_or_default()
                    .into(),
                types: match param.extensions.as_slice() {
                    [] => "the".to_string(),
                    exts => exts
                        .iter()
                        .map(|e| format!(".{e}"))
                        .collect::<Vec<_>>()
                        .join(" "),
                }
                .into(),
                file: file.into(),
            }
        })
        .collect()
}

/// The model chooser: the files a block can load, and its lists
pub(super) fn setup(app: &App, state: &Arc<AppState>) {
    on!(app, state, on_refresh_models, |app, state| {
        let uri = id(app.get_selected_instance_id()).and_then(|i| state.plugin_uri(i));
        let current = app.get_selected_file();
        let packs = uri
            .map(|uri| state.list_packs(&uri))
            .unwrap_or_default()
            .into_iter()
            .map(|pack| {
                let presets = match pack.files.len() {
                    1 => "1 preset".to_string(),
                    n => format!("{n} presets"),
                };
                let subtitle = match &pack.creator {
                    Some(creator) => format!("by @{creator} · {presets}"),
                    None => presets,
                };
                let current = pack.files.iter().any(|f| *f == current.as_str());
                // A tone loads its first preset; the others are in the editor
                let file = pack.files.first().map_or("", String::as_str);
                pack_choice(
                    &pack,
                    file,
                    pack.title.as_str().into(),
                    subtitle.into(),
                    current,
                )
            })
            .collect();
        show_model_choices(&app, state, packs);
    });
    on!(app, state, on_refresh_slot_files, |app, state, param| {
        let Some(instance_id) = id(app.get_selected_instance_id()) else {
            return;
        };
        let chain = state.chain();
        let Some(ChainNode::Plugin { uri, .. }) = chain.find(instance_id) else {
            return;
        };
        let current = chain
            .param_files
            .get(&instance_id)
            .and_then(|f| f.get(param.as_str()))
            .cloned()
            .unwrap_or_default();
        // One choice per file: a slot loads a file, not a tone
        let choices = state
            .list_param_packs(uri, &param)
            .into_iter()
            .flat_map(|pack| {
                pack.files
                    .iter()
                    .zip(pack.preset_labels())
                    .map(|(file, label)| {
                        let subtitle = pack.title.as_str().into();
                        pack_choice(&pack, file, label.into(), subtitle, *file == current)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        show_model_choices(&app, state, choices);
    });
    on!(
        app,
        state,
        on_set_param_file,
        |app, state, instance_id, param, file| {
            let Some(target) = id(instance_id) else {
                return;
            };
            let file = (!file.is_empty()).then(|| file.to_string());
            if report(&app, state.set_param_file(target, &param, file)).is_some() {
                refresh_chain(&app, state);
            }
        }
    );
    on!(app, state, on_set_model, |app, state, instance_id, file| {
        let Some(target) = id(instance_id) else {
            return;
        };
        let file = (!file.is_empty()).then(|| file.to_string());
        if report(&app, state.set_plugin_file(target, file)).is_some() {
            refresh_chain(&app, state);
            warn_if_loaded(&app);
        }
    });
    choice_search(app);
}

/// Folders and search of the choice lists
fn choice_search(app: &App) {
    // Folders of the model lists (pedalboard::ui::folders)
    let locations = |choices: &ModelRc<ModelChoice>| -> Vec<SharedString> {
        choices.iter().map(|c| c.location).collect()
    };
    app.global::<ChoiceSearch>()
        .on_browse(move |choices, folder| {
            let all: Vec<ModelChoice> = choices.iter().collect();
            let level = folders::level(&locations(&choices), &folder);
            let entries = level.folders.into_iter().map(|(name, count)| ModelChoice {
                file: folders::join(&folder, &name).into(),
                title: name.into(),
                subtitle: match count {
                    1 => "1 item".into(),
                    n => format!("{n} items").into(),
                },
                folder: true,
                ..Default::default()
            });
            model(
                entries
                    .chain(level.items.into_iter().map(|i| all[i].clone()))
                    .collect(),
            )
        });
    app.global::<ChoiceSearch>()
        .on_enter(move |choices, folder| folders::enter(&locations(&choices), &folder).into());
    app.global::<ChoiceSearch>()
        .on_up(move |choices, folder| folders::up(&locations(&choices), &folder).into());
    // Where a list opens: at its current choice
    app.global::<ChoiceSearch>().on_start(move |choices| {
        let locations = locations(&choices);
        let start = choices
            .iter()
            .find(|c| c.current)
            .map(|c| c.location)
            .unwrap_or_default();
        folders::enter(&locations, &start).into()
    });
    app.global::<ChoiceSearch>().on_filter(|choices, query| {
        model(
            choices
                .iter()
                .filter(|c| {
                    search::matches(
                        &search::fold(&format!("{} {}", c.title, c.subtitle)),
                        &query,
                    )
                })
                .collect(),
        )
    });
}
