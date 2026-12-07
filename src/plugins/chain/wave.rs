//! Running the chain in stages across the DSP workers

use super::*;

/// Sub-blocks a period is cut into when the chain runs on several cores
pub(super) const WAVE_PARTS: usize = 8;

/// Smallest sub-block, in samples
pub(super) const WAVE_MIN: usize = 16;

/// The chain goes on one more core for each share of the period it takes
/// (f32 bits; see `set_stage_load`)
pub(super) static STAGE_LOAD: AtomicU32 = AtomicU32::new(0x3e80_0000); // 0.25

/// Share of the period a chain takes before it goes on one more core: low
/// spreads it early (a shorter callback, more cores busy), high keeps it
/// on fewer cores
pub fn set_stage_load(share: f32) {
    STAGE_LOAD.store(share.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

/// Most cores a chain ran on since `take_peak_cores`
pub(super) static PEAK_CORES: AtomicUsize = AtomicUsize::new(1);

/// Most cores a chain ran on since the last call (the resource monitor)
pub fn take_peak_cores() -> usize {
    PEAK_CORES.swap(1, Ordering::Relaxed)
}

/// Weight of the last period in the time a block takes (moving average)
pub(super) const COST_WEIGHT: f32 = 0.1;

/// Cut `costs` into `stages` runs of nodes taking about the same time:
/// stage k runs the nodes `bounds[k]..bounds[k + 1]`. `stages` must not
/// exceed the number of nodes
pub(super) fn partition(costs: &[f32], stages: usize) -> [usize; dsp_pool::MAX_WORKERS + 2] {
    let mut bounds = [0; dsp_pool::MAX_WORKERS + 2];
    let len = costs.len();
    let stages = stages.clamp(1, len.clamp(1, dsp_pool::MAX_WORKERS + 1));
    let target = costs.iter().sum::<f32>() / stages as f32;
    let mut k = 1;
    let mut done = 0.0;
    for (i, cost) in costs.iter().enumerate() {
        // Cut before the node that would end past its middle the share of
        // the stage, leaving a node for each stage after
        if k < stages
            && i > bounds[k - 1]
            && done + cost / 2.0 > target * k as f32
            && len - i >= stages - k
        {
            bounds[k] = i;
            k += 1;
        }
        done += cost;
    }
    while k < stages {
        bounds[k] = (bounds[k - 1] + 1).max(len.saturating_sub(stages - k));
        k += 1;
    }
    bounds[stages] = len;
    bounds
}

/// Most sub-blocks of a pipelined period (`WAVE_PARTS`, one more when the
/// period does not divide evenly)
const WAVE_BLOCKS: usize = WAVE_PARTS + 1;

/// Nodes of one stage, with their times
type StageNodes<'a> = Option<(&'a mut [ProcNode], &'a mut [f32])>;

/// One sub-block of the period: left and right
type SubBlock<'a> = Option<(&'a mut [f32], &'a mut [f32])>;

/// What the stages of a pipelined period share. Each stage owns its nodes,
/// and a sub-block is used by one stage at a time (the progress of the
/// stage before says when): the locks are never contended, each taken
/// with a single atomic operation, and nothing is allocated.
pub(super) struct Wave<'a> {
    pub(super) stages: [Mutex<StageNodes<'a>>; dsp_pool::MAX_WORKERS + 1],
    pub(super) blocks: [Mutex<SubBlock<'a>>; WAVE_BLOCKS],
    pub(super) part: usize,
    pub(super) inputs: &'a [&'a [f32]],
    pub(super) offset: usize,
    /// Where the music is at the start of the period
    pub(super) start: Option<Position>,
    /// Latency of the signal at the start of each stage
    pub(super) starts: [usize; dsp_pool::MAX_WORKERS + 1],
    /// Sub-blocks each stage has finished
    pub(super) progress: [AtomicUsize; dsp_pool::MAX_WORKERS + 1],
}

impl<'a> Wave<'a> {
    /// Cut `nodes` (and `spent`) at `bounds` into stages, and `l` / `r`
    /// into sub-blocks of `part` samples
    pub(super) fn new(
        mut nodes: &'a mut [ProcNode],
        mut spent: &'a mut [f32],
        bounds: &[usize],
        (l, r): (&'a mut [f32], &'a mut [f32]),
        part: usize,
        (inputs, offset, start): (&'a [&'a [f32]], usize, Option<Position>),
    ) -> Self {
        let stages = std::array::from_fn(|_| Mutex::new(None));
        let blocks = std::array::from_fn(|_| Mutex::new(None));
        let mut starts = [0; dsp_pool::MAX_WORKERS + 1];
        for (start, ends) in starts.iter_mut().zip(bounds.windows(2)).skip(1) {
            *start = nodes_latency(nodes.get(..ends[0]).unwrap_or_default());
        }
        let wave = Self {
            stages,
            blocks,
            part,
            inputs,
            offset,
            start,
            starts,
            progress: Default::default(),
        };
        for (slot, ends) in wave.stages.iter().zip(bounds.windows(2)) {
            let count = ends[1].saturating_sub(ends[0]);
            let all_nodes = std::mem::take(&mut nodes);
            let (stage_nodes, rest_nodes) = all_nodes.split_at_mut(count.min(all_nodes.len()));
            let all_spent = std::mem::take(&mut spent);
            let (stage_spent, rest_spent) = all_spent.split_at_mut(count.min(all_spent.len()));
            (nodes, spent) = (rest_nodes, rest_spent);
            *slot.locked() = Some((stage_nodes, stage_spent));
        }
        for (slot, block) in wave
            .blocks
            .iter()
            .zip(l.chunks_mut(part.max(1)).zip(r.chunks_mut(part.max(1))))
        {
            *slot.locked() = Some(block);
        }
        wave
    }

    /// Run stage `k` over every sub-block, each once the stage before is
    /// done with it
    pub(super) fn stage(&self, k: usize) {
        // However the stage ends (a plugin may panic), the stages after it
        // must not wait for it forever
        struct Finish<'a>(Option<&'a AtomicUsize>);
        impl Drop for Finish<'_> {
            fn drop(&mut self) {
                if let Some(progress) = self.0 {
                    progress.store(WAVE_BLOCKS, Ordering::Release);
                }
            }
        }
        let _finish = Finish(self.progress.get(k));
        let Some(stage) = self.stages.get(k) else {
            return;
        };
        let mut stage = stage.locked();
        let Some((nodes, spent)) = stage.as_mut() else {
            return;
        };
        for (j, block) in self.blocks.iter().enumerate() {
            if let Some(before) = k.checked_sub(1).and_then(|k| self.progress.get(k)) {
                dsp_pool::spin_until(|| before.load(Ordering::Acquire) > j);
            }
            // The stage before is done with this sub-block (its progress,
            // Acquire) and the stage after waits for ours
            if let Some((l, r)) = block.locked().as_mut() {
                let mut io = ChainIo {
                    inputs: self.inputs,
                    sends: &mut [],
                    offset: self.offset + j * self.part,
                    gain: 1.0,
                    gain_step: 0.0,
                    latency: self.starts.get(k).copied().unwrap_or(0),
                    send_mark: None,
                    start: self.start,
                };
                for (node, spent) in nodes.iter_mut().zip(spent.iter_mut()) {
                    let start = Instant::now();
                    node.process(l, r, &mut io);
                    *spent += start.elapsed().as_secs_f32();
                }
            }
            if let Some(progress) = self.progress.get(k) {
                progress.store(j + 1, Ordering::Release);
            }
        }
    }
}
