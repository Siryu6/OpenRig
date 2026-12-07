//! Split blocks: two branches, their latency compensation and mixing

use super::*;

pub(super) struct SplitProc {
    pub(super) instance_id: usize,
    split_type: SplitType,
    pub(super) enabled: bool,
    pub(super) select_a: bool,
    pub(super) mix: f32,
    /// Position of the top and bottom branches, and its ramped value
    pub(super) pan: [f32; 2],
    pan_now: [f32; 2],
    /// Current weight of the top branch, ramped towards `target()`
    top_gain: f32,
    step: f32,
    pub(super) top: Vec<ProcNode>,
    pub(super) bottom: Vec<ProcNode>,
    /// Stereo-ness of the input, of each branch output and of the output
    stereo_in: bool,
    top_stereo: bool,
    bottom_stereo: bool,
    stereo_out: bool,
    /// Branch buffers (left, right)
    top_buf: [Box<[f32]>; 2],
    bottom_buf: [Box<[f32]>; 2],
    /// The branch that may run on another core (see `Offload`)
    offload: Offload,
    /// Delay of the top and bottom branches (left, right), when a block
    /// in either can be late: the earlier branch waits for the later one
    pub(super) compensation: Option<Box<[[DelayLine; 2]; 2]>>,
    /// Branches that ran last period: one that did not has stale delays
    ran: [bool; 2],
}

/// What the chain spec sets on a split
pub(super) struct SplitSettings {
    pub(super) instance_id: usize,
    pub(super) split_type: SplitType,
    pub(super) enabled: bool,
    pub(super) select_a: bool,
    pub(super) mix: f32,
    pub(super) pan: [f32; 2],
}

/// Frames a run of blocks is late by
pub(super) fn nodes_latency(nodes: &[ProcNode]) -> usize {
    nodes.iter().map(ProcNode::latency).sum()
}

/// Frames each branch of a split waits for, to meet the other one.
/// Switched off, the input takes the top branch's place and waits as long
/// as the later branch, so the sound does not move in time.
fn branch_delays(top: &[ProcNode], bottom: &[ProcNode], enabled: bool) -> [usize; 2] {
    let branches = [nodes_latency(top), nodes_latency(bottom)];
    let latency = branches[0].max(branches[1]);
    if enabled {
        branches.map(|branch| latency - branch)
    } else {
        [latency, 0]
    }
}

/// True if a block in `nodes` can be late
pub(super) fn may_be_late(nodes: &[ProcNode]) -> bool {
    nodes.iter().any(|node| match node {
        ProcNode::Plugin(plugin) => plugin.left.reports_latency(),
        ProcNode::Split(split) => may_be_late(&split.top) || may_be_late(&split.bottom),
        ProcNode::Route(_) => false,
    })
}

/// Delay the output of `branch` (`r` when it is stereo) by `delay` frames,
/// to meet the other branch. A branch that did not run last period
/// (`fresh`) starts on silence rather than on its old sound.
fn compensate(
    lines: &mut Option<Box<[[DelayLine; 2]; 2]>>,
    branch: usize,
    fresh: bool,
    delay: usize,
    l: &mut [f32],
    r: Option<&mut [f32]>,
) {
    let Some([left, right]) = lines.as_deref_mut().and_then(|lines| lines.get_mut(branch)) else {
        return;
    };
    for line in [&mut *left, &mut *right] {
        if fresh {
            line.clear();
        }
        line.set(delay);
    }
    left.process(l);
    if let Some(r) = r {
        right.process(r);
    }
}

/// Which branch of a split runs on another core while the audio thread runs
/// the other one: one with plugins and without sends (the send buses are
/// the audio thread's), when the other branch has plugins too
#[derive(Debug, Clone, Copy, PartialEq)]
enum Offload {
    None,
    Top,
    Bottom,
}

impl Offload {
    fn choose(top: &[ProcNode], bottom: &[ProcNode]) -> Self {
        if !has_plugin(top) || !has_plugin(bottom) {
            Offload::None
        } else if !has_send(bottom) {
            Offload::Bottom
        } else if !has_send(top) {
            Offload::Top
        } else {
            Offload::None
        }
    }
}

fn has_plugin(nodes: &[ProcNode]) -> bool {
    nodes.iter().any(|node| match node {
        ProcNode::Plugin(_) => true,
        ProcNode::Split(split) => has_plugin(&split.top) || has_plugin(&split.bottom),
        ProcNode::Route(_) => false,
    })
}

pub(super) fn has_send(nodes: &[ProcNode]) -> bool {
    nodes.iter().any(|node| match node {
        ProcNode::Plugin(_) => false,
        ProcNode::Split(split) => has_send(&split.top) || has_send(&split.bottom),
        ProcNode::Route(route) => route.send,
    })
}

/// Process two branches, at the same time when one may go to another core
#[allow(clippy::too_many_arguments)]
fn process_branches(
    offload: Offload,
    io: &mut ChainIo,
    top: &mut [ProcNode],
    [tl, tr]: [&mut [f32]; 2],
    bottom: &mut [ProcNode],
    [bl, br]: [&mut [f32]; 2],
) {
    let (latency, mark) = (io.latency, io.send_mark);
    let mut other = io.without_sends();
    match offload {
        Offload::Bottom => {
            dsp_pool::join(
                || process_nodes(top, tl, tr, io),
                || process_nodes(bottom, bl, br, &mut other),
            );
        }
        Offload::Top => {
            dsp_pool::join(
                || process_nodes(bottom, bl, br, io),
                || process_nodes(top, tl, tr, &mut other),
            );
        }
        Offload::None => {
            process_nodes(top, tl, tr, io);
            // Each branch starts where the split does
            let top_mark = std::mem::replace(&mut io.send_mark, mark);
            io.latency = latency;
            process_nodes(bottom, bl, br, io);
            io.send_mark = io.send_mark.max(top_mark);
        }
    }
}

impl SplitProc {
    /// A split of the `top` and `bottom` branches (their blocks, and true
    /// when the branch ends in stereo), its ramps already at their targets
    pub(super) fn new(
        settings: SplitSettings,
        (top, top_stereo): (Vec<ProcNode>, bool),
        (bottom, bottom_stereo): (Vec<ProcNode>, bool),
        stereo_in: bool,
        stereo_out: bool,
        max_block: usize,
        sample_rate: f32,
    ) -> Self {
        let buffer = || vec![0.0; max_block].into_boxed_slice();
        // The blocks are settled: each branch starts at the delay of their
        // latency, and a change from there fades along with the block's own
        // (one asked for before the first period included)
        let compensation = (may_be_late(&top) || may_be_late(&bottom)).then(|| {
            let delays = branch_delays(&top, &bottom, settings.enabled);
            let line = |branch: usize| {
                let mut line = DelayLine::new(sample_rate);
                line.start_at(delays[branch]);
                line
            };
            Box::new([[line(0), line(0)], [line(1), line(1)]])
        });
        let mut split = Self {
            instance_id: settings.instance_id,
            split_type: settings.split_type,
            enabled: settings.enabled,
            select_a: settings.select_a,
            mix: settings.mix.clamp(0.0, 1.0),
            pan: settings.pan.map(|p| p.clamp(-1.0, 1.0)),
            pan_now: [0.0; 2],
            top_gain: 0.0,
            step: 1.0 / (sample_rate * SPLIT_RAMP_SECONDS).max(1.0),
            offload: Offload::choose(&top, &bottom),
            top,
            bottom,
            stereo_in,
            top_stereo,
            bottom_stereo,
            stereo_out,
            top_buf: [buffer(), buffer()],
            bottom_buf: [buffer(), buffer()],
            compensation,
            ran: [true; 2],
        };
        split.top_gain = split.target();
        split.pan_now = split.pan_target();
        split
    }

    pub(super) fn target(&self) -> f32 {
        match self.split_type {
            SplitType::Ab => {
                if self.select_a {
                    1.0
                } else {
                    0.0
                }
            }
            SplitType::Mix => self.mix,
            // In mono mode, L/R branches are summed equally
            SplitType::Lr => 0.5,
        }
    }

    /// Pan applied to the branches: only a Mix split with a stereo output
    /// places them
    pub(super) fn pan_target(&self) -> [f32; 2] {
        if self.split_type == SplitType::Mix && self.stereo_out {
            self.pan
        } else {
            [0.0; 2]
        }
    }

    /// True when the branches go to separate sides
    fn sides(&self) -> bool {
        self.split_type == SplitType::Lr && self.stereo_out
    }

    /// Frames the split is late by: as late as its later branch, from
    /// what their blocks last reported
    pub(super) fn latency(&self) -> usize {
        nodes_latency(&self.top).max(nodes_latency(&self.bottom))
    }

    /// Frames each branch waits for (see [`branch_delays`])
    fn delays(&self) -> [usize; 2] {
        branch_delays(&self.top, &self.bottom, self.enabled)
    }

    /// `l.len()` must not exceed the branch buffer size
    pub(super) fn process(&mut self, l: &mut [f32], r: &mut [f32], io: &mut ChainIo) {
        let ran = self.ran;
        if !self.enabled {
            let stereo = self.stereo_in.then_some(&mut *r);
            let [delay, _] = self.delays();
            compensate(&mut self.compensation, 0, !ran[0], delay, l, stereo);
            self.ran = [true, false];
            if self.stereo_out && !self.stereo_in {
                r.copy_from_slice(l);
            }
            return;
        }
        let n = l.len();
        if self.sides() {
            // Top branch to the left, bottom branch to the right: each
            // branch gets its side of the input, and is mixed to mono
            let [bl, br] = &mut self.bottom_buf;
            let (bl, br) = (&mut bl[..n], &mut br[..n]);
            bl.copy_from_slice(if self.stereo_in { r } else { l });
            let tr = &mut self.top_buf[1][..n];
            process_branches(
                self.offload,
                io,
                &mut self.top,
                [&mut *l, &mut *tr],
                &mut self.bottom,
                [&mut *bl, &mut *br],
            );
            let delays = branch_delays(&self.top, &self.bottom, true);
            let top_r = self.top_stereo.then_some(&mut *tr);
            compensate(&mut self.compensation, 0, !ran[0], delays[0], l, top_r);
            let bottom_r = self.bottom_stereo.then_some(&mut *br);
            compensate(&mut self.compensation, 1, !ran[1], delays[1], bl, bottom_r);
            self.ran = [true, true];
            if self.top_stereo {
                for (l, tr) in l.iter_mut().zip(tr.iter()) {
                    *l = (*l + tr) * 0.5;
                }
            }
            for (i, r) in r.iter_mut().enumerate() {
                *r = if self.bottom_stereo {
                    (bl[i] + br[i]) * 0.5
                } else {
                    bl[i]
                };
            }
            return;
        }

        let target = self.target();
        let pan_target = self.pan_target();
        if self.top_gain == target && (target == 1.0 || target == 0.0) {
            // Steady A/B state: only the selected branch is processed
            let (branch, branch_stereo, side) = if target == 1.0 {
                (&mut self.top, self.top_stereo, 0)
            } else {
                (&mut self.bottom, self.bottom_stereo, 1)
            };
            process_nodes(branch, l, r, io);
            let delay = self.delays()[side];
            let right = branch_stereo.then_some(&mut *r);
            compensate(&mut self.compensation, side, !ran[side], delay, l, right);
            self.ran = [side == 0, side == 1];
            if self.stereo_out && !branch_stereo {
                r.copy_from_slice(l);
            }
            if self.pan_now != pan_target || pan_target[side] != 0.0 {
                for (l, r) in l.iter_mut().zip(r.iter_mut()) {
                    for (now, target) in self.pan_now.iter_mut().zip(pan_target) {
                        ramp(now, target, self.step);
                    }
                    let (gl, gr) = pan_gains(self.pan_now[side]);
                    *l *= gl;
                    *r *= gr;
                }
            }
            return;
        }

        for [bl, br] in [&mut self.top_buf, &mut self.bottom_buf] {
            bl[..n].copy_from_slice(l);
            if self.stereo_in {
                br[..n].copy_from_slice(r);
            }
        }
        {
            let [tl, tr] = &mut self.top_buf;
            let [bl, br] = &mut self.bottom_buf;
            process_branches(
                self.offload,
                io,
                &mut self.top,
                [&mut tl[..n], &mut tr[..n]],
                &mut self.bottom,
                [&mut bl[..n], &mut br[..n]],
            );
        }
        let delays = self.delays();
        for (branch, ([bl, br], stereo)) in [
            (&mut self.top_buf, self.top_stereo),
            (&mut self.bottom_buf, self.bottom_stereo),
        ]
        .into_iter()
        .enumerate()
        {
            let right = stereo.then_some(&mut br[..n]);
            let (fresh, delay) = (!ran[branch], delays[branch]);
            compensate(
                &mut self.compensation,
                branch,
                fresh,
                delay,
                &mut bl[..n],
                right,
            );
        }
        self.ran = [true, true];

        let ([tl, tr], [bl, br]) = (&self.top_buf, &self.bottom_buf);
        for i in 0..n {
            ramp(&mut self.top_gain, target, self.step);
            for (now, target) in self.pan_now.iter_mut().zip(pan_target) {
                ramp(now, target, self.step);
            }
            let g = self.top_gain;
            let (top_l, top_r) = pan_gains(self.pan_now[0]);
            let (bottom_l, bottom_r) = pan_gains(self.pan_now[1]);
            l[i] = tl[i] * top_l * g + bl[i] * bottom_l * (1.0 - g);
            if self.stereo_out {
                let t = if self.top_stereo { tr[i] } else { tl[i] };
                let b = if self.bottom_stereo { br[i] } else { bl[i] };
                r[i] = t * top_r * g + b * bottom_r * (1.0 - g);
            }
        }
    }
}
