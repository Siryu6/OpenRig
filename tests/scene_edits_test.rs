#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // Tests: failing is their job
//! Scene edits, Keep or Discard: what leaving a scene does with stomps and
//! tweaks, what saving stores, what a restart keeps, and how unsaved edits
//! are told (the Save button, the dot by the scene name).

use std::path::PathBuf;
use std::sync::Arc;

use pedalboard::plugins::Lv2Host;
use pedalboard::state::{AppState, EditStatus, SceneEdits};

const OD: &str = "urn:pedalboard:demo:overdrive";
const DELAY: &str = "urn:pedalboard:demo:delay";

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn state() -> (AppState, Dir) {
    let dir = std::env::temp_dir().join(format!("pedalboard-scene-edits-{}", uuid::Uuid::new_v4()));
    let state = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
    (state, Dir(dir))
}

fn reopen(dir: &Dir) -> AppState {
    let state = AppState::with_host(Arc::new(Lv2Host::demo()), dir.0.clone()).unwrap();
    assert!(state.restore_session().unwrap());
    state
}

const CLEAN: EditStatus = EditStatus {
    preset_modified: false,
    scene_edited: false,
};
const EDITED: EditStatus = EditStatus {
    preset_modified: true,
    scene_edited: true,
};

/// A preset with two blocks and two scenes: scene 2 turns the delay on.
/// Plays scene 1.
fn two_scenes(state: &AppState) -> (usize, usize, String) {
    let od = state.add_plugin(OD).unwrap();
    let delay = state.add_plugin(DELAY).unwrap();
    state.toggle_bypass(delay).unwrap();
    state.select_scene(1).unwrap();
    state.toggle_bypass(delay).unwrap();
    state.select_scene(0).unwrap();
    let id = state.save_preset("Song".into()).unwrap();
    (od, delay, id)
}

fn enabled(state: &AppState, id: usize) -> bool {
    state.chain().is_enabled(id).unwrap()
}

#[test]
fn keep_stores_stomps_in_the_scene_left() {
    let (state, _dir) = state();
    let (od, _, _) = two_scenes(&state);
    assert_eq!(state.edit_status(), CLEAN);
    state.toggle_bypass(od).unwrap();
    assert_eq!(state.edit_status(), EDITED);
    state.select_scene(1).unwrap();
    state.select_scene(0).unwrap();
    // Kept, and still not saved
    assert!(!enabled(&state, od));
    assert_eq!(state.edit_status(), EDITED);
}

#[test]
fn discard_brings_every_scene_back_as_saved() {
    let (state, _dir) = state();
    let (od, delay, _) = two_scenes(&state);
    state.set_scene_edits(SceneEdits::Discard);

    // A stomp on scene 1 (from a footswitch, MIDI or the screen alike)
    state.set_block_enabled(od, false).unwrap();
    assert_eq!(state.edit_status(), EDITED);
    state.select_scene(1).unwrap();
    assert!(enabled(&state, od) && enabled(&state, delay));
    assert_eq!(state.edit_status(), CLEAN);
    state.select_scene(0).unwrap();
    assert!(enabled(&state, od) && !enabled(&state, delay));
    assert_eq!(state.edit_status(), CLEAN);

    // A tweak dropped by recalling the scene played
    state.set_parameter(od, 0, 0.9).unwrap();
    assert!(state.edit_status().scene_edited);
    state.select_scene(0).unwrap();
    assert_eq!(state.chain().parameters(od)[0], 0.5);
    assert_eq!(state.edit_status(), CLEAN);
}

#[test]
fn saving_stores_the_scene_as_heard() {
    let (state, dir) = state();
    let (od, _, id) = two_scenes(&state);
    state.set_scene_edits(SceneEdits::Discard);
    state.select_scene(1).unwrap();
    state.set_parameter(od, 0, 0.9).unwrap();
    assert_eq!(state.update_preset().unwrap(), id);
    assert_eq!(state.edit_status(), CLEAN);

    // Kept when leaving and coming back, and in the preset file
    state.select_scene(0).unwrap();
    assert_eq!(state.chain().parameters(od)[0], 0.5);
    state.select_scene(1).unwrap();
    assert_eq!(state.chain().parameters(od)[0], 0.9);
    let other = AppState::with_host(Arc::new(Lv2Host::demo()), dir.0.clone()).unwrap();
    other.load_preset(&id).unwrap();
    other.select_scene(1).unwrap();
    assert_eq!(other.chain().parameters(od)[0], 0.9);
}

#[test]
fn an_empty_scene_starts_as_what_is_heard() {
    let (state, _dir) = state();
    let (od, _, _) = two_scenes(&state);
    state.set_scene_edits(SceneEdits::Discard);
    state.toggle_bypass(od).unwrap();
    state.select_scene(4).unwrap();
    assert!(!enabled(&state, od));
    // A new scene is not saved yet
    assert_eq!(state.edit_status(), EDITED);
    state.select_scene(0).unwrap();
    assert!(enabled(&state, od));
    state.select_scene(4).unwrap();
    assert!(!enabled(&state, od));
}

#[test]
fn going_to_discard_keeps_the_edits_made_so_far() {
    let (state, _dir) = state();
    let (od, _, _) = two_scenes(&state);
    state.toggle_bypass(od).unwrap();
    state.set_scene_edits(SceneEdits::Discard);
    state.select_scene(1).unwrap();
    state.select_scene(0).unwrap();
    assert!(!enabled(&state, od));
}

#[test]
fn a_restart_keeps_edits_as_edits() {
    let (state, dir) = state();
    let (od, _, _) = two_scenes(&state);
    state.set_scene_edits(SceneEdits::Discard);
    state.toggle_bypass(od).unwrap();
    state.save_session().unwrap();

    let state = reopen(&dir);
    assert_eq!(state.live_settings().scene_edits, SceneEdits::Discard);
    assert!(!enabled(&state, od));
    assert_eq!(state.edit_status(), EDITED);
    state.select_scene(1).unwrap();
    state.select_scene(0).unwrap();
    assert!(enabled(&state, od));
    assert_eq!(state.edit_status(), CLEAN);
}

#[test]
fn the_preset_is_modified_by_edits_not_by_playing() {
    let (state, _dir) = state();
    // No preset: everything is unsaved
    assert!(state.edit_status().preset_modified);
    let (od, _, id) = two_scenes(&state);
    state.select_scene(1).unwrap();
    assert_eq!(state.edit_status(), CLEAN);

    // A change outside the scenes: the preset only
    state.set_tempo(90.0);
    assert_eq!(
        state.edit_status(),
        EditStatus {
            preset_modified: true,
            scene_edited: false,
        }
    );
    state.set_tempo(120.0);
    assert_eq!(state.edit_status(), CLEAN);

    // Undoing a removal puts the preset back as saved
    state.remove_node(od).unwrap();
    assert!(state.edit_status().preset_modified);
    assert!(state.undo_remove().unwrap());
    assert_eq!(state.edit_status(), CLEAN);

    // Loading the preset again drops the edits
    state.add_plugin(DELAY).unwrap();
    assert!(state.edit_status().preset_modified);
    state.load_preset(&id).unwrap();
    assert_eq!(state.edit_status(), CLEAN);
}
