//! The session: the chain and settings saved at every change and restored at start-up

use super::*;

/// Session autosave: this long after the last change…
const AUTOSAVE_QUIET: Duration = Duration::from_secs(2);
/// …or after this long while changes go on
const AUTOSAVE_MAX_DELAY: Duration = Duration::from_secs(30);

/// Chain saved on exit and restored at startup
#[derive(serde::Serialize, serde::Deserialize)]
struct Session {
    chain: PresetChain,
    stereo_mode: bool,
    preset_id: Option<String>,
    /// The open setlist (named from before setlists were called so)
    scene_id: Option<String>,
    #[serde(default)]
    live: LiveSettings,
    #[serde(default)]
    midi: MidiSettings,
    /// Light theme instead of the dark one
    #[serde(default)]
    light_theme: bool,
    /// Cores for the effect chain, 0 for all
    #[serde(default)]
    dsp_cores: usize,
    /// Level (dBu) at which the audio interface input reaches 0 dBFS, if
    /// the user set it
    #[serde(default)]
    interface_input_level: Option<f32>,
    /// What older versions saved instead: always written, +12 dBu when
    /// never changed. Read once to carry over a level the user chose.
    #[serde(default, rename = "interface_input_dbu", skip_serializing)]
    legacy_interface_input_dbu: Option<f32>,
    /// Count-in and bar quantization of the looper
    #[serde(default)]
    looper: LooperSettings,
    /// Beats per bar and level of the metronome (not whether it is on)
    #[serde(default)]
    metronome: crate::audio::MetronomeSettings,
    /// Author of exported rigs
    #[serde(default, skip_serializing_if = "String::is_empty")]
    rig_author: String,
    /// The tuner's Mute switch and reference pitch
    #[serde(default)]
    tuner: crate::audio::TunerSettings,
}

impl AppState {
    pub(super) fn session_path(&self) -> PathBuf {
        self.data_dir.join(SESSION_FILE)
    }

    /// Save the current chain so it comes back at the next start
    /// Save the session now (when quitting)
    pub fn save_session(&self) -> Result<()> {
        let changes = self.changes.load(Ordering::Relaxed);
        self.session_file.queue(self.session_json()?);
        self.session_file.flush()?;
        self.autosave.locked().saved = changes;
        Ok(())
    }

    fn session_json(&self) -> Result<Vec<u8>> {
        let chain = self.chain_with_states();
        let session = Session {
            chain: chain.to_session_chain(&self.lv2_host),
            stereo_mode: chain.stereo_mode,
            preset_id: self
                .preset_manager
                .locked()
                .current_preset()
                .map(|p| p.id.clone()),
            scene_id: self.current_setlist_id(),
            live: self.live_settings(),
            midi: self.midi_settings(),
            light_theme: self.light_theme(),
            dsp_cores: self.dsp_cores(),
            interface_input_level: self.interface_input_level(),
            legacy_interface_input_dbu: None,
            looper: self.looper_settings(),
            metronome: self.metronome_settings(),
            rig_author: self.rig_author(),
            tuner: self.tuner_settings(),
        };
        std::fs::create_dir_all(&self.data_dir)?;
        Ok(serde_json::to_vec_pretty(&session)?)
    }

    /// Save the session in the background once changes settle (the
    /// pedalboard is usually switched off without quitting the app): a
    /// moment after the last one, and regularly while they go on (an
    /// expression pedal, a MIDI clock), sparing the SD card. Call it often.
    pub fn autosave(&self) -> Result<()> {
        let changes = self.changes.load(Ordering::Relaxed);
        let now = std::time::Instant::now();
        let mut autosave = self.autosave.locked();
        if changes == autosave.saved {
            autosave.waiting_since = None;
            return Ok(());
        }
        if autosave.seen != changes {
            autosave.seen = changes;
            autosave.last_change = Some(now);
        }
        let since = |t: Option<std::time::Instant>| {
            t.map_or(Duration::ZERO, |t| now.saturating_duration_since(t))
        };
        let waiting = since(Some(*autosave.waiting_since.get_or_insert(now)));
        if since(autosave.last_change) < AUTOSAVE_QUIET && waiting < AUTOSAVE_MAX_DELAY {
            return Ok(());
        }
        autosave.saved = changes;
        autosave.waiting_since = None;
        drop(autosave);
        self.session_file.queue(self.session_json()?);
        Ok(())
    }

    /// Restore the chain of the last session, if any. A session that cannot
    /// be restored is renamed `session-unreadable-<time>.json`: the next
    /// autosave would otherwise replace it with an empty chain, and the
    /// user's last sound with it.
    pub fn restore_session(&self) -> Result<bool> {
        let path = self.session_path();
        if !path.exists() {
            return Ok(false);
        }
        self.restore_session_from(&path)
            .map(|()| true)
            .map_err(|e| {
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let kept = path.with_file_name(format!("session-unreadable-{secs}.json"));
                match std::fs::rename(&path, &kept) {
                    Ok(()) => e.context(format!("kept as {}", kept.display())),
                    Err(rename) => {
                        warn!(error = %rename, "Unreadable session not set aside");
                        e
                    }
                }
            })
    }

    fn restore_session_from(&self, path: &Path) -> Result<()> {
        let session: Session = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        *self.live.locked() = session.live;
        self.send_spillover();
        self.light_theme
            .store(session.light_theme, Ordering::Relaxed);
        self.dsp_cores.store(session.dsp_cores, Ordering::Relaxed);
        // An older session's +12 dBu is the default it always wrote, not
        // a level the user set
        let level = session.interface_input_level.or(session
            .legacy_interface_input_dbu
            .filter(|&dbu| dbu != crate::plugins::interface_level::DEFAULT));
        self.store_interface_input_level(level);
        self.looper.locked().set_settings(session.looper);
        self.metronome.set_settings(session.metronome);
        *self.rig_author.locked() = session.rig_author;
        self.tuner.locked().set_settings(session.tuner);
        let mut midi = session.midi;
        if let Some(cc) = midi.sanitize() {
            warn!(
                cc,
                "Expression pedal CC now belongs to the fixed MIDI map: set another one"
            );
        }
        *self.midi.locked() = midi;
        if let Some(scene_id) = &session.scene_id {
            if let Err(e) = self.load_setlist(scene_id) {
                warn!(
                    id = %scene_id,
                    error = format_args!("{e:#}"),
                    "Setlist of the last session not restored"
                );
            }
        }
        if let Some(preset_id) = &session.preset_id {
            // Only marks it as current; the chain below may contain unsaved edits
            if let Err(e) = self.preset_manager.locked().load_preset(preset_id) {
                warn!(
                    id = %preset_id,
                    error = format_args!("{e:#}"),
                    "Preset of the last session not found"
                );
            }
        }
        let mut state = EffectChainState::from_preset_chain(
            &session.chain,
            &self.lv2_host,
            session.stereo_mode,
        );
        self.assign_expression(&mut state, None);
        self.load_chain(state)?;
        // Unsaved edits of the last session are told from the preset saved
        let preset = self.preset_manager.locked().current_preset().cloned();
        if let Some(preset) = preset {
            self.set_saved(self.chain_of(&preset));
        }
        self.autosave.locked().saved = self.changes.load(Ordering::Relaxed);
        Ok(())
    }
}
