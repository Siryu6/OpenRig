use super::*;
use crate::plugins::guard::Trip;

fn plugin(id: usize) -> ChainNode {
    ChainNode::Plugin {
        instance_id: id,
        uri: "urn:pedalboard:demo:delay".to_string(),
        enabled: true,
        num_inputs: 2,
        num_outputs: 2,
    }
}

fn split(id: usize, split_type: SplitType) -> ChainNode {
    ChainNode::Split {
        instance_id: id,
        split_type,
        enabled: true,
        top_chain: vec![plugin(id + 1)],
        bottom_chain: vec![],
        ab_select_a: true,
        mix_ratio: 0.5,
        pan: [0.0, 0.0],
        branch_inputs: [None; 2],
        num_inputs: 2,
        num_outputs: 2,
    }
}

/// Left and right outputs for a constant mono input
fn run(chain: &mut EffectChain, value: f32) -> (Vec<f32>, Vec<f32>) {
    let (mut left, mut right) = (vec![value; 300], vec![0.0; 300]);
    chain.process(&mut left, &mut right);
    (left, right)
}

/// True once gains have ramped (after the first block)
fn settles_at(buffer: &[f32], value: f32) -> bool {
    buffer[64..].iter().all(|s| (s - value).abs() < 1e-5)
}

#[test]
fn empty_chain_is_passthrough() {
    let mut chain = EffectChain::empty(64);
    let (left, right) = run(&mut chain, 0.5);
    assert!(settles_at(&left, 0.5) && settles_at(&right, 0.5));
}

/// Cabinet block without a file: plays its input at its level
fn cab(id: usize) -> ChainNode {
    ChainNode::Plugin {
        instance_id: id,
        uri: scanner::IR_URI.to_string(),
        enabled: true,
        num_inputs: 1,
        num_outputs: 1,
    }
}

fn lr_split(top: Vec<ChainNode>, then: Vec<ChainNode>, stereo: bool) -> ChainSpec {
    split_spec(SplitType::Lr, 0.5, [0.0; 2], top, then, stereo)
}

/// Split with `top` on its top branch and an empty bottom branch
fn split_spec(
    split_type: SplitType,
    mix_ratio: f32,
    pan: [f32; 2],
    top: Vec<ChainNode>,
    then: Vec<ChainNode>,
    stereo: bool,
) -> ChainSpec {
    let mut nodes = vec![ChainNode::Split {
        instance_id: 1,
        split_type,
        enabled: true,
        top_chain: top,
        bottom_chain: vec![],
        ab_select_a: true,
        mix_ratio,
        pan,
        branch_inputs: [None; 2],
        num_inputs: 1,
        num_outputs: 2,
    }];
    nodes.extend(then);
    ChainSpec {
        nodes,
        // -6 dB on the cabinet of the top branch
        params: HashMap::from([(10, vec![20.0 * 0.5f32.log10()])]),
        stereo,
        ..Default::default()
    }
}

fn route(id: usize, uri: &str) -> ChainNode {
    ChainNode::Plugin {
        instance_id: id,
        uri: uri.to_string(),
        enabled: true,
        num_inputs: 1,
        num_outputs: 1,
    }
}

/// Run `chain` on input 1 at 1.0 and input 2 at 0.25; returns the
/// outputs and the send buses
fn run_io(chain: &mut EffectChain) -> (Vec<f32>, Vec<f32>, Vec<[Vec<f32>; 2]>) {
    let (guitar, bass) = (vec![1.0f32; 300], vec![0.25f32; 300]);
    let inputs: [&[f32]; 2] = [&guitar, &bass];
    let mut sends: Vec<[Vec<f32>; 2]> = (0..MAX_SENDS)
        .map(|_| [vec![0.0; 300], vec![0.0; 300]])
        .collect();
    let (mut left, mut right) = (guitar.clone(), vec![0.0; 300]);
    let mut io = ChainIo::new(&inputs, &mut sends);
    for (k, (l, r)) in left.chunks_mut(64).zip(right.chunks_mut(64)).enumerate() {
        io.part(k * 64, l.len(), 1.0, 1.0);
        chain.process_io(l, r, &mut io);
    }
    (left, right, sends)
}

#[test]
fn returns_replace_the_signal_and_sends_copy_it() {
    let host = Lv2Host::demo();
    // Cabinet 10 at -6 dB, sent to send 2 by block 11; input 2 brought
    // in by block 12 before cabinet 20
    let spec = ChainSpec {
        nodes: vec![
            cab(10),
            route(11, scanner::SEND_URI),
            route(12, scanner::RETURN_URI),
            cab(20),
        ],
        params: HashMap::from([
            (10, vec![20.0 * 0.5f32.log10()]),
            (11, vec![1.0, 0.0]),
            (12, vec![1.0, 0.0, 100.0]),
        ]),
        ..Default::default()
    };
    let (mut chain, errors) = EffectChain::build(&spec, &host, 48000.0, 64);
    assert!(errors.is_empty(), "{errors:?}");
    let (left, right, sends) = run_io(&mut chain);
    assert!(
        settles_at(&left, 0.25) && settles_at(&right, 0.25),
        "{}",
        left[299]
    );
    let [send_l, send_r] = &sends[1];
    assert!(
        settles_at(send_l, 0.5) && settles_at(send_r, 0.5),
        "{}",
        send_l[299]
    );
    assert!(sends[0].iter().flatten().all(|&s| s == 0.0));

    // Without the inputs (tuner muting), a return is silent
    let (mut left, mut right) = (vec![1.0; 300], vec![0.0; 300]);
    chain.process(&mut left, &mut right);
    assert!(settles_at(&left, 0.0));

    // Half mix blends the input in; a bypassed return lets the signal
    // through and a bypassed send stops sending
    chain.apply(&ChainCommand::SetParameter {
        instance_id: 12,
        index: scanner::ret::MIX,
        value: 50.0,
    });
    chain.apply(&ChainCommand::SetEnabled {
        instance_id: 11,
        enabled: false,
    });
    // 10 ms ramps: settled by the second run
    run_io(&mut chain);
    let (left, _, sends) = run_io(&mut chain);
    assert!(settles_at(&left, 0.375), "{}", left[299]);
    assert!(sends[1][0][299] == 0.0);
    chain.apply(&ChainCommand::SetEnabled {
        instance_id: 12,
        enabled: false,
    });
    run_io(&mut chain);
    let (left, _, _) = run_io(&mut chain);
    assert!(settles_at(&left, 0.5), "{}", left[299]);
}

#[test]
fn a_send_fades_out_before_changing_bus() {
    let host = Lv2Host::demo();
    let spec = ChainSpec {
        nodes: vec![route(1, scanner::SEND_URI)],
        ..Default::default()
    };
    let (mut chain, _) = EffectChain::build(&spec, &host, 48000.0, 64);
    let (_, _, sends) = run_io(&mut chain);
    assert!(settles_at(&sends[0][0], 1.0));
    chain.apply(&ChainCommand::SetParameter {
        instance_id: 1,
        index: scanner::send::BUS,
        value: 2.0,
    });
    // 10 ms at 48 kHz: the old bus fades out over the first 480
    // samples, then the new one fades in
    let mut faded = Vec::new();
    for _ in 0..6 {
        let (_, _, sends) = run_io(&mut chain);
        faded.push((sends[0][0][299], sends[2][0][299]));
    }
    assert!(faded[0].0 < 1.0 && faded[0].1 == 0.0, "{faded:?}");
    assert_eq!(*faded.last().unwrap(), (0.0, 1.0));
    assert_eq!(MAX_SENDS, sends.len());
}

#[test]
fn lr_split_sends_each_branch_to_its_side() {
    let host = Lv2Host::demo();
    let spec = lr_split(vec![cab(10)], vec![], true);
    let (mut chain, errors) = EffectChain::build(&spec, &host, 48000.0, 64);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(chain.is_stereo());
    let (left, right) = run(&mut chain, 1.0);
    assert!(settles_at(&left, 0.5), "{}", left[299]);
    assert!(settles_at(&right, 1.0), "{}", right[299]);

    // A block after it processes each side on its own
    let spec = lr_split(vec![cab(10)], vec![cab(20)], true);
    let (mut chain, _) = EffectChain::build(&spec, &host, 48000.0, 64);
    let (left, right) = run(&mut chain, 1.0);
    assert!(settles_at(&left, 0.5) && settles_at(&right, 1.0));

    // In mono mode both sides are summed
    let spec = lr_split(vec![cab(10)], vec![cab(20)], false);
    let (mut chain, _) = EffectChain::build(&spec, &host, 48000.0, 64);
    assert!(!chain.is_stereo());
    let (left, right) = run(&mut chain, 1.0);
    assert!(settles_at(&left, 0.75) && settles_at(&right, 0.75));
}

/// Left and right outputs once ramps are over
fn settled(chain: &mut EffectChain, value: f32) -> (f32, f32) {
    let (mut left, mut right) = (vec![value; 4096], vec![0.0; 4096]);
    chain.process(&mut left, &mut right);
    (left[4095], right[4095])
}

fn close(a: (f32, f32), b: (f32, f32)) -> bool {
    (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4
}

#[test]
fn pan_gains_keep_the_centre_at_full_level() {
    assert_eq!(pan_gains(0.0), (1.0, 1.0));
    assert_eq!(pan_gains(-1.0), (1.0, 0.0));
    assert_eq!(pan_gains(1.0), (0.0, 1.0));
    assert_eq!(pan_gains(0.5), (0.5, 1.0));
    assert_eq!(pan_gains(-3.0), (1.0, 0.0));
}

#[test]
fn mix_split_places_its_branches_with_pan() {
    let host = Lv2Host::demo();
    // Top branch at -6 dB, bottom branch dry, mixed half and half
    let mix = |pan, stereo| split_spec(SplitType::Mix, 0.5, pan, vec![cab(10)], vec![], stereo);

    // Centred: same mono mix as before panning existed
    let (mut chain, _) = EffectChain::build(&mix([0.0; 2], true), &host, 48000.0, 64);
    assert!(!chain.is_stereo());
    assert!(close(settled(&mut chain, 1.0), (0.75, 0.75)));

    // Hard left / hard right: each branch on its side
    let (mut chain, _) = EffectChain::build(&mix([-1.0, 1.0], true), &host, 48000.0, 64);
    assert!(chain.is_stereo());
    assert!(close(settled(&mut chain, 1.0), (0.25, 0.5)));

    // Moved live without a rebuild
    assert!(chain.apply(&ChainCommand::SetSplitPan {
        instance_id: 1,
        pan: [-0.5, 0.5],
    }));
    settled(&mut chain, 1.0);
    assert!(close(settled(&mut chain, 1.0), (0.5, 0.625)));

    // Ignored in mono mode
    let (mut chain, _) = EffectChain::build(&mix([-1.0, 1.0], false), &host, 48000.0, 64);
    assert!(!chain.is_stereo());
    assert!(close(settled(&mut chain, 1.0), (0.75, 0.75)));

    // Mix fully on one branch: only that branch runs, still panned
    let spec = split_spec(
        SplitType::Mix,
        1.0,
        [-1.0, 0.0],
        vec![cab(10)],
        vec![],
        true,
    );
    let (mut chain, _) = EffectChain::build(&spec, &host, 48000.0, 64);
    assert!(close(settled(&mut chain, 1.0), (0.5, 0.0)));
}

#[test]
fn signal_map_follows_the_routing() {
    let host = Lv2Host::demo();
    // Mono up to the L/R split, stereo after it
    let spec = lr_split(vec![cab(10)], vec![cab(20)], true);
    let map = SignalMap::new(&spec, &host);
    assert!(!map.input(1) && map.output(1) && !map.branches(1));
    assert!(!map.input(10) && !map.output(10));
    assert!(map.input(20) && map.output(20) && map.chain_output());

    // All mono in mono mode
    let map = SignalMap::new(&lr_split(vec![cab(10)], vec![cab(20)], false), &host);
    assert!(!map.output(1) && !map.output(20) && !map.chain_output());

    // A panned mix outputs stereo, a centred one mono
    let panned = split_spec(
        SplitType::Mix,
        0.5,
        [-1.0, 1.0],
        vec![cab(10)],
        vec![],
        true,
    );
    assert!(SignalMap::new(&panned, &host).output(1));
    let centred = split_spec(SplitType::Mix, 0.5, [0.0; 2], vec![cab(10)], vec![], true);
    assert!(!SignalMap::new(&centred, &host).chain_output());
}

#[test]
fn bypassed_lr_split_plays_the_input_on_both_sides() {
    let host = Lv2Host::demo();
    let spec = lr_split(vec![cab(10)], vec![], true);
    let (mut chain, _) = EffectChain::build(&spec, &host, 48000.0, 64);
    assert!(chain.apply(&ChainCommand::SetEnabled {
        instance_id: 1,
        enabled: false
    }));
    let (left, right) = run(&mut chain, 0.3);
    assert!(settles_at(&left, 0.3) && settles_at(&right, 0.3));
}

#[test]
fn builds_nested_splits_and_applies_commands() {
    let host = Lv2Host::demo();
    let spec = ChainSpec {
        generation: 1,
        nodes: vec![
            plugin(0),
            split(1, SplitType::Ab),
            split(10, SplitType::Mix),
        ],
        params: HashMap::from([(0, vec![150.0, 0.5, 0.5])]),
        ..Default::default()
    };
    let (mut chain, errors) = EffectChain::build(&spec, &host, 48000.0, 64);
    assert!(errors.is_empty());
    assert_eq!(chain.len(), 3);

    // Passthrough demo plugins keep the signal intact, whatever the routing
    let (left, right) = run(&mut chain, 0.25);
    assert!(settles_at(&left, 0.25) && settles_at(&right, 0.25));

    assert!(chain.apply(&ChainCommand::SetSplitAb {
        instance_id: 1,
        select_a: false
    }));
    assert!(chain.apply(&ChainCommand::SetParameter {
        instance_id: 11,
        index: 0,
        value: 1.0
    }));
    assert!(chain.apply(&ChainCommand::SetEnabled {
        instance_id: 0,
        enabled: false
    }));
    assert!(!chain.apply(&ChainCommand::SetEnabled {
        instance_id: 99,
        enabled: false
    }));

    let (left, right) = run(&mut chain, 0.25);
    assert!(settles_at(&left, 0.25) && settles_at(&right, 0.25));
}

#[test]
fn unknown_plugins_are_reported_not_fatal() {
    let host = Lv2Host::demo();
    let mut missing = plugin(0);
    if let ChainNode::Plugin { uri, .. } = &mut missing {
        *uri = "urn:missing".to_string();
    }
    let spec = ChainSpec {
        nodes: vec![missing, plugin(1)],
        ..Default::default()
    };
    let (chain, errors) = EffectChain::build(&spec, &host, 48000.0, 64);
    assert_eq!(chain.len(), 1);
    assert_eq!(errors.len(), 1);
}

/// NAM blocks without a model: their tone stack filters, which keep
/// state from one sample to the next, so any sample processed out of
/// order or twice shows
#[cfg(feature = "nam")]
fn tone_block(id: usize) -> ChainNode {
    ChainNode::Plugin {
        instance_id: id,
        uri: scanner::NAM_URI.to_string(),
        enabled: true,
        num_inputs: 1,
        num_outputs: 1,
    }
}

#[cfg(feature = "nam")]
#[test]
fn several_cores_play_exactly_what_one_core_plays() {
    let host = Lv2Host::demo();
    let mix = |id, top, bottom| ChainNode::Split {
        instance_id: id,
        split_type: SplitType::Mix,
        enabled: true,
        top_chain: top,
        bottom_chain: bottom,
        ab_select_a: true,
        mix_ratio: 0.3,
        pan: [-0.5, 0.5],
        branch_inputs: [None; 2],
        num_inputs: 1,
        num_outputs: 2,
    };
    let nodes = vec![
        tone_block(1),
        tone_block(2),
        mix(
            3,
            vec![tone_block(4), cab(5)],
            vec![
                tone_block(6),
                mix(7, vec![tone_block(8)], vec![tone_block(9)]),
            ],
        ),
        tone_block(10),
        cab(11),
        tone_block(12),
    ];
    // Each block's bass, middle and treble set apart
    let params = (1..=12)
        .map(|id| {
            let mut values = vec![0.0; 10];
            values[5] = (id % 10) as f32;
            values[6] = ((id * 3) % 10) as f32;
            values[7] = ((id * 7) % 10) as f32;
            (id, values)
        })
        .collect();
    let spec = ChainSpec {
        nodes,
        params,
        stereo: true,
        ..Default::default()
    };
    let input: Vec<f32> = (0..128 * 40)
        .map(|i| 0.4 * ((i as f32 * 0.031).sin() + (i as f32 * 0.17).sin() * 0.5))
        .collect();
    let play = |cores: bool| {
        let (mut chain, errors) = EffectChain::build(&spec, &host, 48000.0, 128);
        assert!(errors.is_empty(), "{errors:?}");
        let (mut left, mut right) = (input.clone(), vec![0.0; input.len()]);
        for (l, r) in left.chunks_mut(128).zip(right.chunks_mut(128)) {
            if cores {
                no_io(|io| chain.process_io(l, r, io));
            } else {
                // The nodes one after the other, as before the cores
                no_io(|io| process_nodes(&mut chain.nodes, l, r, io));
                if !chain.stereo_out {
                    r.copy_from_slice(l);
                }
            }
        }
        (left, right)
    };
    let one = play(false);
    dsp_pool::start(3);
    // Every period on as many cores as there are
    set_stage_load(0.0);
    let before = dsp_pool::jobs_run();
    let several = play(true);
    assert!(dsp_pool::jobs_run() > before);
    assert_eq!(one.0, several.0);
    assert_eq!(one.1, several.1);
    set_stage_load(0.25);
}

#[test]
fn stages_take_about_the_same_time() {
    let bounds = partition(&[1.0, 1.0, 1.0, 1.0], 2);
    assert_eq!(&bounds[..3], &[0, 2, 4]);
    // A heavy block alone on its core
    let bounds = partition(&[0.1, 5.0, 0.1, 0.1, 0.1], 2);
    assert_eq!(&bounds[..3], &[0, 2, 5]);
    let bounds = partition(&[5.0, 0.1, 0.1, 0.1], 2);
    assert_eq!(&bounds[..3], &[0, 1, 4]);
    // Every stage gets a node, even with no time measured yet
    let bounds = partition(&[0.0; 4], 4);
    assert_eq!(&bounds[..5], &[0, 1, 2, 3, 4]);
    let bounds = partition(&[0.0, 0.0, 9.0], 3);
    assert_eq!(&bounds[..4], &[0, 1, 2, 3]);
}

/// The plugin of `chain` with `instance_id` (at the top level)
fn plugin_proc(chain: &mut EffectChain, instance_id: usize) -> &mut PluginProc {
    chain
        .nodes
        .iter_mut()
        .find_map(|node| match node {
            ProcNode::Plugin(p) if p.left.instance_id == instance_id => Some(&mut **p),
            _ => None,
        })
        .expect("plugin in the chain")
}

fn trip_of(instance_id: usize) -> u8 {
    crate::plugins::guard::GuardBoard::global()
        .slot(instance_id)
        .load(Ordering::Acquire)
}

#[test]
fn a_slow_plugin_is_switched_off_and_can_be_switched_back_on() {
    // A 100 ms period (100 frames at 1 kHz) and a plugin taking 55 ms
    // of it: heavy, but far from missing the deadline on its own
    use crate::plugins::guard::{GRACE_SECONDS, LOAD_RULES};
    const ID: usize = 9101;
    const FRAMES: usize = 100;
    let host = Lv2Host::demo();
    let spec = ChainSpec {
        nodes: vec![plugin(ID), plugin(ID + 1)],
        ..Default::default()
    };
    let (mut chain, errors) = EffectChain::build(&spec, &host, 1000.0, FRAMES);
    assert!(errors.is_empty());
    plugin_proc(&mut chain, ID).cost = std::time::Duration::from_millis(55);
    let period = |chain: &mut EffectChain| {
        let (mut l, mut r) = (vec![0.5; FRAMES], vec![0.0; FRAMES]);
        chain.process(&mut l, &mut r);
        l
    };

    // Cut after the grace time and the heavy time (0.5 s), not before
    let heavy = LOAD_RULES[0].1.limit;
    let periods = ((GRACE_SECONDS + heavy) * 10.0).round() as usize;
    for _ in 0..periods - 1 {
        period(&mut chain);
    }
    assert_eq!(trip_of(ID), 0);
    for _ in 0..3 {
        period(&mut chain);
    }
    assert_eq!(trip_of(ID), Trip::Cpu as u8);
    let slow = plugin_proc(&mut chain, ID);
    assert!(slow.guard.tripped());
    assert!(slow.instances().all(|i| i.is_bypassed()));
    // Only that plugin
    assert!(!plugin_proc(&mut chain, ID + 1)
        .instances()
        .any(|i| i.is_bypassed()));
    assert_eq!(trip_of(ID + 1), 0);
    // Bypassed, the signal goes through
    assert!(period(&mut chain).iter().all(|&s| s == 0.5));

    // Switched back on by the user: re-armed
    assert!(chain.apply(&ChainCommand::SetEnabled {
        instance_id: ID,
        enabled: true
    }));
    let slow = plugin_proc(&mut chain, ID);
    assert!(!slow.guard.tripped());
    assert!(!slow.instances().any(|i| i.is_bypassed()));
    assert_eq!(trip_of(ID), 0);
}

#[test]
fn a_plugin_putting_out_nan_is_silenced_then_switched_off() {
    const ID: usize = 9201;
    let host = Lv2Host::demo();
    let spec = ChainSpec {
        nodes: vec![plugin(ID)],
        ..Default::default()
    };
    let (mut chain, _) = EffectChain::build(&spec, &host, 48000.0, 64);
    // The passthrough demo plugin puts out what it gets
    let nan = |chain: &mut EffectChain| {
        let (mut l, mut r) = (vec![f32::NAN; 64], vec![0.0; 64]);
        chain.process(&mut l, &mut r);
        (l, r)
    };
    let (l, r) = nan(&mut chain);
    assert!(l.iter().chain(&r).all(|&s| s == 0.0), "silenced");
    assert_eq!(trip_of(ID), 0);
    nan(&mut chain);
    nan(&mut chain);
    assert_eq!(trip_of(ID), Trip::NonFinite as u8);
    assert!(plugin_proc(&mut chain, ID)
        .instances()
        .all(|i| i.is_bypassed()));
}

fn space(id: usize) -> ChainNode {
    ChainNode::Plugin {
        instance_id: id,
        uri: scanner::IR_SPACE_URI.to_string(),
        enabled: true,
        num_inputs: 1,
        num_outputs: 1,
    }
}

fn bypassed(chain: &mut EffectChain, id: usize) -> bool {
    plugin_proc(chain, id).instances().all(|i| i.is_bypassed())
}

#[test]
fn a_spilling_chain_keeps_only_its_tails_and_what_follows_them() {
    let host = Lv2Host::demo();
    let spec = |trails: HashMap<usize, bool>| ChainSpec {
        nodes: vec![cab(0), space(1), cab(2)],
        trails,
        ..Default::default()
    };
    let (mut chain, errors) = EffectChain::build(&spec(HashMap::new()), &host, 48000.0, 64);
    assert!(errors.is_empty());
    assert!(chain.can_spill());
    chain.spill();
    // Before the space: silence only, off; the space rings out; the
    // cabinet after it keeps shaping its tail
    assert!(bypassed(&mut chain, 0));
    assert!(bypassed(&mut chain, 1));
    assert!(!bypassed(&mut chain, 2));
    assert!(!chain.tails_over());
    // The space has nothing in it: quiet for 0.5 s, it is over
    for _ in 0..48000 / 2 / 64 + 2 {
        run(&mut chain, 0.0);
    }
    assert!(chain.tails_over());

    // Its trails off, it has no tail to spill
    let (chain, _) = EffectChain::build(&spec(HashMap::from([(1, false)])), &host, 48000.0, 64);
    assert!(!chain.can_spill());
}

#[test]
fn trails_are_set_from_the_spec_and_live() {
    const ID: usize = 9203;
    let host = Lv2Host::demo();
    let spec = ChainSpec {
        nodes: vec![ChainNode::Plugin {
            instance_id: ID,
            uri: "urn:pedalboard:demo:reverb".to_string(),
            enabled: true,
            num_inputs: 1,
            num_outputs: 1,
        }],
        trails: HashMap::from([(ID, false)]),
        ..Default::default()
    };
    let (mut chain, _) = EffectChain::build(&spec, &host, 48000.0, 64);
    assert!(!plugin_proc(&mut chain, ID).left.has_trails());
    assert!(chain.apply(&ChainCommand::SetTrails {
        instance_id: ID,
        trails: true
    }));
    assert!(plugin_proc(&mut chain, ID).left.has_trails());
}

#[test]
fn a_plugin_switched_off_by_the_guard_stays_off_when_the_ui_follows() {
    // A reverb (with trails) gone bad: the UI then bypasses the block
    // too, which must not start its tail again
    const ID: usize = 9202;
    let host = Lv2Host::demo();
    let spec = ChainSpec {
        nodes: vec![ChainNode::Plugin {
            instance_id: ID,
            uri: "urn:pedalboard:demo:reverb".to_string(),
            enabled: true,
            num_inputs: 1,
            num_outputs: 1,
        }],
        ..Default::default()
    };
    let (mut chain, _) = EffectChain::build(&spec, &host, 48000.0, 64);
    assert!(plugin_proc(&mut chain, ID).left.has_trails());
    for _ in 0..3 {
        let (mut l, mut r) = (vec![f32::NAN; 64], vec![0.0; 64]);
        chain.process(&mut l, &mut r);
    }
    assert_eq!(trip_of(ID), Trip::NonFinite as u8);
    assert!(plugin_proc(&mut chain, ID).instances().all(|i| i.is_idle()));
    assert!(chain.apply(&ChainCommand::SetEnabled {
        instance_id: ID,
        enabled: false
    }));
    assert!(plugin_proc(&mut chain, ID).instances().all(|i| i.is_idle()));
    // Switched on again: it runs
    assert!(chain.apply(&ChainCommand::SetEnabled {
        instance_id: ID,
        enabled: true
    }));
    assert!(!plugin_proc(&mut chain, ID).left.is_idle());
}

// Latency compensation

/// Lookahead block (demo): late by its first control, 48 frames by default
fn late(id: usize) -> ChainNode {
    route(id, scanner::DEMO_LOOKAHEAD_URI)
}

fn split_of(split_type: SplitType, top: Vec<ChainNode>, bottom: Vec<ChainNode>) -> ChainNode {
    ChainNode::Split {
        instance_id: 1,
        split_type,
        enabled: true,
        top_chain: top,
        bottom_chain: bottom,
        ab_select_a: true,
        mix_ratio: 0.5,
        pan: [-1.0, 1.0],
        branch_inputs: [None; 2],
        num_inputs: 1,
        num_outputs: 2,
    }
}

fn build_latent(nodes: Vec<ChainNode>, stereo: bool) -> EffectChain {
    let host = Lv2Host::demo();
    let spec = ChainSpec {
        nodes,
        stereo,
        ..Default::default()
    };
    let (chain, errors) = EffectChain::build(&spec, &host, 48000.0, 64);
    assert!(errors.is_empty(), "{errors:?}");
    chain
}

/// Let gains settle, then send an impulse; returns both outputs from
/// the impulse on
fn impulse(chain: &mut EffectChain, len: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut l, mut r) = (vec![0.0; 2048], vec![0.0; 2048]);
    chain.process(&mut l, &mut r);
    let (mut l, mut r) = (vec![0.0; len], vec![0.0; len]);
    l[0] = 1.0;
    chain.process(&mut l, &mut r);
    (l, r)
}

/// The one frame carrying the impulse: every other one is silent
fn arrival(buffer: &[f32]) -> Option<usize> {
    let loud: Vec<usize> = (0..buffer.len())
        .filter(|&i| buffer[i].abs() > 1e-6)
        .collect();
    match loud[..] {
        [only] => Some(only),
        _ => None,
    }
}

#[test]
fn mix_split_branches_arrive_together() {
    // A 48-frame block on the top branch only: the bottom (dry) branch
    // is delayed to meet it, so no comb filtering
    let mut chain = build_latent(
        vec![split_of(SplitType::Mix, vec![late(10)], vec![])],
        false,
    );
    assert_eq!(chain.latency(), 48);
    let (l, _) = impulse(&mut chain, 512);
    assert_eq!(arrival(&l), Some(48), "{:?}", &l[..64]);
}

#[test]
fn lr_split_sides_arrive_together() {
    // 48 frames on the left side, 200 on the right side
    let mut chain = build_latent(
        vec![split_of(SplitType::Lr, vec![late(10)], vec![late(20)])],
        true,
    );
    chain.apply(&ChainCommand::SetParameter {
        instance_id: 20,
        index: 0,
        value: 200.0,
    });
    let _ = impulse(&mut chain, 4800);
    assert_eq!(chain.latency(), 200);
    let (l, r) = impulse(&mut chain, 512);
    assert_eq!(arrival(&l), Some(200));
    assert_eq!(arrival(&r), Some(200));
}

#[test]
fn a_latency_change_is_click_free_and_realigns() {
    let mut chain = build_latent(
        vec![split_of(SplitType::Mix, vec![late(10)], vec![])],
        false,
    );
    let rate = 48_000.0;
    let sine = |i: usize| 0.5 * (i as f32 * 2.0 * std::f32::consts::PI * 220.0 / rate).sin();
    let mut last: Option<f32> = None;
    let mut jump = 0.0f32;
    for block in 0..150 {
        if block == 40 {
            chain.apply(&ChainCommand::SetParameter {
                instance_id: 10,
                index: 0,
                value: 480.0,
            });
        }
        let mut l: Vec<f32> = (0..64).map(|i| sine(block * 64 + i)).collect();
        let mut r = vec![0.0; 64];
        chain.process(&mut l, &mut r);
        for &s in &l {
            if let Some(before) = last {
                if block > 2 {
                    jump = jump.max((s - before).abs());
                }
            }
            last = Some(s);
        }
    }
    // A 220 Hz sine at 0.5 moves by 0.015 a frame at most
    assert!(jump < 0.03, "largest step {jump}");
    assert_eq!(chain.latency(), 480);
    let (l, _) = impulse(&mut chain, 1024);
    assert_eq!(arrival(&l), Some(480));
}

#[test]
fn a_late_block_starts_at_the_latency_of_its_settings() {
    // Saved 200 frames late (as a plugin whose mode sets its latency):
    // the block is settled with its settings, not its defaults (48), so
    // the very first sound is aligned, without a crossfade from 48
    let host = Lv2Host::demo();
    let spec = ChainSpec {
        nodes: vec![split_of(SplitType::Mix, vec![late(10)], vec![])],
        params: HashMap::from([(10, vec![200.0])]),
        ..Default::default()
    };
    let (mut chain, errors) = EffectChain::build(&spec, &host, 48000.0, 512);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(chain.latency(), 200);
    let (mut l, mut r) = (vec![0.0; 512], vec![0.0; 512]);
    l[0] = 1.0;
    chain.process(&mut l, &mut r);
    assert_eq!(arrival(&l), Some(200), "{:?}", &l[..256]);
}

#[test]
fn a_latency_change_keeps_the_branches_aligned_while_it_fades() {
    // A block switching between 0 and 240 frames while playing (a flanger
    // going to thru-zero and back) reports the new latency from the run
    // its own crossfade starts in: the other branch's delay fades with
    // it, so the two sides of an L/R split never drift apart
    let mut chain = build_latent(vec![split_of(SplitType::Lr, vec![late(10)], vec![])], true);
    let rate = 48_000.0;
    let sine = |i: usize| 0.5 * (i as f32 * 2.0 * std::f32::consts::PI * 300.0 / rate).sin();
    let mut worst = 0.0f32;
    for block in 0..200 {
        let latency = match block {
            0..40 => 0.0,
            40..120 => 240.0,
            _ => 0.0,
        };
        chain.apply(&ChainCommand::SetParameter {
            instance_id: 10,
            index: 0,
            value: latency,
        });
        let mut l: Vec<f32> = (0..64).map(|i| sine(block * 64 + i)).collect();
        let mut r = l.clone();
        chain.process(&mut l, &mut r);
        for (a, b) in l.iter().zip(&r) {
            worst = worst.max((a - b).abs());
        }
    }
    assert!(worst < 1e-6, "sides apart by {worst}");
}

#[test]
fn ab_switching_keeps_the_timing() {
    // A is late, B is not: B waits as long as A, so switching never
    // shifts the sound
    let mut chain = build_latent(
        vec![split_of(SplitType::Ab, vec![late(10)], vec![cab(20)])],
        false,
    );
    let (l, _) = impulse(&mut chain, 512);
    assert_eq!(arrival(&l), Some(48));
    chain.apply(&ChainCommand::SetSplitAb {
        instance_id: 1,
        select_a: false,
    });
    let (l, _) = impulse(&mut chain, 512);
    assert_eq!(arrival(&l), Some(48));
    chain.apply(&ChainCommand::SetSplitAb {
        instance_id: 1,
        select_a: true,
    });
    let (l, _) = impulse(&mut chain, 512);
    assert_eq!(arrival(&l), Some(48));
}

#[test]
fn a_bypassed_late_block_keeps_its_latency() {
    let mut chain = build_latent(vec![late(10), cab(20)], false);
    let (l, _) = impulse(&mut chain, 512);
    assert_eq!(arrival(&l), Some(48));
    chain.apply(&ChainCommand::SetEnabled {
        instance_id: 10,
        enabled: false,
    });
    let (l, _) = impulse(&mut chain, 512);
    assert_eq!(arrival(&l), Some(48));
    assert_eq!(chain.latency(), 48);
}

#[test]
fn a_return_meets_the_late_signal() {
    // Input 2 joins the chain after a 48-frame block: it is delayed
    // by as much
    let host = Lv2Host::demo();
    let spec = ChainSpec {
        nodes: vec![late(10), route(12, scanner::RETURN_URI)],
        params: HashMap::from([(12, vec![1.0, 0.0, 100.0])]),
        ..Default::default()
    };
    let (mut chain, errors) = EffectChain::build(&spec, &host, 48000.0, 64);
    assert!(errors.is_empty(), "{errors:?}");
    let mut sends: Vec<[Vec<f32>; 2]> = (0..MAX_SENDS)
        .map(|_| [vec![0.0; 64], vec![0.0; 64]])
        .collect();
    let silent = [0.0f32; 64];
    let mut out = Vec::new();
    for block in 0..40 {
        let mut bass = [0.0f32; 64];
        if block == 32 {
            bass[0] = 1.0;
        }
        let inputs: [&[f32]; 2] = [&silent, &bass];
        let mut io = ChainIo::new(&inputs, &mut sends);
        io.part(0, 64, 1.0, 1.0);
        let (mut l, mut r) = ([0.0f32; 64], [0.0f32; 64]);
        chain.process_io(&mut l, &mut r, &mut io);
        if block >= 32 {
            out.extend_from_slice(&l);
        }
    }
    assert_eq!(arrival(&out), Some(48));
}

#[test]
fn sends_report_their_latency() {
    let host = Lv2Host::demo();
    let spec = ChainSpec {
        nodes: vec![late(10), route(11, scanner::SEND_URI)],
        params: HashMap::from([(11, vec![1.0, 0.0])]),
        ..Default::default()
    };
    let (mut chain, errors) = EffectChain::build(&spec, &host, 48000.0, 64);
    assert!(errors.is_empty(), "{errors:?}");
    let _ = run_io(&mut chain);
    let sends = chain.effects_latency().sends;
    assert_eq!(sends[1], Some((48, 48)), "{sends:?}");
    assert_eq!(sends[0], None);
}

#[test]
fn chains_without_late_blocks_are_unchanged() {
    // An older preset: no delay line anywhere, and no latency
    let mut chain = build_latent(
        vec![
            split_of(SplitType::Mix, vec![cab(10)], vec![]),
            split_of(SplitType::Lr, vec![plugin(20)], vec![cab(30)]),
            cab(40),
        ],
        true,
    );
    assert_eq!(chain.latency(), 0);
    for node in &chain.nodes {
        if let ProcNode::Split(split) = node {
            assert!(split.compensation.is_none());
        }
    }
    let (l, _) = impulse(&mut chain, 64);
    assert!(l[0].abs() > 1e-3, "{:?}", &l[..4]);
    assert_eq!(chain.latency(), 0);
}

/// A split whose branches take `inputs` (None: the split's signal)
fn fed_split(
    split_type: SplitType,
    top: Vec<ChainNode>,
    bottom: Vec<ChainNode>,
    inputs: [Option<usize>; 2],
    select_a: bool,
) -> ChainNode {
    ChainNode::Split {
        instance_id: 1,
        split_type,
        enabled: true,
        top_chain: top,
        bottom_chain: bottom,
        ab_select_a: select_a,
        mix_ratio: 0.5,
        pan: [0.0; 2],
        branch_inputs: inputs,
        num_inputs: 1,
        num_outputs: 2,
    }
}

fn build_fed(nodes: Vec<ChainNode>, stereo: bool) -> EffectChain {
    let spec = ChainSpec {
        nodes,
        // -6 dB on the cabinet of the top branch
        params: HashMap::from([(10, vec![20.0 * 0.5f32.log10()])]),
        stereo,
        ..Default::default()
    };
    let (chain, errors) = EffectChain::build(&spec, &Lv2Host::demo(), 48000.0, 64);
    assert!(errors.is_empty(), "{errors:?}");
    chain
}

#[test]
fn a_branch_fed_by_input_2_plays_input_2() {
    // Guitar (input 1, 1.0) on the top branch through a -6 dB cabinet,
    // bass (input 2, 0.25) on the bottom branch: one per side
    let mut chain = build_fed(
        vec![fed_split(
            SplitType::Lr,
            vec![cab(10)],
            vec![],
            [None, Some(1)],
            true,
        )],
        true,
    );
    let (left, right, _) = run_io(&mut chain);
    assert!(settles_at(&left, 0.5), "{}", left[299]);
    assert!(settles_at(&right, 0.25), "{}", right[299]);

    // A/B on B: only the bass, whatever plays into the chain
    let mut chain = build_fed(
        vec![fed_split(
            SplitType::Ab,
            vec![cab(10)],
            vec![],
            [None, Some(1)],
            false,
        )],
        true,
    );
    let (left, right, _) = run_io(&mut chain);
    assert!(
        settles_at(&left, 0.25) && settles_at(&right, 0.25),
        "{}",
        left[299]
    );

    // Mix: both players blended, the top branch fed by input 2 too
    let mut chain = build_fed(
        vec![fed_split(
            SplitType::Mix,
            vec![cab(10)],
            vec![],
            [Some(1), Some(0)],
            true,
        )],
        false,
    );
    let (left, _, _) = run_io(&mut chain);
    assert!(settles_at(&left, 0.5 * 0.125 + 0.5), "{}", left[299]);
}

#[test]
fn a_branch_fed_by_a_missing_input_is_silent() {
    let mut chain = build_fed(
        vec![fed_split(
            SplitType::Lr,
            vec![cab(10)],
            vec![],
            [None, Some(5)],
            true,
        )],
        true,
    );
    let (left, right, _) = run_io(&mut chain);
    assert!(
        settles_at(&left, 0.5) && settles_at(&right, 0.0),
        "{}",
        right[299]
    );
    // Without inputs at all (the tuner muting), too
    let (left, right) = run(&mut chain, 1.0);
    assert!(settles_at(&left, 0.5) && settles_at(&right, 0.0));
}

#[test]
fn changing_the_input_of_a_branch_fades_out_and_in() {
    let mut chain = build_fed(
        vec![fed_split(SplitType::Lr, vec![], vec![], [None, None], true)],
        true,
    );
    let (_, right, _) = run_io(&mut chain);
    assert!(settles_at(&right, 1.0));
    chain.apply(&ChainCommand::SetSplitInput {
        instance_id: 1,
        branch: 1,
        input: Some(1),
    });
    let mut played = Vec::new();
    for _ in 0..6 {
        let (_, right, _) = run_io(&mut chain);
        played.extend(right);
    }
    // 10 ms down to silence, then up to the bass: no jump on the way
    let steps = played.windows(2).map(|w| (w[1] - w[0]).abs());
    assert!(steps.fold(0.0f32, f32::max) < 0.01);
    assert!(played.contains(&0.0));
    assert!(settles_at(&played[played.len() - 300..], 0.25));
    // And back to the chain
    chain.apply(&ChainCommand::SetSplitInput {
        instance_id: 1,
        branch: 1,
        input: None,
    });
    for _ in 0..6 {
        run_io(&mut chain);
    }
    let (_, right, _) = run_io(&mut chain);
    assert!(settles_at(&right, 1.0));
}

#[test]
fn a_branch_fed_by_an_input_is_not_late_by_the_blocks_before_the_split() {
    // A 48-frame block before the split: the guitar on branch A is late by
    // it, the bass on branch B is not
    let mut chain = build_fed(
        vec![
            late(20),
            fed_split(SplitType::Ab, vec![], vec![], [None, Some(1)], false),
        ],
        false,
    );
    let mut sends: Vec<[Vec<f32>; 2]> = (0..MAX_SENDS)
        .map(|_| [vec![0.0; 64], vec![0.0; 64]])
        .collect();
    let silent = [0.0f32; 64];
    let mut out = Vec::new();
    for block in 0..40 {
        let mut bass = [0.0f32; 64];
        if block == 32 {
            bass[0] = 1.0;
        }
        let inputs: [&[f32]; 2] = [&silent, &bass];
        let mut io = ChainIo::new(&inputs, &mut sends);
        io.part(0, 64, 1.0, 1.0);
        let (mut l, mut r) = ([0.0f32; 64], [0.0f32; 64]);
        chain.process_io(&mut l, &mut r, &mut io);
        if block >= 32 {
            out.extend_from_slice(&l);
        }
    }
    assert_eq!(arrival(&out), Some(0));
}
