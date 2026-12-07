//! Send and return blocks

use super::*;

/// A send or return block
pub(super) struct RouteProc {
    pub(super) instance_id: usize,
    pub(super) send: bool,
    /// Send bus or input (0 = the first)
    pub(super) port: usize,
    /// Port chosen while the old one fades out
    pub(super) next_port: Option<usize>,
    pub(super) enabled: bool,
    /// Level (linear) and return mix (0..1), with their ramped values
    pub(super) level: f32,
    pub(super) mix: f32,
    pub(super) level_now: f32,
    pub(super) mix_now: f32,
    pub(super) step: f32,
    pub(super) stereo: bool,
    /// Return: delay of the input, to meet the signal at its place, when
    /// a block of the chain can be late
    pub(super) delay: Option<Box<DelayLine>>,
    /// Send: frames the signal it takes is late by
    pub(super) at: usize,
}

impl RouteProc {
    pub(super) fn new(
        instance_id: usize,
        send: bool,
        values: &[f32],
        enabled: bool,
        stereo: bool,
        sample_rate: f32,
    ) -> Self {
        let mut route = Self {
            instance_id,
            send,
            port: 0,
            next_port: None,
            enabled,
            level: 1.0,
            mix: 1.0,
            level_now: 0.0,
            mix_now: 0.0,
            step: 1.0 / (sample_rate * SPLIT_RAMP_SECONDS).max(1.0),
            stereo,
            delay: None,
            at: 0,
        };
        for (index, value) in values.iter().enumerate() {
            route.set_parameter(index, *value);
        }
        if let Some(port) = route.next_port.take() {
            route.port = port;
        }
        (route.level_now, route.mix_now) = route.targets();
        route
    }

    pub(super) fn set_parameter(&mut self, index: usize, value: f32) {
        use scanner::{ret, send};
        if !value.is_finite() {
            return;
        }
        match (self.send, index) {
            (true, send::BUS) | (false, ret::INPUT) => {
                let port = value.round().max(0.0) as usize;
                self.next_port = (port != self.port).then_some(port);
            }
            (true, send::LEVEL) | (false, ret::LEVEL) => self.level = 10f32.powf(value / 20.0),
            (false, ret::MIX) => self.mix = (value / 100.0).clamp(0.0, 1.0),
            _ => {}
        }
    }

    /// Ramp targets of the level and of the return mix: a bypassed send
    /// stops adding to its bus, a bypassed return lets the signal through,
    /// and both fade out before changing port
    pub(super) fn targets(&self) -> (f32, f32) {
        let on = self.enabled && self.next_port.is_none();
        let mix = if on { self.mix } else { 0.0 };
        let level = if self.send && !on { 0.0 } else { self.level };
        (level, mix)
    }

    /// Frames a return delays its input by: the signal at its place is as
    /// late as the blocks before it, or, after a send (an effect loop), as
    /// the blocks since that send
    pub(super) fn input_delay(io: &ChainIo) -> usize {
        io.latency.saturating_sub(io.send_mark.unwrap_or(0))
    }

    pub(super) fn process(&mut self, l: &mut [f32], r: &mut [f32], io: &mut ChainIo) {
        let range = io.offset..io.offset + l.len();
        let (level, mix) = self.targets();
        if self.send {
            self.at = io.latency;
            io.send_mark = Some(io.latency);
        } else if let Some(line) = &mut self.delay {
            line.set(Self::input_delay(io));
        }
        if self.send {
            let mut bus = io
                .sends
                .get_mut(self.port)
                .and_then(|[sl, sr]| Some((sl.get_mut(range.clone())?, sr.get_mut(range)?)));
            let right: &[f32] = if self.stereo { r } else { l };
            for i in 0..l.len() {
                ramp(&mut self.level_now, level, self.step);
                if let Some((sl, sr)) = &mut bus {
                    let g = self.level_now * (io.gain + io.gain_step * i as f32);
                    sl[i] += l[i] * g;
                    sr[i] += right[i] * g;
                }
            }
        } else {
            // An input the interface lacks (a preset made on a bigger one,
            // or the tuner muting) plays silence
            let input = io.inputs.get(self.port).and_then(|b| b.get(range));
            for i in 0..l.len() {
                ramp(&mut self.level_now, level, self.step);
                ramp(&mut self.mix_now, mix, self.step);
                let mut sample = input.map_or(0.0, |b| b[i]);
                if let Some(line) = &mut self.delay {
                    sample = line.tick(sample);
                }
                let wet = sample * self.level_now * self.mix_now;
                let dry = 1.0 - self.mix_now;
                l[i] = l[i] * dry + wet;
                if self.stereo {
                    r[i] = r[i] * dry + wet;
                }
            }
        }
        // Faded out: switch to the new port, then fade in
        let out = if self.send {
            self.level_now
        } else {
            self.mix_now
        };
        if out == 0.0 {
            if let Some(port) = self.next_port.take() {
                self.port = port;
            }
        }
    }
}
