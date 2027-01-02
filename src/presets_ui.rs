//! Presets and setlists: their lists, loading them, and the scene settings

use super::*;

pub(crate) fn setup(app: &App, state: &Arc<AppState>) {
    // === Presets ===
    on!(app, state, on_save_preset, |app, state, name| {
        let name = name.trim();
        let name = if name.is_empty() { "Untitled" } else { name };
        if report(&app, state.save_preset(name.to_string())).is_some() {
            show_status(&app, format!("Preset \"{}\" saved", name).into());
            refresh_presets(&app, state);
        }
    });
    on!(app, state, on_update_preset, |app, state| {
        if report(&app, state.update_preset()).is_some() {
            show_status(
                &app,
                format!("Preset \"{}\" saved", state.current_preset_name()).into(),
            );
            refresh_presets(&app, state);
        }
    });
    on!(app, state, on_load_preset, |app, state, preset_id| {
        load_preset(&app, state, &preset_id);
    });
    on!(app, state, on_new_chain, |app, state| {
        if report(&app, state.new_chain()).is_some() {
            app.set_selected_instance_id(-1);
            refresh_chain(&app, state);
            refresh_presets(&app, state);
            tell_dropped_edits(&app, state);
        }
    });
    on!(app, state, on_delete_preset, |app, state, preset_id| {
        report(&app, state.delete_preset(&preset_id));
        refresh_presets(&app, state);
        refresh_setlists(&app, state);
    });

    // === Scenes ===
    on!(app, state, on_create_scene, |app, state, name| {
        let name = name.trim();
        let name = if name.is_empty() { "Untitled" } else { name };
        if let Some(scene_id) = report(&app, state.create_setlist(name.to_string())) {
            report(&app, state.load_setlist(&scene_id));
        }
        refresh_setlists(&app, state);
    });
    on!(app, state, on_load_scene, |app, state, scene_id| {
        report(&app, state.load_setlist(&scene_id));
        refresh_setlists(&app, state);
    });
    on!(app, state, on_delete_scene, |app, state, scene_id| {
        report(&app, state.delete_setlist(&scene_id));
        refresh_setlists(&app, state);
    });
    on!(
        app,
        state,
        on_scene_slot_assign,
        |app, state, slot, preset_id| {
            report(
                &app,
                state.set_current_setlist_slot(slot as usize, Some(preset_id.to_string())),
            );
            refresh_setlists(&app, state);
        }
    );
    on!(app, state, on_scene_slot_clear, |app, state, slot| {
        report(&app, state.set_current_setlist_slot(slot as usize, None));
        refresh_setlists(&app, state);
    });
    on!(app, state, on_footswitch_pressed, |app, state, slot| {
        setlist_slot(&app, state, slot as usize);
    });
    on!(app, state, on_tap_switch_changed, |app, state, on| {
        state.set_tap_switch(on);
        live_ui::refresh(&app, state);
    });
    on!(app, state, on_bottom_row_first_changed, |app, state, on| {
        state.set_bottom_row_first(on);
        live_ui::refresh(&app, state);
    });
    app.set_scene_edits_discard(state.live_settings().scene_edits == SceneEdits::Discard);
    on!(app, state, on_scene_edits_changed, |app, state, discard| {
        state.set_scene_edits(if discard {
            SceneEdits::Discard
        } else {
            SceneEdits::Keep
        });
        app.set_scene_edits_discard(discard);
    });
    app.set_spillover(state.live_settings().spillover);
    on!(app, state, on_spillover_changed, |app, state, on| {
        state.set_spillover(on);
        app.set_spillover(on);
    });
}

pub(crate) fn refresh_presets(app: &App, state: &AppState) {
    let presets: Vec<PresetInfo> = views::preset_views(state)
        .into_iter()
        .map(|p| PresetInfo {
            id: p.id.into(),
            name: p.name.into(),
            description: p.description.into(),
            plugin_count: p.plugin_count as i32,
            modified_date: p.modified.into(),
        })
        .collect();
    app.set_presets(model(presets));
    app.set_current_preset_name(state.current_preset_name().into());
    app.set_current_preset_id(state.current_preset_id().unwrap_or_default().into());
}

pub(crate) fn refresh_setlists(app: &App, state: &AppState) {
    let scenes: Vec<SceneInfo> = views::setlist_views(state)
        .into_iter()
        .map(|s| SceneInfo {
            id: s.id.into(),
            name: s.name.into(),
            description: s.description.into(),
            preset_count: s.preset_count as i32,
        })
        .collect();
    let slots: Vec<SceneSlotInfo> = views::setlist_slot_views(state)
        .into_iter()
        .map(|s| SceneSlotInfo {
            slot_number: s.slot as i32,
            preset_id: s.preset_id.into(),
            preset_name: s.preset_name.into(),
            is_empty: s.is_empty,
            active: s.active,
        })
        .collect();
    let current = state
        .current_setlist_id()
        .and_then(|id| {
            state
                .setlist_refs()
                .into_iter()
                .find(|(scene, _)| *scene == id)
        })
        .map(|(_, name)| name)
        .unwrap_or_else(|| "No setlist".to_string());
    app.set_scenes(model(scenes));
    app.set_scene_slots(model(slots));
    app.set_current_scene_name(current.into());
    live_ui::refresh(app, state);
}

/// Load a preset of the preset list
pub(crate) fn load_preset(app: &App, state: &AppState, preset_id: &str) {
    if report(app, state.load_preset(preset_id)).is_some() {
        app.set_selected_instance_id(-1);
        refresh_chain(app, state);
        refresh_presets(app, state);
        tell_dropped_edits(app, state);
    }
}

/// After a preset switch: the edits it dropped, if any, with a way back.
/// Never a question: a switch from a footswitch, MIDI or the setlist
/// happens at once, as on a floor unit.
fn tell_dropped_edits(app: &App, state: &AppState) {
    let Some(name) = state.dropped_edits() else {
        return;
    };
    let message = if name.is_empty() {
        "Unsaved chain discarded".to_string()
    } else {
        format!("Edits to \"{name}\" discarded")
    };
    show_status_action(app, message.into(), StatusAction::UndoSwitch);
}

/// Load the preset of slot `slot` of the current setlist
pub(crate) fn setlist_slot(app: &App, state: &AppState, slot: usize) {
    if state.current_setlist_id().is_none() {
        show_status(app, "No setlist loaded".into());
        return;
    }
    match report(app, state.switch_to_setlist_slot(slot)) {
        Some(true) => {
            app.set_selected_instance_id(-1);
            refresh_chain(app, state);
            refresh_presets(app, state);
            refresh_setlists(app, state);
            tell_dropped_edits(app, state);
        }
        Some(false) => show_status(app, format!("Slot {} is empty", slot + 1).into()),
        None => {}
    }
}
