//! Where each block reads and writes: the signal map shown by the routing view

use super::*;

/// How a plugin runs on its input: once per side (dual mono) or not, and
/// whether its output is stereo
pub(super) fn plugin_routing(
    spec: &ChainSpec,
    host: &Lv2Host,
    uri: &str,
    instance_id: usize,
    stereo_in: bool,
) -> (bool, bool) {
    let file = spec.files.get(&instance_id).map(PathBuf::as_path);
    let scanner = host.scanner();
    let info = scanner.find_by_uri(uri);
    // Impulse responses run once per side on a stereo signal or with a
    // stereo file; mono LV2 plugins on a stereo signal. Neural models
    // never (too costly).
    let dual = spec.stereo
        && match scanner::file_block(uri).map(|b| b.kind) {
            Some(FileKind::ImpulseResponse) => {
                stereo_in
                    || file
                        .is_some_and(|f| crate::plugins::ir::ImpulseResponse::channel_count(f) > 1)
            }
            Some(_) => false,
            None => stereo_in && info.is_some_and(|info| info.audio_ports() == (1, 1)),
        };
    let outputs = info.map_or(1, |info| info.audio_ports().1);
    (dual, dual || stereo_in || (spec.stereo && outputs >= 2))
}

/// Mono or stereo signal around the blocks of a chain, as `EffectChain`
/// routes it
#[derive(Debug, Clone, Default)]
pub struct SignalMap {
    /// Stereo-ness of each plugin and split
    blocks: HashMap<usize, Signal>,
    output: bool,
}

/// True for a stereo signal
#[derive(Debug, Clone, Copy, Default)]
struct Signal {
    input: bool,
    output: bool,
    /// Split: signal entering its branches
    branches: bool,
}

impl SignalMap {
    pub fn new(spec: &ChainSpec, host: &Lv2Host) -> Self {
        let mut map = Self::default();
        map.output = map.walk(&spec.nodes, false, spec, host);
        map
    }

    fn walk(
        &mut self,
        nodes: &[ChainNode],
        mut stereo: bool,
        spec: &ChainSpec,
        host: &Lv2Host,
    ) -> bool {
        for node in nodes {
            let (id, out, branches) = match node {
                ChainNode::Plugin {
                    instance_id, uri, ..
                } => {
                    if host.scanner().find_by_uri(uri).is_none() {
                        continue; // skipped by the chain
                    }
                    let out = plugin_routing(spec, host, uri, *instance_id, stereo).1;
                    (*instance_id, out, false)
                }
                ChainNode::Split {
                    instance_id,
                    split_type,
                    top_chain,
                    bottom_chain,
                    pan,
                    ..
                } => {
                    let sides = spec.stereo && *split_type == SplitType::Lr;
                    let branch_in = stereo && !sides;
                    let top = self.walk(top_chain, branch_in, spec, host);
                    let bottom = self.walk(bottom_chain, branch_in, spec, host);
                    let panned = spec.stereo && is_panned(*split_type, *pan);
                    let out = sides || panned || stereo || top || bottom;
                    (*instance_id, out, branch_in)
                }
            };
            self.set(id, stereo, out, branches);
            stereo = out;
        }
        stereo
    }

    /// Record the signal around block `id` (`branches`: entering the
    /// branches of a split)
    pub fn set(&mut self, id: usize, input: bool, output: bool, branches: bool) {
        self.blocks.insert(
            id,
            Signal {
                input,
                output,
                branches,
            },
        );
    }

    /// True if the signal entering block `id` is stereo
    pub fn input(&self, id: usize) -> bool {
        self.blocks.get(&id).is_some_and(|b| b.input)
    }

    /// True if the signal leaving block `id` is stereo
    pub fn output(&self, id: usize) -> bool {
        self.blocks.get(&id).is_some_and(|b| b.output)
    }

    /// True if the signal entering the branches of split `id` is stereo
    pub fn branches(&self, id: usize) -> bool {
        self.blocks.get(&id).is_some_and(|b| b.branches)
    }

    pub fn set_chain_output(&mut self, stereo: bool) {
        self.output = stereo;
    }

    /// True if the chain output is stereo
    pub fn chain_output(&self) -> bool {
        self.output
    }
}
