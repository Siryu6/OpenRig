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
