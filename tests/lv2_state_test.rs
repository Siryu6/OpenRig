//! A real LV2 plugin keeping a setting in its state (the LV2 state
//! extension), as TooB ML keeps its model or the x42 plugins their
//! settings. Its output is a value only the state carries: Level over 5
//! sets it to Level × 10, lower levels leave it. On save it also writes the
//! value to a file of its own (`state:makePath`) and keeps its path
//! (`state:mapPath`); on restore it reads the value back from that file.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // Tests: failing is their job
#![cfg(feature = "lv2")]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use pedalboard::audio::{ChainNode, ChainSwitcher};
use pedalboard::plugins::chain::no_io;
use pedalboard::plugins::lv2_host::host_with_data;
use pedalboard::plugins::{ChainCommand, ChainSpec, EffectChain};
use pedalboard::state::app_state::AppState;

mod support;

const URI: &str = "urn:pedalboard:test:state";

const SOURCE: &str = r#"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <lv2/core/lv2.h>
#include <lv2/atom/atom.h>
#include <lv2/state/state.h>
#include <lv2/urid/urid.h>

#define NS "urn:pedalboard:test:state#"

typedef struct {
    const float* level; const float* in; float* out;
    float value;
    LV2_URID atom_float, atom_path, key_value, key_file;
} State;

static LV2_Handle instantiate(const LV2_Descriptor* d, double rate, const char* path,
                              const LV2_Feature* const* features) {
    LV2_URID_Map* map = NULL;
    for (int i = 0; features[i]; i++)
        if (!strcmp(features[i]->URI, LV2_URID__map)) map = features[i]->data;
    if (!map) return NULL;
    State* s = calloc(1, sizeof(State));
    s->atom_float = map->map(map->handle, LV2_ATOM__Float);
    s->atom_path = map->map(map->handle, LV2_ATOM__Path);
    s->key_value = map->map(map->handle, NS "value");
    s->key_file = map->map(map->handle, NS "file");
    return s;
}
static void connect_port(LV2_Handle h, uint32_t port, void* data) {
    State* s = (State*)h;
    switch (port) {
        case 0: s->level = data; break;
        case 1: s->in = data; break;
        case 2: s->out = data; break;
    }
}
static void run(LV2_Handle h, uint32_t n) {
    State* s = (State*)h;
    if (*s->level > 5.0f) s->value = *s->level * 10.0f;
    for (uint32_t i = 0; i < n; i++) s->out[i] = s->value;
}
static const void* feature(const LV2_Feature* const* features, const char* uri) {
    for (int i = 0; features && features[i]; i++)
        if (!strcmp(features[i]->URI, uri)) return features[i]->data;
    return NULL;
}
static LV2_State_Status save(LV2_Handle h, LV2_State_Store_Function store,
                             LV2_State_Handle handle, uint32_t flags,
                             const LV2_Feature* const* features) {
    State* s = (State*)h;
    const LV2_State_Map_Path* map_path = feature(features, LV2_STATE__mapPath);
    const LV2_State_Make_Path* make_path = feature(features, LV2_STATE__makePath);
    const LV2_State_Free_Path* free_path = feature(features, LV2_STATE__freePath);
    if (!map_path || !make_path || !free_path) return LV2_STATE_ERR_NO_FEATURE;
    store(handle, s->key_value, &s->value, sizeof(float), s->atom_float,
          LV2_STATE_IS_POD | LV2_STATE_IS_PORTABLE);
    char* file = make_path->path(make_path->handle, "tables/value.txt");
    if (!file) return LV2_STATE_ERR_UNKNOWN;
    FILE* f = fopen(file, "w");
    if (!f) { free_path->free_path(free_path->handle, file); return LV2_STATE_ERR_UNKNOWN; }
    fprintf(f, "%g", s->value);
    fclose(f);
    char* abstract = map_path->abstract_path(map_path->handle, file);
    free_path->free_path(free_path->handle, file);
    if (!abstract) return LV2_STATE_ERR_UNKNOWN;
    store(handle, s->key_file, abstract, strlen(abstract) + 1, s->atom_path,
          LV2_STATE_IS_POD);
    free_path->free_path(free_path->handle, abstract);
    return LV2_STATE_SUCCESS;
}
static LV2_State_Status restore(LV2_Handle h, LV2_State_Retrieve_Function retrieve,
                                LV2_State_Handle handle, uint32_t flags,
                                const LV2_Feature* const* features) {
    State* s = (State*)h;
    const LV2_State_Map_Path* map_path = feature(features, LV2_STATE__mapPath);
    const LV2_State_Free_Path* free_path = feature(features, LV2_STATE__freePath);
    size_t size; uint32_t type, vflags;
    const void* value = retrieve(handle, s->key_value, &size, &type, &vflags);
    if (value && type == s->atom_float && size == sizeof(float)) s->value = *(const float*)value;
    const char* abstract = retrieve(handle, s->key_file, &size, &type, &vflags);
    if (abstract && type == s->atom_path && map_path && free_path) {
        char* path = map_path->absolute_path(map_path->handle, abstract);
        FILE* f = path ? fopen(path, "r") : NULL;
        float from_file;
        /* The file wins: it proves the path travelled */
        if (f && fscanf(f, "%f", &from_file) == 1) s->value = from_file + 1.0f;
        if (f) fclose(f);
        if (path) free_path->free_path(free_path->handle, path);
    }
    return LV2_STATE_SUCCESS;
}
static const void* extension_data(const char* uri) {
    static const LV2_State_Interface state = { save, restore };
    return strcmp(uri, LV2_STATE__interface) ? NULL : &state;
}
static void cleanup(LV2_Handle h) { free(h); }

static const LV2_Descriptor descriptor = {
    "urn:pedalboard:test:state", instantiate, connect_port, NULL, run, NULL, cleanup,
    extension_data
};
LV2_SYMBOL_EXPORT const LV2_Descriptor* lv2_descriptor(uint32_t index) {
    return index == 0 ? &descriptor : NULL;
}
"#;

const MANIFEST: &str = r#"
@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
<urn:pedalboard:test:state> a lv2:Plugin ;
    lv2:binary <state.so> ;
    rdfs:seeAlso <state.ttl> .
"#;

const TTL: &str = r#"
@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
@prefix state: <http://lv2plug.in/ns/ext/state#> .
@prefix urid: <http://lv2plug.in/ns/ext/urid#> .
<urn:pedalboard:test:state> a lv2:Plugin, lv2:UtilityPlugin ;
    doap:name "Test State" ;
    lv2:requiredFeature urid:map ;
    lv2:optionalFeature state:mapPath, state:makePath, state:freePath ;
    lv2:extensionData state:interface ;
    lv2:port [
        a lv2:InputPort, lv2:ControlPort ; lv2:index 0 ; lv2:symbol "level" ; lv2:name "Level" ;
        lv2:default 3.0 ; lv2:minimum 0.0 ; lv2:maximum 10.0
    ] , [
        a lv2:InputPort, lv2:AudioPort ; lv2:index 1 ; lv2:symbol "in" ; lv2:name "In"
    ] , [
        a lv2:OutputPort, lv2:AudioPort ; lv2:index 2 ; lv2:symbol "out" ; lv2:name "Out"
    ] .
"#;

fn output(chain: &mut EffectChain) -> f32 {
    let (mut left, mut right) = (vec![0.0f32; 64], vec![0.0f32; 64]);
    chain.process(&mut left, &mut right);
    left[63]
}

fn spec(generation: u64, states: HashMap<usize, String>) -> ChainSpec {
    ChainSpec {
        generation,
        nodes: vec![ChainNode::Plugin {
            instance_id: 5,
            uri: URI.to_string(),
            enabled: true,
            num_inputs: 1,
            num_outputs: 1,
        }],
        states,
        ..Default::default()
    }
}

/// A fresh data directory
fn data_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pb-lv2-state-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn plugin_state_is_saved_and_restored_with_its_files() {
    let Some(root) = support::build_bundle("state", SOURCE, MANIFEST, TTL) else {
        eprintln!("skipped: cannot compile the test plugin (no C compiler or LV2 headers)");
        return;
    };
    let data = data_dir();
    let host = host_with_data(&support::lv2_path(&root), &data);
    assert!(
        host.scanner().find_by_uri(URI).is_some(),
        "test plugin discovered"
    );

    let (mut chain, errors) = EffectChain::build(&spec(1, HashMap::new()), &host, 48000.0, 128);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(output(&mut chain), 0.0);
    // Level over 5: the plugin keeps 70 in its state
    assert!(chain.apply(&ChainCommand::SetParameter {
        instance_id: 5,
        index: 0,
        value: 7.0
    }));
    assert_eq!(output(&mut chain), 70.0);

    // Saved while the chain runs, with the file made by the plugin kept in
    // the data directory under a virtual, portable path
    let saved = host.save_states(1);
    let state = saved.get(&5).expect("state saved");
    assert_eq!(state.uri, URI);
    let turtle = state.state.clone().expect("the plugin keeps something");
    assert!(
        turtle.contains("file:///openrig-data/lv2-state/files/"),
        "{turtle}"
    );
    assert!(!turtle.contains(&data.display().to_string()), "{turtle}");
    let kept: Vec<_> = walk(&data.join("lv2-state/files"));
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), "70");

    // States of older generations are not taken
    assert!(host.save_states(2).is_empty());
    drop(chain);
    // Nor states of instances no longer running, whose scratch folder is
    // gone with them
    assert!(host.save_states(0).is_empty());
    assert!(walk(&data.join("lv2-state/scratch")).is_empty());

    // A new chain at the default level gets the value back from the file
    let states = HashMap::from([(5, turtle.clone())]);
    let (mut chain, errors) = EffectChain::build(&spec(2, states), &host, 48000.0, 128);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(output(&mut chain), 71.0);
    drop(chain);

    // A state of another plugin is refused, the block still runs
    let other = turtle.replace(URI, "urn:pedalboard:test:other");
    let states = HashMap::from([(5, other)]);
    let (mut chain, errors) = EffectChain::build(&spec(3, states), &host, 48000.0, 128);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(output(&mut chain), 0.0);
    drop(chain);

    // Broken Turtle: same
    let states = HashMap::from([(5, "not turtle <".to_string())]);
    let (mut chain, errors) = EffectChain::build(&spec(4, states), &host, 48000.0, 128);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(output(&mut chain), 0.0);
    drop(chain);

    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(data);
}

/// Run the switcher until its output is `want` (the chain sent built and
/// crossfaded in)
fn settle(switcher: &mut ChainSwitcher, want: f32) {
    let start = std::time::Instant::now();
    let mut last = f32::NAN;
    while start.elapsed() < std::time::Duration::from_secs(10) {
        let (mut left, mut right) = (vec![0.0f32; 128], vec![0.0f32; 128]);
        let crossfading = no_io(|io| switcher.process_io(&mut left, &mut right, io));
        last = left[127];
        if last == want && !crossfading {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("output {last}, not {want}");
}

#[test]
fn block_settings_bring_the_state_back() {
    let Some(root) = support::build_bundle("state", SOURCE, MANIFEST, TTL) else {
        eprintln!("skipped: cannot compile the test plugin (no C compiler or LV2 headers)");
        return;
    };
    let data = data_dir();
    let host = Arc::new(host_with_data(&support::lv2_path(&root), &data));
    let state = AppState::with_host(host.clone(), data.clone()).unwrap();
    let (mut switcher, control) = ChainSwitcher::new(host, 48000.0, 128, 5.0).unwrap();
    state.set_audio_control(control);

    // Level 7 puts 70 in the plugin's state; back at 3 it keeps it
    let first = state.add_plugin(URI).unwrap();
    settle(&mut switcher, 0.0);
    state.set_parameter(first, 0, 7.0).unwrap();
    settle(&mut switcher, 70.0);
    state.set_parameter(first, 0, 3.0).unwrap();
    settle(&mut switcher, 70.0);
    state.save_block_setting(first, "Seventy").unwrap();
    let saved = state.block_settings(first);
    assert_eq!(saved[0].name, "Seventy");
    let text = std::fs::read_to_string(
        data.join("block-presets")
            .join(pedalboard::presets::block::file_name(URI)),
    )
    .unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    let turtle = json["presets"][0]["state"].as_str().unwrap().to_string();
    assert!(
        turtle.contains("file:///openrig-data/lv2-state/files/"),
        "{turtle}"
    );

    // A new block of the plugin starts empty, then gets the setting
    state.remove_node(first).unwrap();
    let other = state.add_plugin(URI).unwrap();
    settle(&mut switcher, 0.0);
    state.apply_block_setting(other, 0).unwrap();
    // Saved before the new instance runs, the preset has the setting's
    // state, not the one of the instance it replaces
    let id = state.save_preset("Before".into()).unwrap();
    let preset = std::fs::read_to_string(data.join("presets").join(format!("{id}.json"))).unwrap();
    let preset: serde_json::Value = serde_json::from_str(&preset).unwrap();
    assert_eq!(
        preset["chain"]["states"][other.to_string()],
        turtle.as_str()
    );
    // The plugin read its value back from the file the state names
    settle(&mut switcher, 71.0);
    // From now on the new instance's state is the one taken
    let id = state.save_preset("After".into()).unwrap();
    let preset = std::fs::read_to_string(data.join("presets").join(format!("{id}.json"))).unwrap();
    let preset: serde_json::Value = serde_json::from_str(&preset).unwrap();
    let now = preset["chain"]["states"][other.to_string()]
        .as_str()
        .unwrap();
    // 71 now, kept in a file of its own
    assert_ne!(now, turtle);
    assert!(
        now.contains("file:///openrig-data/lv2-state/files/"),
        "{now}"
    );

    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(data);
}

/// Files under `dir`, recursively; empty when it does not exist
fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files
}
