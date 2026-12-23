//! Tempo, looper, live and system settings

use super::*;

impl AppState {
    pub fn tempo(&self) -> f32 {
        self.effect_chain.locked().bpm
    }

    /// Set the tempo of the preset; returns it clamped
    pub fn set_tempo(&self, bpm: f32) -> f32 {
        let bpm = crate::state::tempo::clamp_bpm(bpm);
        let mut chain = self.effect_chain.locked();
        if chain.bpm != bpm {
            self.send_command(ChainCommand::SetTempo { bpm });
            for command in chain.apply_tempo(bpm, |uri| self.tempo_values(uri, bpm)) {
                self.send_command(command);
            }
            self.mark_dirty();
        }
        bpm
    }

    /// A tap of the tap tempo key or switch: the new tempo, once two taps
    /// are in
    pub fn tap_tempo(&self) -> Option<f32> {
        let bpm = self.tap.locked().tap(std::time::Instant::now());
        let bpm = bpm.map(|bpm| self.set_tempo(bpm.round()));
        // The tap lands on a beat: the beats of the transport move to it
        self.send_command(ChainCommand::Transport(TransportEvent::Beat));
        bpm
    }

    /// A MIDI Start: the transport goes back to the first beat of a bar
    pub fn transport_start(&self) {
        self.send_command(ChainCommand::Transport(TransportEvent::Start));
    }

    // === Looper ===

    /// Run a looper control (see [`Looper::control`]) at the current tempo
    pub fn looper_control<R>(&self, f: impl FnOnce(&mut Looper) -> R) -> R {
        let bpm = self.tempo();
        Looper::control(&self.looper, |looper| {
            looper.set_tempo(bpm);
            f(looper)
        })
    }

    pub fn looper_settings(&self) -> LooperSettings {
        self.looper.locked().settings()
    }

    pub fn set_looper_settings(&self, settings: LooperSettings) {
        self.looper.locked().set_settings(settings);
        self.mark_dirty();
    }

    // === Metronome ===

    pub fn metronome_on(&self) -> bool {
        self.metronome.is_on()
    }

    /// Start or stop the metronome (not kept: it is off at every start)
    pub fn set_metronome_on(&self, on: bool) {
        self.metronome.set_on(on);
    }

    pub fn metronome_settings(&self) -> crate::audio::MetronomeSettings {
        self.metronome.settings()
    }

    pub fn set_metronome_settings(&self, settings: crate::audio::MetronomeSettings) {
        self.metronome.set_settings(settings);
        self.mark_dirty();
    }

    // === Tuner ===

    pub fn tuner_settings(&self) -> crate::audio::TunerSettings {
        self.tuner.locked().settings()
    }

    /// The Mute switch: silence the outputs while the tuner is open
    pub fn set_tuner_mute(&self, on: bool) {
        self.tuner.locked().set_mute(on);
        self.mark_dirty();
    }

    pub fn set_tuner_reference_pitch(&self, hz: f32) {
        self.tuner.locked().set_reference_pitch(hz);
        self.mark_dirty();
    }

    // === Footswitches ===

    pub fn live_settings(&self) -> LiveSettings {
        *self.live.locked()
    }

    pub fn set_footswitch_mode(&self, mode: FootswitchMode) {
        self.live.locked().mode = mode;
        self.mark_dirty();
    }

    pub fn light_theme(&self) -> bool {
        self.light_theme.load(Ordering::Relaxed)
    }

    pub fn set_light_theme(&self, on: bool) {
        self.light_theme.store(on, Ordering::Relaxed);
        self.mark_dirty();
    }

    /// Name written as the author of exported rigs ("" when not set)
    pub fn rig_author(&self) -> String {
        self.rig_author.locked().clone()
    }

    /// Set the author of exported rigs, kept with the session
    pub fn set_rig_author(&self, name: &str) {
        let name: String = name
            .trim()
            .chars()
            .take(crate::rigs::format::limits::SHORT_TEXT)
            .collect();
        *self.rig_author.locked() = name;
        self.mark_dirty();
    }

    /// Cores the effect chain may use, 0 for all of them
    pub fn dsp_cores(&self) -> usize {
        self.dsp_cores.load(Ordering::Relaxed)
    }

    /// Use `cores` for the effect chain (0: all of them, up to the pool size)
    pub fn set_dsp_cores(&self, cores: usize) {
        self.dsp_cores.store(cores, Ordering::Relaxed);
        self.apply_dsp_cores();
        self.mark_dirty();
    }

    /// Level (dBu) at which the audio interface input reaches 0 dBFS, if
    /// set (see `plugins::interface_level`)
    pub fn interface_input_level(&self) -> Option<f32> {
        let level = f32::from_bits(self.interface_input_level.load(Ordering::Relaxed));
        level.is_finite().then_some(level)
    }

    /// Set the interface input level (dBu, kept in range), or clear it: the
    /// blocks playing follow it at once
    pub fn set_interface_input_level(&self, level: Option<f32>) {
        self.store_interface_input_level(level);
        self.apply_interface_input_level();
        self.mark_dirty();
    }

    pub(super) fn store_interface_input_level(&self, level: Option<f32>) {
        let level = level.map(crate::plugins::interface_level::clamp);
        self.interface_input_level
            .store(level.unwrap_or(f32::NAN).to_bits(), Ordering::Relaxed);
    }

    /// Hand the saved interface input level to the blocks
    pub fn apply_interface_input_level(&self) {
        crate::plugins::interface_level::set(self.interface_input_level());
    }

    /// Start or resize the DSP workers to the saved core count
    pub fn apply_dsp_cores(&self) {
        let workers = match self.dsp_cores() {
            0 => crate::audio::dsp_pool::default_workers(),
            cores => cores - 1,
        };
        crate::audio::dsp_pool::start(workers);
    }

    pub fn set_tap_switch(&self, on: bool) {
        self.live.locked().tap_switch = on;
        self.mark_dirty();
    }

    /// Show switches 1-4 on the bottom row of the Live page
    pub fn set_bottom_row_first(&self, on: bool) {
        self.live.locked().bottom_row_first = on;
        self.mark_dirty();
    }

    /// Let the delays and reverbs of a preset ring out when another one
    /// is loaded, or cut them
    pub fn set_spillover(&self, on: bool) {
        self.live.locked().spillover = on;
        self.send_spillover();
        self.mark_dirty();
    }
}
