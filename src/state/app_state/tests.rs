use super::*;
use crate::plugins::scanner::PluginInfo;
use crate::presets::PluginConfig;
use crate::state::ChainPlace;
use std::collections::HashMap;

const OD: &str = "urn:pedalboard:demo:overdrive";
const DELAY: &str = "urn:pedalboard:demo:delay";

fn state() -> (AppState, PathBuf) {
    let dir = std::env::temp_dir().join(format!("pedalboard-test-{}", uuid::Uuid::new_v4()));
    let state = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
    (state, dir)
}

/// Empty the chain, keeping the stereo mode and the tempo
fn clear_chain(state: &AppState) {
    let _ = state.edit(|c| {
        let (stereo_mode, bpm) = (c.stereo_mode, c.bpm);
        *c = EffectChainState {
            stereo_mode,
            bpm,
            ..Default::default()
        };
        Ok(())
    });
}

#[test]
fn edits_nested_splits_by_id() {
    let mut chain = EffectChainState::new();
    let od = chain.add_plugin(OD, vec![0.5]);
    let split = chain.add_split(SplitType::Ab);
    let a = chain.add_to_split(split, true, DELAY, vec![]).unwrap();
    let b = chain.add_to_split(split, false, OD, vec![0.1]).unwrap();
    assert!(chain.add_to_split(od, true, DELAY, vec![]).is_err());

    let ids: Vec<usize> = chain
        .plugins()
        .into_iter()
        .map(ChainNode::instance_id)
        .collect();
    assert_eq!(ids, vec![od, a, b]);
    assert!(!chain.toggle_split_ab(split).unwrap());
    assert_eq!(chain.set_split_mix(split, 3.0).unwrap(), 1.0);

    chain.remove(split).unwrap();
    assert_eq!(chain.plugin_count(), 1);
    assert!(!chain.params.contains_key(&b));
}

#[test]
fn spillover_is_on_by_default_and_reaches_the_audio_engine() {
    // Sessions from before the setting keep spilling over
    let live: LiveSettings = serde_json::from_str("{}").unwrap();
    assert!(live.spillover);

    let (state, _dir) = state();
    let spillover = Arc::new(AtomicBool::new(false));
    state.set_audio_control(ChainControl {
        spec_tx: crossbeam_channel::unbounded().0,
        command_tx: crossbeam_channel::unbounded().0,
        midi_tx: crossbeam_channel::unbounded().0,
        error_rx: crossbeam_channel::unbounded().1,
        probe_tx: crossbeam_channel::unbounded().0,
        spillover: spillover.clone(),
    });
    assert!(spillover.load(Ordering::Relaxed));
    state.set_spillover(false);
    assert!(!spillover.load(Ordering::Relaxed));
    assert!(!state.live_settings().spillover);
}

#[test]
fn bottom_row_first_only_reorders_the_screen() {
    // Sessions from before the setting keep switch 1 on the top row
    let live: LiveSettings = serde_json::from_str("{}").unwrap();
    assert!(!live.bottom_row_first);
    let slots: Vec<usize> = (0..8).collect();
    assert_eq!(live.on_screen(slots.clone()), slots);

    let (state, _dir) = state();
    state.set_bottom_row_first(true);
    let live = state.live_settings();
    assert!(live.bottom_row_first);
    assert_eq!(live.on_screen(slots), vec![4, 5, 6, 7, 0, 1, 2, 3]);
    // A single row has nothing to swap
    assert_eq!(live.on_screen(vec![0, 1, 2]), vec![0, 1, 2]);
    assert!(live.on_screen(Vec::<usize>::new()).is_empty());
}

#[test]
fn audio_receives_specs_and_commands() {
    let (state, dir) = state();
    let (spec_tx, spec_rx) = crossbeam_channel::unbounded();
    let (command_tx, command_rx) = crossbeam_channel::unbounded();
    let (_error_tx, error_rx) = crossbeam_channel::unbounded();
    let (midi_tx, _midi_rx) = crossbeam_channel::unbounded();
    state.set_audio_control(ChainControl {
        spec_tx,
        command_tx,
        midi_tx,
        error_rx,
        probe_tx: crossbeam_channel::unbounded().0,
        spillover: Default::default(),
    });
    assert_eq!(spec_rx.try_recv().unwrap().generation, 1);

    let id = state.add_plugin(OD).unwrap();
    let spec = spec_rx.try_recv().unwrap();
    assert_eq!((spec.generation, spec.nodes.len()), (2, 1));
    assert_eq!(spec.params[&id].len(), 5);

    // Clamped to the port range
    assert_eq!(state.set_parameter(id, 0, 9.0).unwrap(), 1.0);
    assert!(state.toggle_bypass(id).unwrap());
    assert_eq!(
        command_rx.try_iter().collect::<Vec<_>>(),
        vec![
            (
                2,
                ChainCommand::SetParameter {
                    instance_id: id,
                    index: 0,
                    value: 1.0
                }
            ),
            (
                2,
                ChainCommand::SetEnabled {
                    instance_id: id,
                    enabled: false
                }
            ),
        ]
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn nodes_move_anywhere_in_the_tree() {
    let (state, _dir) = state();
    let uri = OD;
    let a = state.add_plugin(uri).unwrap();
    let b = state.add_plugin(uri).unwrap();
    let split = state.add_split(SplitType::Mix).unwrap();
    let c = state.add_plugin_to_split(split, true, uri).unwrap();
    let ids = |nodes: &[ChainNode]| nodes.iter().map(ChainNode::instance_id).collect::<Vec<_>>();
    let main = |index| ChainPlace {
        parent: None,
        index,
    };

    // Forward in the same chain: the index counts the node itself
    state.move_node_to(a, main(2)).unwrap();
    assert_eq!(ids(&state.chain().nodes), [b, a, split]);
    // Into the empty bottom branch, then back out
    state
        .move_node_to(
            b,
            ChainPlace {
                parent: Some((split, false)),
                index: 0,
            },
        )
        .unwrap();
    let chain = state.chain();
    assert_eq!(ids(&chain.nodes), [a, split]);
    assert_eq!(
        chain.place_of(b),
        Some(ChainPlace {
            parent: Some((split, false)),
            index: 0
        })
    );
    state.move_node_to(c, main(0)).unwrap();
    assert_eq!(ids(&state.chain().nodes), [c, a, split]);
    // A split never goes into itself
    assert!(state
        .move_node_to(
            split,
            ChainPlace {
                parent: Some((split, true)),
                index: 0
            }
        )
        .is_err());
    // Colours follow the block and go with it
    state.set_color(a, Some("red".into()));
    state.remove_node(a).unwrap();
    assert!(state.chain().colors.is_empty());
}

#[test]
fn blocks_are_added_after_the_selected_one() {
    let (state, _dir) = state();
    let a = state.add_plugin(OD).unwrap();
    let b = state.add_plugin(OD).unwrap();
    let ids = |nodes: &[ChainNode]| nodes.iter().map(ChainNode::instance_id).collect::<Vec<_>>();

    // Between two blocks of the main chain
    let c = state.insert_plugin(Some(a), DELAY).unwrap();
    assert_eq!(ids(&state.chain().nodes), [a, c, b]);
    // Nothing selected, or a block that is gone: at the end
    let d = state.insert_plugin(None, DELAY).unwrap();
    let e = state.insert_plugin(Some(9999), DELAY).unwrap();
    assert_eq!(ids(&state.chain().nodes), [a, c, b, d, e]);

    // A split goes after the selected block too, and a block after a
    // split goes after the whole split
    let split = state.insert_split(Some(a), SplitType::Mix).unwrap();
    let f = state.insert_plugin(Some(split), OD).unwrap();
    assert_eq!(ids(&state.chain().nodes), [a, split, f, c, b, d, e]);

    // Inside a branch: right after the selected block of the branch
    let top = state.add_plugin_to_split(split, true, OD).unwrap();
    let bottom = state.add_plugin_to_split(split, false, OD).unwrap();
    let g = state.insert_plugin(Some(top), DELAY).unwrap();
    let h = state.insert_plugin(Some(bottom), DELAY).unwrap();
    let chain = state.chain();
    assert_eq!(
        chain.place_of(g),
        Some(ChainPlace {
            parent: Some((split, true)),
            index: 1
        })
    );
    assert_eq!(
        chain.place_of(h),
        Some(ChainPlace {
            parent: Some((split, false)),
            index: 1
        })
    );
    // The new block has its own default values
    assert!(chain.params.contains_key(&g));
}

#[test]
fn a_refused_insert_leaves_nothing_behind() {
    let mut chain = EffectChainState::new();
    let a = chain.add_plugin(OD, vec![0.5]);
    let next = chain.next_instance_id;
    let far = ChainPlace {
        parent: None,
        index: 5,
    };
    assert!(chain.insert_plugin(far, OD, vec![0.1]).is_err());
    let inside_a_block = ChainPlace {
        parent: Some((a, true)),
        index: 0,
    };
    assert!(chain.insert_split(inside_a_block, SplitType::Ab).is_err());
    assert_eq!(chain.next_instance_id, next);
    assert_eq!(chain.params.len(), 1);
    assert_eq!(chain.nodes.len(), 1);
}

#[test]
fn irs_of_any_gear_load_in_every_ir_block() {
    use crate::plugins::scanner::{IR_SPACE_URI, IR_URI, NAM_URI};
    let (state, _dir) = state();
    let models = state.models_dir();
    // Shared rig "Texas Two-Amp Blues": TONE3000 files the spring tank
    // under "outboard"
    let spring = "Tone3000/Outboard/Fender Spring Reverb Tank [36034]";
    let cab = "Tone3000/Cabs/Deluxe Oxford [27465]";
    for (dir, title, gear) in [
        (spring, "Fender Spring Reverb Tank", "outboard"),
        (cab, "Deluxe Oxford", "cab"),
    ] {
        std::fs::create_dir_all(models.join(dir)).unwrap();
        std::fs::write(
            models.join(dir).join("tone.json"),
            format!(
                r#"{{"title":"{title}","gear":"{gear}","source":"Downloaded from TONE3000 (https://www.tone3000.com)"}}"#
            ),
        )
        .unwrap();
    }
    std::fs::write(models.join(spring).join("Dwell 05 [172680].wav"), "").unwrap();
    // Extension case does not matter
    std::fs::write(models.join(cab).join("LEAN.WAV"), "").unwrap();

    let titles =
        |uri| -> Vec<String> { state.list_packs(uri).into_iter().map(|p| p.title).collect() };
    assert_eq!(
        titles(IR_SPACE_URI),
        ["Fender Spring Reverb Tank", "Deluxe Oxford"]
    );
    assert_eq!(
        titles(IR_URI),
        ["Deluxe Oxford", "Fender Spring Reverb Tank"]
    );
    assert!(titles(NAM_URI).is_empty());
}

#[test]
fn models_are_grouped_by_tone() {
    use crate::plugins::scanner::{NAM_AMP_CAB_URI, NAM_PEDAL_URI, NAM_URI};
    let (state, dir) = state();
    let models = state.models_dir();
    let boss = "Tone3000/Pedals/Boss MT-2 [96210]";
    let plexi = "Tone3000/Amps/Plexi [1]";
    let combo = "Tone3000/Amps + cabs/AC30 [2]";
    for d in [boss, plexi, combo, "MyRig"] {
        std::fs::create_dir_all(models.join(d)).unwrap();
    }
    let info = |title: &str, gear: &str| {
        format!(
            r#"{{"title":"{title}","creator":"bob","gear":"{gear}","source":"Downloaded from TONE3000 (https://www.tone3000.com)"}}"#
        )
    };
    std::fs::write(
        models.join(boss).join("tone.json"),
        info("Boss Metal Zone MT-2", "pedal"),
    )
    .unwrap();
    std::fs::write(models.join(plexi).join("tone.json"), info("Plexi", "amp")).unwrap();
    std::fs::write(models.join(plexi).join("picture.png"), "png").unwrap();
    std::fs::write(
        models.join(combo).join("tone.json"),
        info("AC30", "amp-cab"),
    )
    .unwrap();
    for file in [
        format!("{boss}/B.nam"),
        format!("{boss}/A.nam"),
        format!("{plexi}/Crunch.nam"),
        format!("{combo}/Top Boost.nam"),
        "mine.nam".into(),
        "MyRig/clean.nam".into(),
    ] {
        std::fs::write(models.join(file), "{}").unwrap();
    }

    let titles =
        |uri| -> Vec<String> { state.list_packs(uri).into_iter().map(|p| p.title).collect() };
    // Every NAM model loads in every NAM block: the tones of the
    // block's gear come first, the user's own files with them, then
    // the other gears
    assert_eq!(
        titles(NAM_URI),
        ["mine", "MyRig", "Plexi", "AC30", "Boss Metal Zone MT-2"]
    );
    assert_eq!(
        titles(NAM_AMP_CAB_URI),
        ["AC30", "mine", "MyRig", "Boss Metal Zone MT-2", "Plexi"]
    );
    assert_eq!(
        titles(NAM_PEDAL_URI),
        ["Boss Metal Zone MT-2", "mine", "MyRig", "AC30", "Plexi"]
    );

    let pack = state
        .model_pack(NAM_PEDAL_URI, &format!("{boss}/B.nam"))
        .unwrap();
    assert_eq!(pack.creator.as_deref(), Some("bob"));
    assert_eq!(pack.picture, None);
    let plexi_pack = state
        .model_pack(NAM_URI, &format!("{plexi}/Crunch.nam"))
        .unwrap();
    assert_eq!(
        plexi_pack.picture,
        Some(models.join(plexi).join("picture.png"))
    );
    // The picture is not a preset
    assert_eq!(plexi_pack.files, [format!("{plexi}/Crunch.nam")]);
    assert!(pack.tone3000);
    assert!(
        !state
            .model_pack(NAM_URI, "MyRig/clean.nam")
            .unwrap()
            .tone3000
    );
    assert_eq!(
        pack.files,
        [format!("{boss}/A.nam"), format!("{boss}/B.nam")]
    );
    assert_eq!(ModelPack::preset_name(&pack.files[0]), "A");
    assert_eq!(
        state.model_pack(NAM_URI, "MyRig/clean.nam").unwrap().title,
        "MyRig"
    );

    let labels = |files: &[&str]| {
        ModelPack {
            title: String::new(),
            creator: None,
            gear: None,
            picture: None,
            tone3000: false,
            files: files.iter().map(|f| f.to_string()).collect(),
        }
        .preset_labels()
    };
    assert_eq!(
        labels(&["a/Boss MT-2 - All Noon.nam", "a/Boss MT-2 - Doom Metal.nam"]),
        ["All Noon", "Doom Metal"]
    );
    assert_eq!(
        labels(&[
            "a/Peavey 5150 Blackletter Red.nam",
            "a/Peavey 5150 Blockletter Red.nam"
        ]),
        ["Blackletter Red", "Blockletter Red"]
    );
    assert_eq!(
        labels(&["a/TF V30 - 57.wav", "a/TF V30 545 3.wav"]),
        ["- 57", "545 3"].map(|l| l.trim_start_matches([' ', '-']))
    );
    let short = |title: &str| {
        ModelPack {
            title: title.into(),
            creator: None,
            gear: None,
            picture: None,
            tone3000: false,
            files: vec![],
        }
        .short_title()
    };
    assert_eq!(
        short("Mesa Boogie 2x12 V30 - XR IR PACK"),
        "Mesa Boogie 2x12 V30"
    );
    assert_eq!(short("Fortin 3.33 (2026)"), "Fortin 3.33");
    assert_eq!(short("Boss SD-1"), "Boss SD-1");
    // Nothing left once trimmed: keep the full names
    assert_eq!(labels(&["a/Red.nam", "a/Red 2.nam"]), ["Red", "Red 2"]);
    // A space of more than one byte is cut after, not inside
    assert_eq!(
        labels(&["a/Amp\u{a0}Clean.nam", "a/Amp\u{a0}Crunch.nam"]),
        ["Clean", "Crunch"]
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn model_files_are_saved_and_cleaned() {
    let (state, dir) = state();
    std::fs::create_dir_all(state.models_dir().join("Tone3000")).unwrap();
    for name in ["Tone3000/Plexi.nam", "b.json", "cab.wav"] {
        std::fs::write(state.models_dir().join(name), "{}").unwrap();
    }
    assert_eq!(
        state.list_files(crate::plugins::scanner::NAM_URI),
        vec!["b.json", "Tone3000/Plexi.nam"]
    );
    assert_eq!(
        state.list_files(crate::plugins::scanner::IR_URI),
        vec!["cab.wav"]
    );

    let amp = state.add_plugin(OD).unwrap();
    state
        .set_plugin_file(amp, Some("Tone3000/Plexi.nam".into()))
        .unwrap();
    let id = state.save_preset("Amp".into()).unwrap();
    state.save_session().unwrap();

    clear_chain(&state);
    state.load_preset(&id).unwrap();
    assert_eq!(
        state.chain().files.get(&amp).map(String::as_str),
        Some("Tone3000/Plexi.nam")
    );
    clear_chain(&state);
    assert!(state.restore_session().unwrap());
    assert_eq!(
        state.chain().files.get(&amp).map(String::as_str),
        Some("Tone3000/Plexi.nam")
    );

    state.remove_node(amp).unwrap();
    assert!(state.chain().files.is_empty());
    assert!(state.set_plugin_file(amp, None).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn removing_a_block_can_be_undone() {
    let host = Lv2Host::with_scanner(crate::plugins::scanner::PluginScanner::from_plugins([
        fx_plugin(&[("gain", 0.0)]),
    ]));
    let dir = std::env::temp_dir().join(format!("pedalboard-test-{}", uuid::Uuid::new_v4()));
    let state = AppState::with_host(Arc::new(host), dir.clone()).unwrap();
    let first = state.add_plugin(FX).unwrap();
    let second = state.add_plugin(FX).unwrap();
    state.set_parameter(first, 0, 0.5).unwrap();
    state.set_color(first, Some("red".into()));

    assert!(!state.undo_remove().unwrap(), "nothing removed yet");
    state.remove_node(first).unwrap();
    assert!(state.chain().find(first).is_none());
    assert!(state.undo_remove().unwrap());
    let chain = state.chain();
    // Back in its place, with its settings
    assert_eq!(chain.nodes[0].instance_id(), first);
    assert_eq!(chain.nodes[1].instance_id(), second);
    assert_eq!(chain.params[&first], [0.5]);
    assert_eq!(chain.colors[&first], "red");
    assert!(!state.undo_remove().unwrap(), "undone once only");

    // Not after another change
    state.remove_node(second).unwrap();
    state.set_parameter(first, 0, 0.25).unwrap();
    assert!(!state.undo_remove().unwrap());
    assert!(state.chain().find(second).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lv2_file_params_are_saved_and_cleaned() {
    const MODEL: &str = "urn:test:fx#model";
    let mut info = fx_plugin(&[("gain", 0.0)]);
    info.file_params = vec![crate::plugins::scanner::FileParam {
        uri: MODEL.to_string(),
        label: "Model".to_string(),
        extensions: crate::plugins::scanner::file_type_extensions("nammodel"),
    }];
    let host = Lv2Host::with_scanner(crate::plugins::scanner::PluginScanner::from_plugins([info]));
    let dir = std::env::temp_dir().join(format!("pedalboard-test-{}", uuid::Uuid::new_v4()));
    let state = AppState::with_host(Arc::new(host), dir.clone()).unwrap();
    std::fs::create_dir_all(state.models_dir().join("Amps")).unwrap();
    for name in ["Amps/Plexi.nam", "Amps/tone.json", "cab.wav"] {
        std::fs::write(state.models_dir().join(name), "{}").unwrap();
    }
    let packs = state.list_param_packs(FX, MODEL);
    let files: Vec<&String> = packs.iter().flat_map(|p| &p.files).collect();
    assert_eq!(files, ["Amps/Plexi.nam"]);
    assert!(state.list_param_packs(FX, "urn:test:fx#other").is_empty());

    let fx = state.add_plugin(FX).unwrap();
    state
        .set_param_file(fx, MODEL, Some("Amps/Plexi.nam".into()))
        .unwrap();
    // The engine gets the absolute path
    let spec = state.spec(&state.chain(), 0);
    assert_eq!(
        spec.param_files[&fx],
        [(MODEL.to_string(), state.models_dir().join("Amps/Plexi.nam"))]
    );
    let id = state.save_preset("Amp".into()).unwrap();
    state.save_session().unwrap();

    clear_chain(&state);
    state.load_preset(&id).unwrap();
    assert_eq!(state.param_files(fx)[MODEL], "Amps/Plexi.nam");
    clear_chain(&state);
    assert!(state.restore_session().unwrap());
    assert_eq!(state.param_files(fx)[MODEL], "Amps/Plexi.nam");

    state.set_param_file(fx, MODEL, None).unwrap();
    assert!(state.chain().param_files.is_empty());
    state
        .set_param_file(fx, MODEL, Some("Amps/Plexi.nam".into()))
        .unwrap();
    state.remove_node(fx).unwrap();
    assert!(state.chain().param_files.is_empty());
    assert!(state.set_param_file(fx, MODEL, None).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn factory_presets_set_values_and_files() {
    const IR: &str = "urn:test:fx#ir";
    let mut info = fx_plugin(&[("gain", 0.0), ("tone", 0.5)]);
    info.file_params = vec![crate::plugins::scanner::FileParam {
        uri: IR.to_string(),
        label: "IR".to_string(),
        extensions: Vec::new(),
    }];
    let dir = std::env::temp_dir().join(format!("pedalboard-test-{}", uuid::Uuid::new_v4()));
    let models = dir.join("models");
    info.presets = vec![
        crate::plugins::scanner::FactoryPreset {
            label: "Loud".to_string(),
            // Clamped to the port range; "tone" is left as it is
            values: vec![("gain".to_string(), 3.0), ("gone".to_string(), 0.2)],
            files: Vec::new(),
        },
        crate::plugins::scanner::FactoryPreset {
            label: "Room".to_string(),
            values: vec![("tone".to_string(), 0.1)],
            files: vec![
                (IR.to_string(), "/bundle/ir/room.wav".to_string()),
                (
                    "urn:test:fx#other".to_string(),
                    models.join("cabs/v30.wav").display().to_string(),
                ),
            ],
        },
    ];
    let host = Lv2Host::with_scanner(crate::plugins::scanner::PluginScanner::from_plugins([info]));
    let state = AppState::with_host(Arc::new(host), dir.clone()).unwrap();
    let fx = state.add_plugin(FX).unwrap();
    state.set_parameter(fx, 1, 0.7).unwrap();

    state.apply_block_setting(fx, 0).unwrap();
    assert_eq!(state.chain().parameters(fx), &[1.0, 0.7]);
    assert!(state.param_files(fx).is_empty());

    state.apply_block_setting(fx, 1).unwrap();
    assert_eq!(state.chain().parameters(fx), &[1.0, 0.1]);
    let files = state.param_files(fx);
    assert_eq!(files[IR], "/bundle/ir/room.wav");
    // A file in the models folder is kept relative to it
    assert_eq!(files["urn:test:fx#other"], "cabs/v30.wav");

    assert!(state.apply_block_setting(fx, 2).is_err());
    assert!(state.apply_block_setting(fx + 1, 0).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn saved_block_settings_load_like_an_edit() {
    let mut info = fx_plugin(&[("gain", 0.0), ("tone", 0.5), ("bpm", 0.5)]);
    // "bpm" follows the tempo: never saved nor loaded
    for port in info.ports.iter_mut().filter(|p| p.symbol == "bpm") {
        port.tempo = true;
    }
    info.presets = vec![crate::plugins::scanner::FactoryPreset {
        label: "Factory".to_string(),
        values: vec![("gain".to_string(), 0.3)],
        files: Vec::new(),
    }];
    let dir = std::env::temp_dir().join(format!("pedalboard-test-{}", uuid::Uuid::new_v4()));
    let scanner = crate::plugins::scanner::PluginScanner::from_plugins([info]);
    let host = Arc::new(Lv2Host::with_scanner(scanner));
    let state = AppState::with_host(host.clone(), dir.clone()).unwrap();
    let fx = state.add_plugin(FX).unwrap();
    state.set_parameter(fx, 0, 0.9).unwrap();
    state.set_parameter(fx, 2, 0.2).unwrap();
    state
        .set_param_file(fx, "urn:test:fx#ir", Some("cabs/a.wav".into()))
        .unwrap();
    assert_eq!(state.save_block_setting(fx, "  Lead ").unwrap(), "Lead");
    assert!(state.save_block_setting(fx, " ").is_err());

    // Saved ones first, then the factory ones
    let names = |state: &AppState| -> Vec<(String, bool)> {
        let list = state.block_settings(fx);
        list.into_iter().map(|s| (s.name, s.user)).collect()
    };
    assert_eq!(
        names(&state),
        [("Lead".to_string(), true), ("Factory".to_string(), false)]
    );
    assert_eq!(state.block_settings(fx)[0].files, 1);

    // Another block of the plugin loads it; the tempo value stays
    let other = state.add_plugin(FX).unwrap();
    state.set_parameter(other, 2, 0.7).unwrap();
    state.apply_block_setting(other, 0).unwrap();
    assert_eq!(state.chain().parameters(other), &[0.9, 0.5, 0.7]);
    assert_eq!(state.param_files(other)["urn:test:fx#ir"], "cabs/a.wav");
    state.apply_block_setting(other, 1).unwrap();
    assert_eq!(state.chain().parameters(other), &[0.3, 0.5, 0.7]);
    assert!(state.apply_block_setting(other, 2).is_err());

    // Part of the current scene's edits
    state.select_scene(1).unwrap();
    state.apply_block_setting(other, 0).unwrap();
    state.select_scene(0).unwrap();
    assert_eq!(state.chain().parameters(other), &[0.3, 0.5, 0.7]);
    state.select_scene(1).unwrap();
    assert_eq!(state.chain().parameters(other), &[0.9, 0.5, 0.7]);

    // Kept on disk, renamed, deleted
    let again = AppState::with_host(host, dir.clone()).unwrap();
    let fx2 = again.add_plugin(FX).unwrap();
    assert_eq!(again.block_settings(fx2).len(), 2);
    again.rename_block_setting(fx2, "lead", "Solo").unwrap();
    assert_eq!(again.block_settings(fx2)[0].name, "Solo");
    again.delete_block_setting(fx2, "Solo").unwrap();
    assert_eq!(again.block_settings(fx2).len(), 1);
    assert!(again.delete_block_setting(fx2 + 1, "Solo").is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn block_settings_bring_back_the_plugin_state() {
    const IR: &str = "urn:test:fx#ir";
    const RUNNING: &str = "<urn:openrig:state> <urn:test:fx#model> \"a\" .";
    const SAVED: &str = "<urn:openrig:state> <urn:test:fx#model> \"b\" .";
    let (state, dir) = fx_state(&[("gain", 0.0), ("tone", 0.5)]);
    let fx = state.add_plugin(FX).unwrap();
    state
        .set_param_file(fx, IR, Some("cabs/a.wav".into()))
        .unwrap();
    state
        .edit(|c| {
            c.states.insert(fx, RUNNING.to_string());
            Ok(())
        })
        .unwrap();
    state.save_preset("Song".into()).unwrap();
    assert!(!state.edit_status().preset_modified);

    // A setting saved before states were, and one with a state but no file
    {
        let mut presets = state.block_presets.locked();
        let old = BlockPreset {
            name: "Old".into(),
            values: [("gain".to_string(), 0.2)].into(),
            files: [(IR.to_string(), "cabs/b.wav".to_string())].into(),
            ..Default::default()
        };
        presets.save(FX, old).unwrap();
        let stateful = BlockPreset {
            name: "Stateful".into(),
            values: [("gain".to_string(), 0.4)].into(),
            state: Some(SAVED.to_string()),
            ..Default::default()
        };
        presets.save(FX, stateful).unwrap();
    }

    // The older one loads as before: its file joins, the state stays
    state.apply_block_setting(fx, 0).unwrap();
    let chain = state.chain();
    assert_eq!(chain.parameters(fx), &[0.2, 0.5]);
    assert_eq!(state.param_files(fx)[IR], "cabs/b.wav");
    assert_eq!(chain.states[&fx], RUNNING);
    assert_eq!(chain.state_edits, 0);

    // A state replaces the block's, and its files with it: the file the
    // block had would otherwise win over the one the state names
    state.update_preset().unwrap();
    assert!(!state.edit_status().preset_modified);
    state.apply_block_setting(fx, 1).unwrap();
    let chain = state.chain();
    assert_eq!(chain.parameters(fx), &[0.4, 0.5]);
    assert!(state.param_files(fx).is_empty());
    assert_eq!(chain.states[&fx], SAVED);
    assert!(state.edit_status().preset_modified);
    // Saved with the preset, and no longer an edit once saved
    state.update_preset().unwrap();
    assert!(!state.edit_status().preset_modified);

    // The state running already: nothing to replace
    state.apply_block_setting(fx, 1).unwrap();
    assert!(!state.edit_status().preset_modified);

    // Saving a setting takes the block's state along
    state.save_block_setting(fx, "Again").unwrap();
    let again = state.block_presets.locked().get(FX, "Again").cloned();
    assert_eq!(again.and_then(|p| p.state).as_deref(), Some(SAVED));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn sends_and_returns_are_blocks_of_the_preset() {
    use crate::plugins::scanner::{ret, RETURN_URI};
    let (state, dir) = state();
    let id = state.add_plugin(RETURN_URI).unwrap();
    assert_eq!(state.chain().params[&id], vec![1.0, 0.0, 100.0]);
    state.set_parameter(id, ret::INPUT, 3.0).unwrap();
    let preset = state.save_preset("Bass".into()).unwrap();

    clear_chain(&state);
    state.load_preset(&preset).unwrap();
    assert_eq!(state.chain().params[&id][ret::INPUT], 3.0);
    assert_eq!(state.plugin_name(RETURN_URI), "Return");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn trails_turned_off_are_saved_with_the_preset() {
    let (state, dir) = state();
    let delay = state.add_plugin("urn:pedalboard:demo:delay").unwrap();
    let od = state.add_plugin(OD).unwrap();
    assert!(state.rings_out("urn:pedalboard:demo:delay"));
    assert!(!state.rings_out(OD));
    assert!(state.set_trails(od + 100, false).is_err());

    // On by default: nothing saved
    assert!(state
        .chain()
        .to_preset_chain(&Lv2Host::demo())
        .trails
        .is_empty());
    state.set_trails(delay, false).unwrap();
    let saved = state.chain().to_preset_chain(&Lv2Host::demo());
    assert_eq!(saved.trails, HashMap::from([(delay, false)]));
    assert_eq!(state.spec(&state.chain(), 0).trails, saved.trails);

    // Read back from JSON, and from a preset saved before trails
    let json = serde_json::to_value(&saved).unwrap();
    let back: PresetChain = serde_json::from_value(json.clone()).unwrap();
    let chain = EffectChainState::from_preset_chain(&back, &Lv2Host::demo(), false);
    assert_eq!(chain.trails, HashMap::from([(delay, false)]));
    let mut old = json;
    old.as_object_mut().unwrap().remove("trails");
    let back: PresetChain = serde_json::from_value(old).unwrap();
    assert!(back.trails.is_empty());

    // Back on: the default again, and a removed block takes it along
    state.set_trails(delay, true).unwrap();
    assert!(state.chain().trails.is_empty());
    state.set_trails(delay, false).unwrap();
    state.remove_node(delay).unwrap();
    assert!(state.chain().trails.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn presets_round_trip_the_whole_chain() {
    let (state, dir) = state();
    let split = state.add_split(SplitType::Mix).unwrap();
    let od = state.add_plugin_to_split(split, false, OD).unwrap();
    state.set_parameter(od, 0, 0.9).unwrap();
    state.set_split_mix(split, 0.25).unwrap();
    let id = state.save_preset("Lead".into()).unwrap();
    // The flat list of the first versions: still there for them, empty
    let file = std::fs::read_dir(dir.join("presets"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(json["plugins"], serde_json::json!([]));
    assert!(json["chain"].is_object());

    clear_chain(&state);
    assert_eq!(state.chain().nodes.len(), 0);

    state.load_preset(&id).unwrap();
    let chain = state.chain();
    assert_eq!(chain.parameters(od)[0], 0.9);
    match chain.find(split) {
        Some(ChainNode::Split {
            mix_ratio,
            bottom_chain,
            ..
        }) => {
            assert_eq!(*mix_ratio, 0.25);
            assert_eq!(bottom_chain.len(), 1);
        }
        other => panic!("unexpected {:?}", other),
    }
    // New ids never collide with loaded ones
    assert!(state.add_plugin(DELAY).unwrap() > od);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn favorite_effects_are_kept_for_the_pedalboard() {
    let (state, dir) = state();
    assert!(!state.is_favorite(OD));
    assert!(state.toggle_favorite(OD).unwrap());
    assert!(state.is_favorite(OD));
    // Not part of the preset: a new state on the same folder has it
    let again = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
    assert!(again.is_favorite(OD));
    assert!(!again.toggle_favorite(OD).unwrap());
    assert!(!again.is_favorite(OD));
}

#[test]
fn session_is_restored() {
    let (state, dir) = state();
    let id = state.add_plugin(OD).unwrap();
    state.set_parameter(id, 1, 0.3).unwrap();
    // Not right after a change: once changes settle
    state.autosave().unwrap();
    assert!(!dir.join("session.json").exists());
    state.save_session().unwrap();
    assert!(dir.join("session.json").exists());

    let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
    assert!(restored.restore_session().unwrap());
    assert_eq!(restored.chain().parameters(id)[1], 0.3);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn legacy_presets_load_from_flat_list() {
    let host = Lv2Host::demo();
    let mut config = PluginConfig::new(OD.into(), "Overdrive".into());
    config.bypassed = true;
    config.set_parameter(1, 0.2);
    let chain = EffectChainState::from_plugin_configs(&[config], &host, false);
    assert_eq!(chain.is_enabled(0), Some(false));
    assert_eq!(chain.parameters(0)[1], 0.2);
    assert_eq!(chain.parameters(0)[0], 0.5);
}

#[test]
fn session_keeps_pan_stereo_and_split_colours() {
    let (state, dir) = state();
    state.set_stereo_mode(true);
    let split = state.add_split(SplitType::Mix).unwrap();
    assert!(state.set_split_pan(split, [-1.0, 0.5]).unwrap().1);
    // Moving a pan that stays off centre is a live change
    assert!(!state.set_split_pan(split, [-0.5, 0.5]).unwrap().1);
    state.set_color(split, Some("red".into()));
    state.set_color(99, Some("red".into())); // no such block
    state.save_session().unwrap();

    let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
    assert!(restored.restore_session().unwrap());
    let chain = restored.chain();
    assert!(chain.stereo_mode);
    assert!(matches!(
        chain.find(split),
        Some(ChainNode::Split { pan, .. }) if *pan == [-0.5, 0.5]
    ));
    assert_eq!(chain.colors.get(&split).map(String::as_str), Some("red"));
    assert_eq!(chain.colors.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_unreadable_session_is_set_aside() {
    let (state, dir) = state();
    let path = state.session_path();
    std::fs::write(&path, "{\"chain\": 42}").unwrap();
    assert!(state.restore_session().is_err());
    // Not left for the next autosave to overwrite
    assert!(!path.exists());
    let kept: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("session-unreadable-"))
        .collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(
        std::fs::read_to_string(dir.join(&kept[0])).unwrap(),
        "{\"chain\": 42}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn session_keeps_the_rig_author() {
    let (state, dir) = state();
    assert_eq!(state.rig_author(), "");
    state.set_rig_author("  Siryu ");
    state.save_session().unwrap();
    let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
    assert!(restored.restore_session().unwrap());
    assert_eq!(restored.rig_author(), "Siryu");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn session_keeps_the_interface_input_level() {
    let (state, dir) = state();
    assert_eq!(state.interface_input_level(), None);
    state.save_session().unwrap();
    let path = state.session_path();
    let mut json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(json["interface_input_level"].is_null());
    assert!(json.get("interface_input_dbu").is_none());
    let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
    let restore = |json: &serde_json::Value| {
        std::fs::write(&path, json.to_string()).unwrap();
        assert!(restored.restore_session().unwrap());
        restored.interface_input_level()
    };
    // Set through the session file: the setter would change the level
    // the blocks of other tests read
    json["interface_input_level"] = 4.5.into();
    assert_eq!(restore(&json), Some(4.5));
    json["interface_input_level"] = 99.0.into();
    assert_eq!(restore(&json), Some(30.0));
    json["interface_input_level"] = serde_json::Value::Null;
    assert_eq!(restore(&json), None);

    // Older sessions: their +12 dBu was the default they always wrote,
    // another level was the user's
    let object = json.as_object_mut().unwrap();
    object.remove("interface_input_level");
    object.insert("interface_input_dbu".into(), 12.0.into());
    assert_eq!(restore(&json), None);
    json["interface_input_dbu"] = 8.5.into();
    assert_eq!(restore(&json), Some(8.5));
    // Written back in the new form only
    restored.save_session().unwrap();
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["interface_input_level"], 8.5);
    assert!(saved.get("interface_input_dbu").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn missing_plugins_keep_their_values() {
    let host = Lv2Host::demo();
    let mut chain = EffectChainState::new();
    let id = chain.add_plugin("urn:not-installed", vec![0.1, 0.2]);
    let restored = EffectChainState::from_preset_chain(&chain.to_preset_chain(&host), &host, false);
    assert_eq!(restored.parameters(id), &[0.1, 0.2]);

    let mut config = PluginConfig::new("urn:not-installed".into(), "Gone".into());
    config.set_parameter(2, 0.7);
    let chain = EffectChainState::from_plugin_configs(&[config], &host, false);
    assert_eq!(chain.parameters(0), &[0.0, 0.0, 0.7]);
}

/// A plugin with one audio input and output and the given controls
/// (symbol, default)
fn fx_plugin(controls: &[(&str, f32)]) -> PluginInfo {
    use crate::plugins::scanner::{PluginCategory, PortType};
    let audio = |index, symbol: &str, port_type| PortInfo {
        index,
        name: symbol.to_string(),
        symbol: symbol.to_string(),
        port_type,
        ..Default::default()
    };
    let mut ports = vec![
        audio(0, "in", PortType::AudioInput),
        audio(1, "out", PortType::AudioOutput),
    ];
    for &(symbol, default) in controls {
        ports.push(PortInfo {
            default,
            max: 1.0,
            // A plugin switch, as Hold on a glitch
            toggled: symbol == "hold",
            ..audio(ports.len(), symbol, PortType::ControlInput)
        });
    }
    PluginInfo {
        uri: FX.to_string(),
        name: "Fx".to_string(),
        author: String::new(),
        category: PluginCategory::Unknown,
        class: String::new(),
        num_audio_inputs: 1,
        num_audio_outputs: 1,
        num_control_ports: controls.len(),
        ports,
        file_params: Vec::new(),
        presets: Vec::new(),
        faceplate: None,
    }
}

const FX: &str = "urn:test:fx";

fn fx_host(controls: &[(&str, f32)]) -> Lv2Host {
    Lv2Host::with_scanner(crate::plugins::scanner::PluginScanner::from_plugins([
        fx_plugin(controls),
    ]))
}

fn fx_state(controls: &[(&str, f32)]) -> (AppState, PathBuf) {
    let dir = std::env::temp_dir().join(format!("pedalboard-test-{}", uuid::Uuid::new_v4()));
    let state = AppState::with_host(Arc::new(fx_host(controls)), dir.clone()).unwrap();
    (state, dir)
}

#[test]
fn stomp_switches_play_a_block_or_a_plugin_switch() {
    let (state, dir) = fx_state(&[("gain", 0.0), ("hold", 0.0)]);
    let first = state.add_plugin(FX).unwrap();
    let second = state.add_plugin(FX).unwrap();

    // Only a toggle can be played
    assert!(state.assign_stomp(0, Some(second), Some("gain")).is_err());
    assert!(state.assign_stomp(0, Some(second), Some("nope")).is_err());
    state.assign_stomp(0, Some(second), Some("hold")).unwrap();
    state.set_stomp_momentary(0, true).unwrap();
    let hold = StompMode {
        param: Some("hold".into()),
        momentary: true,
    };
    assert_eq!(state.stomp(0), Some((second, hold.clone())));
    // The next switch takes the free block, on and off
    assert_eq!(state.stomp(1), Some((first, StompMode::default())));

    // Back to automatic: the switch turns its block on and off
    state.assign_stomp(0, None, Some("hold")).unwrap();
    assert_eq!(state.chain().stomps[0].mode.param, None);
    assert!(state.chain().stomps[0].mode.momentary);
    state.set_stomp_momentary(0, false).unwrap();
    assert!(state.chain().stomps.is_empty(), "nothing left to save");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn latching_stomps_flip_on_each_press() {
    let (state, dir) = fx_state(&[("gain", 0.0), ("hold", 0.0)]);
    let id = state.add_plugin(FX).unwrap();
    let pressed = state.press_stomp(0).unwrap();
    assert_eq!((pressed.instance_id, pressed.on), (id, false));
    assert_eq!(pressed.held, None);
    assert_eq!(state.chain().is_enabled(id), Some(false));
    assert!(state.press_stomp(0).unwrap().on);
    assert_eq!(state.chain().is_enabled(id), Some(true));

    state.assign_stomp(0, Some(id), Some("hold")).unwrap();
    let pressed = state.press_stomp(0).unwrap();
    assert_eq!(pressed.target, MidiTarget::Parameter(1));
    assert!(pressed.on);
    assert_eq!(state.chain().params[&id], [0.0, 1.0]);
    assert!(!state.press_stomp(0).unwrap().on);
    assert_eq!(state.chain().params[&id], [0.0, 0.0]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn momentary_stomps_flip_back_on_release() {
    let (state, dir) = fx_state(&[("gain", 0.0), ("hold", 0.0)]);
    let id = state.add_plugin(FX).unwrap();
    state.assign_stomp(0, Some(id), Some("hold")).unwrap();
    state.set_stomp_momentary(0, true).unwrap();

    let held = state.press_stomp(0).unwrap().held.unwrap();
    assert_eq!(state.chain().params[&id], [0.0, 1.0]);
    assert_eq!(state.release_stomp(held).unwrap(), Some(held));
    assert_eq!(state.chain().params[&id], [0.0, 0.0]);

    // A change while held wins: the release leaves it
    let held = state.press_stomp(0).unwrap().held.unwrap();
    state.set_parameter(id, 1, 0.0).unwrap();
    state.set_parameter(id, 1, 1.0).unwrap();
    state.set_parameter(id, 1, 0.0).unwrap();
    assert_eq!(state.release_stomp(held).unwrap(), None);
    assert_eq!(state.chain().params[&id], [0.0, 0.0]);

    // Another preset loaded while held keeps its own value
    let held = state.press_stomp(0).unwrap().held.unwrap();
    let preset = state.save_preset("Held".into()).unwrap();
    state.load_preset(&preset).unwrap();
    assert_eq!(state.release_stomp(held).unwrap(), None);
    assert_eq!(state.chain().params[&id], [0.0, 1.0]);
    state.set_parameter(id, 1, 0.0).unwrap();

    // The block on and off, held off
    state.assign_stomp(0, Some(id), None).unwrap();
    let held = state.press_stomp(0).unwrap().held.unwrap();
    assert_eq!(state.chain().is_enabled(id), Some(false));
    assert!(state.release_stomp(held).unwrap().is_some());
    assert_eq!(state.chain().is_enabled(id), Some(true));
    // Gone: nothing to put back
    let held = state.press_stomp(0).unwrap().held.unwrap();
    state.remove_node(id).unwrap();
    assert_eq!(state.release_stomp(held).unwrap(), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn stomp_modes_load_and_save_with_presets() {
    // A preset saved before stomp modes: block ids only
    let json = r#"{"nodes": [], "params": {}, "stomps": [null, 4]}"#;
    let chain: PresetChain = serde_json::from_str(json).unwrap();
    let state = EffectChainState::from_preset_chain(&chain, &fx_host(&[]), false);
    assert_eq!(state.stomps[1].block, Some(4));
    assert!(state.stomps.iter().all(|s| s.mode.is_default()));
    let host = fx_host(&[]);
    let saved = serde_json::to_value(state.to_preset_chain(&host)).unwrap();
    assert_eq!(saved["stomps"], serde_json::json!([null, 4]));
    assert!(saved.get("stomp_modes").is_none(), "left out when unused");

    let mut state = state;
    state.stomps[1].mode = StompMode {
        param: Some("hold".into()),
        momentary: true,
    };
    let saved = state.to_preset_chain(&host);
    let json = serde_json::to_string(&saved).unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    // Old apps still read the blocks
    assert_eq!(value["stomps"], serde_json::json!([null, 4]));
    let back: PresetChain = serde_json::from_str(&json).unwrap();
    let back = EffectChainState::from_preset_chain(&back, &host, false);
    assert_eq!(back.stomps, state.stomps);
}

#[test]
fn positional_presets_load_as_before() {
    // A preset saved before parameters were saved by symbol
    let json = format!(
        r#"{{"nodes": [{{"Plugin": {{"instance_id": 3, "uri": "{OD}", "enabled": true,
            "num_inputs": 1, "num_outputs": 1}}}}],
          "params": {{"3": [0.1, 0.2, 3.0]}},
          "scenes": [{{"name": "A", "enabled": {{"3": true}}, "params": {{"3": [0.9]}}}}],
          "midi": [{{"controller": 1, "instance_id": 3, "target": {{"parameter": 2}}}}]}}"#
    );
    let chain: PresetChain = serde_json::from_str(&json).unwrap();
    let state = EffectChainState::from_preset_chain(&chain, &Lv2Host::demo(), false);
    // Saved positions, then the defaults of the ports not saved
    assert_eq!(state.parameters(3), &[0.1, 0.2, 3.0, 0.0, 0.0]);
    assert_eq!(state.scenes[0].as_ref().unwrap().params[&3], vec![0.9]);
    assert_eq!(state.midi[0].target, MidiTarget::Parameter(2));
}

#[test]
fn presets_save_parameters_by_symbol_and_position() {
    let host = Lv2Host::demo();
    let mut chain = EffectChainState::new();
    let id = chain.add_plugin(
        OD,
        host.scanner().find_by_uri(OD).unwrap().default_parameters(),
    );
    chain.set_parameter(id, 1, 0.8).unwrap();
    chain.learn_midi(1, id, MidiTarget::Parameter(2)).unwrap();
    chain.learn_midi(2, id, MidiTarget::Bypass).unwrap();
    chain.select_scene(1, SceneEdits::Keep).unwrap();
    chain.set_parameter(id, 0, 0.3).unwrap();

    let saved = chain.to_preset_chain(&host);
    let json = serde_json::to_string(&saved).unwrap();
    // Older versions of the app read the positions
    assert_eq!(saved.params[&id], vec![0.3, 0.8, 0.0, 0.0, 0.0]);
    let by_symbol = &saved.params_by_symbol[&id];
    assert_eq!((by_symbol["drive"], by_symbol["tone"]), (0.3, 0.8));
    assert_eq!(
        saved.scenes[0].as_ref().unwrap().params_by_symbol[&id]["drive"],
        0.5
    );
    assert_eq!(saved.midi[0].symbol.as_deref(), Some("level"));
    assert_eq!(saved.midi[1].symbol, None);
    assert!(json.contains(r#""symbol":"level""#), "{json}");

    let back: PresetChain = serde_json::from_str(&json).unwrap();
    let restored = EffectChainState::from_preset_chain(&back, &host, false);
    assert_eq!(restored.params, chain.params);
    assert_eq!(restored.midi, chain.midi);
    assert_eq!(restored.saved_scenes(), chain.saved_scenes());
    assert!(restored.held_values.is_empty());
}

#[test]
fn updated_plugins_keep_values_by_symbol() {
    let v1 = fx_host(&[("gain", 0.0), ("tone", 0.0), ("level", 0.0)]);
    let mut chain = EffectChainState::new();
    let id = chain.add_plugin(FX, vec![0.3, 0.7, 0.9]);
    chain.learn_midi(1, id, MidiTarget::Parameter(1)).unwrap();
    chain.learn_midi(2, id, MidiTarget::Parameter(2)).unwrap();
    chain.select_scene(1, SceneEdits::Keep).unwrap();
    chain.set_parameter(id, 0, 0.1).unwrap();
    let saved = chain.to_preset_chain(&v1);

    // The update reorders the ports, adds "mix" and drops "level"
    let v2 = fx_host(&[("tone", 0.0), ("mix", 0.5), ("gain", 0.0)]);
    let mut state = EffectChainState::from_preset_chain(&saved, &v2, false);
    assert_eq!(state.parameters(id), &[0.7, 0.5, 0.1]);
    // The CC on "tone" follows it; the one on "level" is gone
    assert_eq!(state.midi.len(), 1);
    assert_eq!(state.midi[0].target, MidiTarget::Parameter(0));
    assert!(
        state
            .select_scene(0, SceneEdits::Keep)
            .unwrap()
            .commands
            .len()
            == 1
    );
    assert_eq!(state.parameters(id), &[0.7, 0.5, 0.3]);
}

#[test]
fn missing_plugins_keep_their_values_by_symbol() {
    let host = fx_host(&[("gain", 0.0), ("tone", 0.0)]);
    let mut chain = EffectChainState::new();
    let id = chain.add_plugin(FX, vec![0.3, 0.7]);
    chain.learn_midi(1, id, MidiTarget::Parameter(1)).unwrap();
    chain.select_scene(1, SceneEdits::Keep).unwrap();
    chain.set_parameter(id, 0, 0.1).unwrap();
    let saved = chain.to_preset_chain(&host);

    // Loaded and saved again where the plugin is not installed
    let state = EffectChainState::from_preset_chain(&saved, &Lv2Host::demo(), false);
    assert_eq!(state.parameters(id), &[0.1, 0.7]);
    let again = state.to_preset_chain(&Lv2Host::demo());
    assert_eq!(again.params, saved.params);
    assert_eq!(again.params_by_symbol, saved.params_by_symbol);
    assert_eq!(again.scenes, saved.scenes);
    assert_eq!(again.midi, saved.midi);

    // Back where it is installed: nothing was lost
    let back = EffectChainState::from_preset_chain(&again, &host, false);
    assert_eq!(back.params, chain.params);
    assert_eq!(back.midi, chain.midi);
}

#[test]
fn presets_with_the_same_name_are_kept_apart() {
    let (state, dir) = state();
    let a = state.save_preset("Untitled".into()).unwrap();
    state.add_plugin(OD).unwrap();
    let b = state.save_preset("Untitled".into()).unwrap();
    state.delete_preset(&a).unwrap();

    let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
    let ids: Vec<_> = restored.list_presets().into_iter().map(|p| p.id).collect();
    assert_eq!(ids, vec![b]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn scene_switch_makes_the_preset_current() {
    let (state, dir) = state();
    state.add_plugin(OD).unwrap();
    let clean = state.save_preset("Clean".into()).unwrap();
    state.add_plugin(DELAY).unwrap();
    state.save_preset("Lead".into()).unwrap();
    let scene = state.create_setlist("Gig".into()).unwrap();
    state.load_setlist(&scene).unwrap();
    state.set_current_setlist_slot(0, Some(clean)).unwrap();

    assert!(state.switch_to_setlist_slot(0).unwrap());
    assert_eq!(state.current_preset_name(), "Clean");
    assert_eq!(state.chain().plugins().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn saving_updates_the_current_preset_and_its_setlist_slot() {
    let (state, dir) = state();
    let clean = state.save_preset("Clean".into()).unwrap();
    let scene = state.create_setlist("Gig".into()).unwrap();
    state.load_setlist(&scene).unwrap();
    state
        .set_current_setlist_slot(0, Some(clean.clone()))
        .unwrap();

    state.add_plugin(OD).unwrap();
    assert_eq!(state.update_preset().unwrap(), clean);
    assert_eq!(state.list_presets().len(), 1);
    // The setlist plays the new version, without reloading it
    state.add_plugin(DELAY).unwrap();
    assert!(state.switch_to_setlist_slot(0).unwrap());
    assert_eq!(state.chain().plugins().len(), 1);

    let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
    restored.load_preset(&clean).unwrap();
    assert_eq!(restored.chain().plugins().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn deleted_presets_leave_their_setlists() {
    let (state, dir) = state();
    let clean = state.save_preset("Clean".into()).unwrap();
    let lead = state.save_preset("Lead".into()).unwrap();
    let scene = state.create_setlist("Gig".into()).unwrap();
    state.load_setlist(&scene).unwrap();
    state
        .set_current_setlist_slot(0, Some(clean.clone()))
        .unwrap();
    state.set_current_setlist_slot(1, Some(lead)).unwrap();
    assert!(state.switch_to_setlist_slot(1).unwrap());

    state.delete_preset(&clean).unwrap();
    for step in [Step::Next, Step::Previous] {
        assert!(matches!(state.preset_step(step), Some(PresetStep::Slot(1))));
    }
    let restored = AppState::with_host(Arc::new(Lv2Host::demo()), dir.clone()).unwrap();
    let slots = &restored.list_setlists()[0].preset_slots;
    assert_eq!(slots[0], None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_expression_pedal_drives_the_pedal_of_new_and_loaded_blocks() {
    use crate::plugins::scanner::DEMO_WAH_URI;
    let pedal = MidiTarget::Parameter(0);
    let (state, dir) = state();
    // No expression pedal set: nothing assigned
    let first = state.add_plugin(DEMO_WAH_URI).unwrap();
    assert_eq!(state.midi_assign(first, pedal), None);
    let bare = state.save_preset("Bare".into()).unwrap();
    assert!(state.set_midi_expression(Some(64)).is_err(), "tap tempo");

    // Set: the block already there gets it, and so does a new one
    state.set_midi_expression(Some(1)).unwrap();
    assert_eq!(state.chain().midi_controller(first, pedal), Some(1));
    let od = state.add_plugin(OD).unwrap();
    let second = state.add_plugin(DEMO_WAH_URI).unwrap();
    assert_eq!(state.chain().midi_controller(second, pedal), Some(1));
    assert!(state.chain().midi.iter().all(|a| a.instance_id != od));

    // A pedal learned on another CC, or cleared, stays as the user left it
    state.learn_midi(7, second, pedal).unwrap();
    state.clear_midi(first, pedal);
    assert!(state.chain().pedal(first).unassigned);
    let mine = state.save_preset("Mine".into()).unwrap();
    state.load_preset(&bare).unwrap();
    // A preset saved with no controller on its pedal gets it, unmodified
    let wah = state.chain().plugins()[0].instance_id();
    assert_eq!(state.chain().midi_controller(wah, pedal), Some(1));
    assert!(!state.edit_status().preset_modified);
    state.load_preset(&mine).unwrap();
    assert_eq!(state.chain().midi_controller(first, pedal), None);
    assert_eq!(state.chain().midi_controller(second, pedal), Some(7));
    // Learning the cleared pedal again lifts the mark
    state.learn_midi(2, first, pedal).unwrap();
    assert!(!state.chain().pedal(first).unassigned);

    // Another expression CC: the pedals that followed the old one move
    state.clear_midi(first, pedal);
    state.load_preset(&bare).unwrap();
    state.set_midi_expression(Some(2)).unwrap();
    assert_eq!(state.chain().midi_controller(wah, pedal), Some(2));
    state.set_midi_expression(None).unwrap();
    assert_eq!(state.midi_settings().expression, None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn auto_engage_switches_the_block_with_its_pedal() {
    use crate::plugins::scanner::DEMO_WAH_URI;
    use crate::state::expression::REST;
    use std::time::Instant;
    let (state, dir) = state();
    state.set_midi_expression(Some(1)).unwrap();
    let wah = state.add_plugin(DEMO_WAH_URI).unwrap();
    let od = state.add_plugin(OD).unwrap();
    assert!(state.set_auto_engage(od, true).is_err(), "no pedal");
    state.toggle_bypass(wah).unwrap();

    // Off: the pedal only moves the control
    let changed = state.midi_controller(1, 100);
    assert_eq!(changed, vec![(wah, MidiTarget::Parameter(0))]);
    assert_eq!(state.chain().is_enabled(wah), Some(false));

    state.set_auto_engage(wah, true).unwrap();
    let saved = state.chain().to_preset_chain(&Lv2Host::demo());
    assert!(saved.pedals[&wah].auto_engage);
    // Off the heel: on
    let changed = state.midi_controller(1, 90);
    assert!(changed.contains(&(wah, MidiTarget::Bypass)));
    assert_eq!(state.chain().is_enabled(wah), Some(true));
    // Heel down: still on until it rests there
    state.midi_controller(1, 0);
    assert!(state.pedals_rested(Instant::now()).is_empty());
    assert_eq!(state.chain().is_enabled(wah), Some(true));
    let later = Instant::now() + REST;
    assert_eq!(state.pedals_rested(later), vec![(wah, MidiTarget::Bypass)]);
    assert_eq!(state.chain().is_enabled(wah), Some(false));

    // Turned off while resting: the block stays as it is
    state.midi_controller(1, 90);
    state.midi_controller(1, 0);
    state.set_auto_engage(wah, false).unwrap();
    assert!(state.pedals_rested(Instant::now() + REST).is_empty());
    assert_eq!(state.chain().is_enabled(wah), Some(true));
    assert!(state.chain().pedals.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn plugin_states_travel_with_presets() {
    let (state, dir) = state();
    let od = state.add_plugin(OD).unwrap();
    let delay = state.add_plugin(DELAY).unwrap();
    let turtle = "<urn:openrig:state> a <http://lv2plug.in/ns/ext/presets#Preset> .";
    state
        .edit(|c| {
            c.states.insert(od, turtle.to_string());
            // A block that is not in the chain keeps nothing
            c.states.insert(od + 100, turtle.to_string());
            Ok(())
        })
        .unwrap();
    // The demo plugins keep no state: what the chain holds stays
    assert_eq!(
        state
            .spec(&state.chain(), 0)
            .states
            .get(&od)
            .map(String::as_str),
        Some(turtle)
    );

    let id = state.save_preset("Stateful".into()).unwrap();
    let json: serde_json::Value = serde_json::from_slice(
        &std::fs::read(dir.join("presets").join(format!("{id}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(json["chain"]["states"][od.to_string()], turtle);

    clear_chain(&state);
    state.load_preset(&id).unwrap();
    let chain = state.chain();
    assert_eq!(chain.states.get(&od).map(String::as_str), Some(turtle));
    assert!(!chain.states.contains_key(&(od + 100)));
    // A state alone does not make the preset modified
    let mut other = chain.clone();
    other.states.clear();
    assert!(chain.same_preset(&other));
    drop(chain);

    // A removed block takes its state along
    state.remove_node(od).unwrap();
    assert!(state.chain().states.is_empty());
    assert!(state.chain().find(delay).is_some());

    // Presets without states (older ones) load, and save none
    let saved = state.chain().to_preset_chain(&Lv2Host::demo());
    let json = serde_json::to_value(&saved).unwrap();
    assert!(json.get("states").is_none());
    let back: PresetChain = serde_json::from_value(json).unwrap();
    assert!(back.states.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rearranged_scenes_are_a_change_to_save() {
    let (state, dir) = state();
    clear_chain(&state);
    let od = state.add_plugin(OD).unwrap();
    state.rename_scene(0, "Clean").unwrap();
    state.select_scene(1).unwrap();
    state.rename_scene(1, "Lead").unwrap();
    state.set_block_enabled(od, false).unwrap();
    state.select_scene(2).unwrap();
    state.rename_scene(2, "Clean 2").unwrap();
    state.set_block_enabled(od, true).unwrap();
    let id = state.save_preset("Song".into()).unwrap();
    assert!(!state.edit_status().preset_modified);

    // The new clean scene goes next to the other one, and keeps playing
    state.move_scene(2, 1).unwrap();
    assert!(state.edit_status().preset_modified);
    assert_eq!(state.chain().scene, 1);
    assert_eq!(state.chain().scene_name(2), "Lead");
    // Back where it was: nothing left to save
    state.move_scene(1, 2).unwrap();
    assert!(!state.edit_status().preset_modified);

    // The lead copied onto the scene played is heard at once
    state.move_scene(2, 1).unwrap();
    state.copy_scene(2, 1).unwrap();
    assert_eq!(state.chain().is_enabled(od), Some(false));
    assert!(state.clear_scene(1).is_err());
    state.clear_scene(0).unwrap();
    state.update_preset().unwrap();
    state.load_preset(&id).unwrap();
    let chain = state.chain();
    let names: Vec<String> = (0..3).map(|s| chain.scene_name(s)).collect();
    assert_eq!(names, ["Scene 1", "Lead", "Lead"]);
    assert!(!chain.scene_used(0));
    assert_eq!(chain.scene, 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_preset_switch_that_drops_edits_can_be_undone() {
    let (state, dir) = state();
    let od = state.add_plugin(OD).unwrap();
    let clean = state.save_preset("Clean".into()).unwrap();
    clear_chain(&state);
    state.add_plugin(DELAY).unwrap();
    let lead = state.save_preset("Lead".into()).unwrap();

    // Nothing edited: nothing dropped
    state.load_preset(&clean).unwrap();
    assert_eq!(state.dropped_edits(), None);
    assert!(!state.undo_switch().unwrap());

    // A tweak, then another preset: the tweak is gone, and comes back
    state.set_parameter(od, 0, 0.9).unwrap();
    state.load_preset(&lead).unwrap();
    assert_eq!(state.dropped_edits().as_deref(), Some("Clean"));
    assert_eq!(state.current_preset_name(), "Lead");
    assert!(state.undo_switch().unwrap());
    assert_eq!(state.current_preset_id(), Some(clean.clone()));
    assert_eq!(state.chain().parameters(od).first(), Some(&0.9));
    // Still an edit, as before the switch, and undone only once
    assert!(state.edit_status().preset_modified);
    assert_eq!(state.dropped_edits(), None);
    assert!(!state.undo_switch().unwrap());

    // Loading the same preset again asks for it as saved
    state.load_preset(&clean).unwrap();
    assert_eq!(state.dropped_edits(), None);
    assert_ne!(state.chain().parameters(od).first(), Some(&0.9));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_switch_is_no_longer_undone_once_the_new_preset_changes() {
    let (state, dir) = state();
    let od = state.add_plugin(OD).unwrap();
    let clean = state.save_preset("Clean".into()).unwrap();
    let lead = state.save_preset("Lead".into()).unwrap();
    let crunch = state.save_preset("Crunch".into()).unwrap();

    // The preset loaded is edited: undoing would drop those edits
    state.load_preset(&clean).unwrap();
    state.set_parameter(od, 0, 0.9).unwrap();
    state.load_preset(&lead).unwrap();
    state.set_parameter(od, 0, 0.1).unwrap();
    assert_eq!(state.dropped_edits(), None);
    assert!(!state.undo_switch().unwrap());
    assert_eq!(state.chain().parameters(od).first(), Some(&0.1));

    // Another switch: only the last one can be undone
    state.load_preset(&crunch).unwrap();
    assert_eq!(state.dropped_edits().as_deref(), Some("Lead"));
    state.load_preset(&clean).unwrap();
    assert_eq!(state.dropped_edits(), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_new_chain_is_empty_and_what_it_replaced_comes_back() {
    let (state, dir) = state();
    let od = state.add_plugin(OD).unwrap();
    let clean = state.save_preset("Clean".into()).unwrap();

    // Nothing edited: nothing dropped, the preset is still saved
    state.new_chain().unwrap();
    assert_eq!(state.current_preset_id(), None);
    assert!(state.chain().plugins().is_empty());
    assert_eq!(state.dropped_edits(), None);
    assert_eq!(state.list_presets().len(), 1);

    // Edits to a preset come back, with the preset
    state.load_preset(&clean).unwrap();
    state.set_parameter(od, 0, 0.9).unwrap();
    state.new_chain().unwrap();
    assert_eq!(state.dropped_edits().as_deref(), Some("Clean"));
    assert!(state.undo_switch().unwrap());
    assert_eq!(state.current_preset_id(), Some(clean));
    assert_eq!(state.chain().parameters(od).first(), Some(&0.9));

    // Not once the new chain has a block: undoing would drop it
    state.new_chain().unwrap();
    state.add_plugin(DELAY).unwrap();
    assert_eq!(state.dropped_edits(), None);
    assert!(!state.undo_switch().unwrap());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_chain_never_saved_comes_back_unsaved() {
    let (state, dir) = state();
    let clean = state.save_preset("Clean".into()).unwrap();
    // A new chain, never saved: not the preset's
    state.preset_manager.locked().clear_current();
    state.add_plugin(OD).unwrap();
    state.add_plugin(DELAY).unwrap();

    state.load_preset(&clean).unwrap();
    assert_eq!(state.dropped_edits().as_deref(), Some(""));
    assert!(state.undo_switch().unwrap());
    assert_eq!(state.current_preset_id(), None);
    assert_eq!(state.chain().plugins().len(), 2);

    // An empty chain is nothing to lose
    clear_chain(&state);
    state.load_preset(&clean).unwrap();
    assert_eq!(state.dropped_edits(), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_setlist_switch_undone_plays_the_slot_left() {
    let (state, dir) = state();
    let od = state.add_plugin(OD).unwrap();
    let clean = state.save_preset("Clean".into()).unwrap();
    let lead = state.save_preset("Lead".into()).unwrap();
    let setlist = state.create_setlist("Gig".into()).unwrap();
    state.load_setlist(&setlist).unwrap();
    state
        .set_current_setlist_slot(0, Some(clean.clone()))
        .unwrap();
    state.set_current_setlist_slot(1, Some(lead)).unwrap();

    assert!(state.switch_to_setlist_slot(0).unwrap());
    state.set_parameter(od, 0, 0.9).unwrap();
    assert!(state.switch_to_setlist_slot(1).unwrap());
    assert_eq!(state.active_setlist_slot(), Some(1));
    assert_eq!(state.dropped_edits().as_deref(), Some("Clean"));

    assert!(state.undo_switch().unwrap());
    assert_eq!(state.active_setlist_slot(), Some(0));
    assert_eq!(state.current_preset_id(), Some(clean));
    assert_eq!(state.chain().parameters(od).first(), Some(&0.9));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn split_branch_inputs_are_saved_with_the_preset() {
    let (state, dir) = state();
    let split = state.add_split(SplitType::Lr).unwrap();
    let inputs = |state: &AppState| match state.chain().find(split) {
        Some(ChainNode::Split { branch_inputs, .. }) => *branch_inputs,
        _ => panic!("no split"),
    };
    // Fed by the chain: nothing new in the file, older apps read it as before
    let plain = state.save_preset("Solo".into()).unwrap();
    let saved = |id: &str| {
        let found = std::fs::read_dir(dir.join("presets"))
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().contains(id))
            .unwrap();
        std::fs::read_to_string(found.path()).unwrap()
    };
    assert!(!saved(&plain).contains("branch_inputs"));

    state.set_split_input(split, 1, Some(1)).unwrap();
    assert!(state.set_split_input(split, 2, Some(1)).is_err());
    assert!(state.set_split_input(split, 0, Some(99)).is_err());
    assert!(state.set_split_input(99, 0, None).is_err());
    let duo = state.save_preset("Duo".into()).unwrap();
    assert!(saved(&duo).contains("branch_inputs"));

    state.load_preset(&plain).unwrap();
    assert_eq!(inputs(&state), [None, None]);
    state.load_preset(&duo).unwrap();
    assert_eq!(inputs(&state), [None, Some(1)]);
    let _ = std::fs::remove_dir_all(dir);
}
