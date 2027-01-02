# Features

What OpenRig does, in more technical detail than the
[user guide](https://docs.openrig.eu/).

- **LV2 hosting**: plugins are discovered with lilv (`LV2_PATH` or the
  standard locations). Controls, ranges, units, toggles, integers and
  enumerations are read from the plugin metadata and edited in the UI. URID
  map / unmap, options, bounded-block-length, isLive and the worker
  (`work:schedule`: slow jobs such as loading a model run on a thread of the
  plugin's own) are provided; plugins that need anything else are skipped,
  with a warning naming the missing feature in the log. Atom inputs get the
  transport (`time:Position`: a running bar and beat position at the tempo,
  in 4/4, at every block) and MIDI. Without any installed plugin, a demo
  catalogue (passthrough) keeps the UI usable for development.
- **LV2 plugin state**: plugins that keep settings besides their controls
  (the state extension: a loaded model or sample, a table, a mode with no
  port) get them back. The state is saved through lilv off the audio thread
  (on the UI thread, while the plugin keeps running, which the extension
  allows), whenever the chain is about to be rebuilt, a preset is stored or
  the session is written or a block setting is saved, and lands in the
  preset as `chain.states`
  (Turtle text per block; older presets have none and still load). It is
  restored on the builder thread right after instantiation, before the
  saved parameters and files, so a file parameter of the preset wins; the
  new chain then comes in with the usual crossfade. `state:mapPath`,
  `makePath` and `freePath` are provided: a file inside the data directory
  is written as `/openrig-data/<path>`, so a preset survives a data
  directory moved or restored on another pedalboard; a file the plugin
  makes while saving is copied to `<data>/lv2-state/files/<hash>/`
  (by content, so saving again does not pile copies up), which backups
  hold with the presets; a file elsewhere
  keeps its absolute path and only works on that machine. At start, before
  any plugin runs, the copies no saved preset, block setting, session,
  setlist or rig names any more are removed (the log names each one;
  nothing goes when a saved file cannot be read). A state over
  256 KiB is not kept (the log says so). States from a rig are handed to
  the plugin's own code, so a rig keeps only the states it can check (see
  [RIGS.md](RIGS.md), "Plugin states").
- **Plugin store** (feature `store`): installs free LV2 plugins from a
  signed index (minisign, anti-rollback serial, expiry), with the archive
  checked by size and sha256 and unpacked safely into `<data>/lv2`; the
  plugins are scanned again without restarting. Bundles copied by hand into
  that folder are always loaded and never touched by the store. The
  picture of a catalog plugin also shows on the Add effect page, and stands
  for the block in the rack when it is the gear's face. See
  [STORE.md](STORE.md).
- **OpenRig FX built in** (OS image): the app ships the in-house effects
  (release pinned in `os/openrig-fx.lock`), in its app updates too, so a
  fresh board is playable at once and shared rigs that use them need no
  store. The store shows them as *Built in* (no Remove) and offers an
  update only for a newer version; the newest copy loads. See
  [OS.md](OS.md), "LV2 plugins", and [STORE.md](STORE.md), "Built in".
- **Add effect page** (Rack → +): the built-in blocks, then the installed
  plugins by family. The new block goes right after the selected one (in
  its split branch when it is in one, after the whole split when a split is
  selected), or at the end of the chain with nothing selected or from the
  encoder's add button past the last block; the page shows where (INSERT:
  After Amp, End of the main chain, Top branch of the split). The new block
  is then the selected one, so its knobs show at once. A split from the
  split button goes in the same place. A preset loaded while the page is
  open sends the block to the end of the new chain. Family chips and a
  search field narrow the list. The search keeps the entries holding every word typed, in the name, the
  maker, the family (Amp & cab, EQ, Other…), the built-in block's
  description and, for a plugin the store catalog lists, its tags and
  what inspired it. Case and accents do not count: "echo" finds "Écho".
  The store and the model lists search the same way. A tap on the field
  opens the on-screen keyboard. On a computer, or in the web remote, typing
  anywhere on the page goes to the search (digits and `t` too, instead of
  the footswitch keys); Backspace erases, Escape clears the search, then
  closes the page; the arrows move through the results and Return adds the
  one in focus, the first match after typing. With no match, the page says
  so and offers to search the store for the same text.
  The star of a row makes the effect a favorite; the **Favorites** chip,
  next to All, shows only those (the encoder reaches it by turning back
  past the first row; a press switches between Favorites and All).
  Favorites belong to the pedalboard, not to a preset: they are kept by
  effect URI in `<data>/favorite-blocks.json` (in the Settings part of a
  backup). A favorite whose plugin is no longer installed is not shown,
  and comes back if the plugin is installed again.
- **Plugin views**: above an LV2 block's controls, the editor draws an EQ's
  response, a compressor's level curve, a delay's echoes (each with its
  fading tail, over the beats of the tempo), a modulation's LFO cycle
  (tremolo, chorus, phaser, flanger, auto-pan: its waveform over one bar of
  the tempo, the rate and depth to drag, the right channel in grey when its
  phase differs, a cursor on the live phase when the plugin reports it) or
  a reverb's decay (a line from the pre-delay down to -60 dB at the RT60,
  and one per band when the low and high decays are set apart, their
  labels moved apart when they would overlap (the span's tag gives way),
  the decay and pre-delay to drag; a swell, whose reverb states an `attack` rise
  time and a `modulationGain` meter, starts its slope on a smooth
  sin² rise over that time, the rise (R) to drag across, and a bar at the
  left edge shows the swell level live), a filter's cutoff (a handle on the
  response: across to move the frequency, up and down for the resonance),
  a wah's or envelope filter's sweep (`SweepView`, below)
  or a pitch shifter's interval (the six strings of a guitar in standard
  tuning, the low one naming its open note and the note it plays now, the
  shift to drag across a neck of frets: "-2 st · D standard", "octave
  down"), over the sound measured in and out of that block (spectrum,
  levels); a slow LFO rate keeps its decimals ("0.25 Hz", "4.5 Hz"). A
  plugin with two LFOs, or a rate without a unit, keeps its plain scope;
  a pitch shifter whose shift is not understood (an octaver, a detune in
  cents of a voice) keeps the knobs alone.
  The view takes the height left above the controls, after the editor's
  cards (settings, file, trails, pedal, MIDI learn): on a small screen it
  shrinks, and it stays closed when it would leave less than one whole
  row of controls, so every control and its value stay in sight (at
  800 × 480 a plain panel's bar still hides or shows it).
  The filter classes of LV2 (low-pass, high-pass, band-pass, comb,
  all-pass) count as filters in the browser and the views.
  A double tap on a handle puts back the defaults of the controls it drags;
  on an EQ band with a switch of its own, it switches the band instead.
  A drive or a filter shows its tone: its small-signal frequency response, measured
  on an instance of its own at the current settings (a quiet click after a
  short silence, on the chain builder thread) and drawn again when a
  control moves. A drive's tone knobs sit on that response as handles
  dragged up and down (bass around 100 Hz, mid around 700 Hz, treble around
  3 kHz, a single tone around 1.5 kHz; low and high count as bass and
  treble beside a mid), and its transfer is drawn beside it: a sine
  played from -48 dBFS to full scale through the same instance, the level
  out against the level in, next to the line a clean gain would follow;
  where it falls 3 dB below that line, the view says it clips ("clips at
  -27 dBFS"). They are inferred from the plugin's LV2 class and the names and
  units of its ports, never configured per plugin; a plugin read without
  confidence keeps its knobs alone.
- **OpenRig FX faceplates**: plugins whose URI starts with
  `https://openrig.eu/plugins/` (the [OpenRig FX](https://github.com/Siryu6/openrig-fx)
  suite) may describe their face in Turtle, in the `https://openrig.eu/ns/view#`
  namespace: `openrig:family` (`Basic` or `Signature`), `faceColor`
  (`"#RRGGBB"`), `knobStyle` (`Plain`, `Skirted`, `Chickenhead`, `Domed`),
  `finish` (`Painted`, `Brushed`), `wear` (0 to 1), `plateName` (12
  characters at most), `plateStyle` (`Silkscreen`, the default, or
  `Glitch`), `tagline` (48 at most), `view` (`EqView`,
  `DynamicsView` with `dynamics` `Compressor`, `Limiter` or `Gate`,
  `EchoTimelineView`, `LfoView`, `DecayCurveView`, `StepGridView`,
  `PitchView`, `SweepView` for a wah or envelope filter; a view the app
  does not draw leaves it to inference)
  and, per control, `order` (the face order: controls the user has not
  arranged follow it, then the port order), `role` (what the control means
  to the view: `threshold`, `ratio`, `knee`, `makeup`, `inputGain`, `range`,
  `gainReduction`, `delayTime`, `feedback`, `mix`, `wetLevel`,
  `delayTempoDivision`, `pingPong`, `lfoRate`, `lfoDepth`, `lfoShape`,
  `lfoWaveform`, `lfoTempoDivision`, `lfoPhase`, `stereoPhase`, `decay`,
  `decayLow`, `decayHigh`, `crossoverLow`, `crossoverHigh`, `preDelay`,
  `resonance`, `pitchShift` in semitones, or cents with a cent unit,
  `sweepLow`, `sweepHigh`, `pedalPosition`, `sweepPosition`, and `attack`
  with a `modulationGain` meter for a swell in a `DecayCurveView`),
  `waveform` (the plugin's fixed LFO shape: `Sine`, `Triangle`, `Square`,
  `SawUp`, `SawDown`, or `SineToSquare` morphed by its `lfoShape`) and
  `primary` (its rank in the rack's knob strip, before the other controls,
  unless the user arranged them).
  A stated view or role wins over what the view infers from names; the
  rest is inferred as for any plugin. A `SweepView` (a wah, an envelope
  filter) needs its `sweepLow` and `sweepHigh` frequencies and a
  `pedalPosition` control or a `sweepPosition` meter: on the spectrum in
  and out, the band between the two ends is shaded, with a bar along its
  top filled up to where the filter is now, and the filter drawn as a
  cookbook band pass of the `resonance` Q (0.707 without one) at
  `low·(high/low)^p`, `p` read live from the meter (else the pedal), its
  frequency named beside it. The ends of the travel (L, H) drag across;
  the pedal (P) stands on the peak, dragged across for the pedal and up
  and down for the resonance; with a meter, the peak where the pedal sets
  it stays in grey under the live one. A high frequency below the low one
  sweeps downward. Such a block is not measured: its peak moves. With
  ping-pong on, a delay's echoes alternate between a left lane (top) and a right lane (bottom); a toggle
  named "Ping Pong" is read the same way on any delay. A `StepGridView`
  (a stutter, slicer or rhythmic gate) is drawn only from the plugin's
  `openrig:stream` atom output of content `StepGrid` (3 rows: level,
  source, speed), never from its controls: one bar with a line on each
  beat, the live input in grey, the slice captured outlined in amber and
  its repeats filled, the speed as a line where it is not 1, an arrow
  where it plays backward, and the playhead. The audio thread copies the
  last frame of the selected block only while its editor is open (a
  seqlock in `BlockTap`, no allocation); the UI reads it every 40 ms,
  draws the cells again only when they change, merges cells narrower than
  4 px, and moves the playhead by whole pixels. Any other plugin, or one with no family, keeps the generic
  look; these terms are ignored outside that prefix, and a signature plugin
  without a valid colour is drawn as a basic one. A basic plugin has the
  OpenRig look: an amber left edge and an "OR FX" mark on its rack block with
  a glyph of its category, the OpenRig mark in the editor header (and
  "OpenRig FX" before the family, latency, parameters and CPU; on a screen
  under 1000 px wide, only the family, latency and CPU), its view always
  shown, and modes of three choices or fewer always as a switch: keys in a
  row, stacked when the control is too narrow for them (on a signature
  plate, a column of silk labels each with an LED). Choices come in the
  order of their values on every plugin.
  A signature plugin's controls and view sit on its plate in the editor:
  a picture drawn once per plate and size by `Plate::render` (its colour lit
  from above, grain, brushed streaks, scratches and rubbed edges from the
  wear, seeded by the URI so a plate never changes) and kept in memory, four
  screws, knobs in its knob style (a steel cap on a very dark plate), values
  in amber readout windows, a view window that stays dark with amber
  lines in both themes (the gear colours of `Theme.plot-gear`), its silk name, tagline and green "on" LED. A
  `Glitch` plate prints its name cut by two thin bands, as a corrupted
  picture: from 20 to 30 % of the cap height above the baseline moved
  right by 8 % of it in amber, from 62 to 70 % moved left by 4 %. The
  offsets follow the font's own cap height and fall on whole pixels, so
  the editor's plate and the rack's small pedal (whose name drops to
  10 px when it does not fit) show the same cut; it never moves. The
  web remote draws plates flat, in their colour only. A plate without a view
  gives its height to its controls when they fit in two rows: taller cells
  and knobs up to 104 px, the rows centred on the plate.
  The parameter grid shows whole rows only: as many as fit at 110 px or
  more share its height, the others go to pages (up and down keys and a
  page count, silk-screened on a plate). On tall screens a view leaves room
  for two rows. A plate's page keys stay dark in both themes.
  In the rack, a signature block is a mini pedal on its plate: two small
  knobs, the green LED, its silk name and a footswitch (tap, hold and drag
  as on any block; bypassed, it goes dark). Its default colour, on the rack,
  the knob strip and in an exported rig (`color_hex`; `color` stays the
  family's palette name), is its plate colour, lifted when too dark to show
  on the stage.
  The Add effect page and the store mark the suite's plugins with an
  "OR FX" badge (by URI prefix, so before they are installed too) and show
  an installed one's block as the rack draws it: the same `BlockShape` and
  `BlockFace`, with the plate drawn at twice the rack size on a store page.
- **Amp, Amp + Cab and Pedal blocks** (feature `nam`, default): built-in neural blocks
  running Neural Amp Modeler `.nam` captures (and RTNeural `.json` /
  `.aidax` models) through [NeuralAudio](https://github.com/mikeoliphant/NeuralAudio).
  The editor lists tones (a folder of captures, e.g. one TONE3000 tone)
  rather than files: choosing a tone loads its first preset, and a drop-down
  switches between its presets. Long lists have a search field. Each block lists the tones of its
  gear first (Amp: heads; Amp + Cab: combos and amps with their cab;
  Pedal: pedals, outboard, experimental), then every other tone it can load. Each has a noise gate (as in the NAM plugin: it listens to
  the clean input and gates the model output); the amp blocks add a bass /
  middle / treble tone stack (after the model, or before it with EQ
  position Pre), and packed A2 captures a Full / Light quality
  (Light is about four times cheaper). Normalize (output loudness) and
  Calibrate (input level from the capture's `input_level_dbu` and the
  interface level set in Settings → Audio interface) are separate switches,
  as in the NAM plugin. Saved in presets. See [NEURAL_MODELS.md](NEURAL_MODELS.md).
- **Interface input level**: Settings → Audio interface → Input level, the
  dBu at which the interface input reaches 0 dBFS (its "maximum input
  level"), or Not set. Neural blocks with Calibrate on use it (+12 dBu when
  not set), and so do plugins with a control whose `openrig:role` is
  `openrig:inputCalibration` (the circuit pedals of OpenRig FX: Green
  Drive, Black Dist, Drive): the host sets that control to the level, in
  its range, before every run, so a change applies at once, and hides it
  (no knob, not in presets, views or MIDI learn, like `lv2:enabled`). Not
  set, the control keeps its default: the pedal's factory voicing. Same
  convention on both sides (dBu of a full-scale sine), no conversion. See
  `src/plugins/interface_level.rs`.
- **Cabinet and Space blocks**: impulse response loaders (`.wav`) for
  cabinets and rooms, with level, dry/wet mix (35 % by default on Space),
  loudness normalization (unity gain over the guitar band, 80 Hz – 5 kHz) and low / high cut. Zero latency; the tail of long room responses is
  convolved on a worker thread so the audio callback cost stays flat.
- **Wi-Fi** in Settings: scan, join (on-screen keyboard with symbols, hidden
  password), disconnect, forget, radio on/off. It drives NetworkManager
  through `nmcli` (as on Raspberry Pi OS); elsewhere (macOS, Windows, Linux
  without NetworkManager) Settings says Wi-Fi is managed by the system.
  The card also shows the IPv4 address of each connected Ethernet and Wi-Fi
  device, to reach the pedal over SSH.
- **Pedal name and home screen app**: each pedal answers as
  `openrig-xxxx.local` on the network (mDNS) and on its hotspot (DNS), the
  same xxxx as the hotspot `OpenRig-XXXX`. The web remote can be added to a
  phone's home screen from that name and then opens this pedal at home or
  on stage; opened by an IP it offers the name, and it hints at Add to Home
  Screen once. See [REMOTE.md](REMOTE.md#on-the-phones-home-screen).
- **Headless pedal**: with no display (or `display=remote`), the UI runs
  offscreen and is streamed to the web remote's Editor; footswitches, the
  encoder and MIDI drive it as usual. A display that cannot be opened makes
  the app run headless instead of stopping, and a display plugged in later
  gets the UI after an in-place restart. See
  [REMOTE.md](REMOTE.md#where-the-screen-is).
- **Screen zoom** (OpenRig OS): Settings → Audio & system → Screen zoom draws
  everything larger, 100 to 200 % (`display_zoom` in pedalboard.txt, up to
  300), at once and without touching the audio. The pages need 800 x 480 of
  their own pixels, so the zoom stops at what the display has room for: 150 %
  on 1280 x 720, none on 800 x 480. Settings shows the zoom in use next to
  a larger one set in pedalboard.txt. Without a screen it applies to the web
  remote's Editor, within the room of each browser window. On a desktop, the
  window follows the desktop's scale; `SLINT_SCALE_FACTOR=1.3` sets another.
- **Light theme**: Settings → Display switches the screen to light panels
  and dark text, for daylight; dark stays the default. The rack blocks,
  knobs, faders, footswitches and LEDs keep their dark hardware look. Kept
  in the session (`light_theme`).
- **Power off / restart** from the menu ⋮ on the OS image (the launcher sets
  `PEDALBOARD_POWER_REQUEST`; the app saves the session and quits, the
  launcher switches the board off). Hidden on a desktop. The computer's
  power button does the same on a short press (`src/power_button.rs`: the
  input devices declaring `KEY_POWER` at the start, such as the ACPI
  button of a PC or the Raspberry Pi 5's button).
- **TONE3000 Connect** (feature `tone3000`, default): Settings → TONE3000
  Connect links a [tone3000.com](https://www.tone3000.com) account with the
  OAuth device flow (QR code and short code on the screen, approved on a
  phone), each user with their own account. The pedalboard signs in as the
  OpenRig application (its *publishable* key `t3k_pub_…` is built in); a
  developer can enter the key of their own application instead. Once connected, the
  TONE3000 features are enabled (`Features.tone3000` flag in the UI): the
  **TONE3000 library** (menu ⋮, or the T3K Browse button of a block)
  lists your favorites, your own and downloaded tones, and the trending /
  latest ones, and searches TONE3000 (sent when the search is submitted), by gear, each with its picture, format and creator (avatar
  and username), following the TONE3000 design requirements. Pictures are
  fetched when shown and kept in memory only. A tone's models are shown
  25 per page, with "Select all" for the page shown (25 models ticked at
  most, as TONE3000 asks). The models you tick are
  downloaded one after the other, at a pace that stays under the TONE3000
  rate limit (as every request), into `models/Tone3000/<gear>/<tone>/` with the creator,
  license and link in `tone.json`, and can be loaded straight into the block.
  Opened from a block, the library lists the tones of the block's format
  ("All NAM" or "All IRs") and offers every gear filter; it never opens on
  a gear the user did not pick. "Use" loads a downloaded model in it (any
  IR in Cabinet or Space, any NAM model in Amp, Amp + Cab or Pedal);
  "Add" puts a downloaded model in a new block of its type.
  A block playing a TONE3000 tone carries the T3K mark, and its editor
  shows the tone picture.
- **Chain with splits**: serial chain plus nested A/B, Mix and L/R splits;
  a split's type can be changed from the rack (its blocks are kept).
- **Two players on one board**: each branch of a split takes the chain's
  signal or its own interface input (plug button on the split, `IN 2` tag
  in the rack), so a second guitarist or a bassist on input 2 gets a branch
  of their own, routed to their own output. Live, click-free change; a
  missing input plays silence. See [ROUTING.md](ROUTING.md#split-branch-inputs).
- **Latency compensation**: a plugin that reports latency
  (`lv2:reportsLatency`, e.g. a lookahead compressor or a pitch shifter)
  stays in time with the rest. The other branch of a split, the dry signal
  of its bypass and a Return after it are delayed to match, so a wet/dry mix
  has no comb filtering (up to 100 ms per path). A change of latency fades
  over 10 ms, without a click, and in step with a plugin that crossfades
  its own change (OR Flanger switching to thru-zero): a split stays aligned
  through it. A preset loads at its blocks' saved latency. The total is
  reported to JACK, so a recorder can align what it records. See [ROUTING.md](ROUTING.md#latency).
- **Inputs and outputs** (⋮ → Routing & EQ): every input and output of the
  interface (up to 16 each). One input feeds the effects; each output or stereo pair plays
  the main mix, one of 4 sends, or an input passed straight through, with
  level, balance, mute, solo and polarity (kept for the rig in
  `routing.json`). Each output or pair also has a 6-band EQ (low and high
  cut, low and high shelf, two mids, drawn on a curve you drag) and a
  limiter that keeps peaks under a ceiling (on by default, −1 dBFS, with
  a gain reduction meter). That EQ is the rig's global EQ: named EQ
  profiles ("Club PA", "Headphones"), shared by every output, are saved and
  recalled in one tap, renamed or deleted (`eq-profiles.json`; the limiter
  stays with the output). Send and Return blocks, placed anywhere in the rack,
  copy the signal at their place to a send bus or bring an input in, with
  level, mix and bypass per scene. See [ROUTING.md](ROUTING.md).
- **Stereo**: two outputs. The guitar comes in mono and becomes stereo where
  something makes it so: an L/R split (top branch to the left output, bottom
  branch to the right one — e.g. front of house with a cabinet IR on one
  side, a real cab without IR on the other), a Mix split with its branches
  panned (Pan button, stereo mode: each branch from hard left to hard right,
  centred by default), a plugin with two outputs or a stereo impulse
  response. After that point, cabinet / space blocks and mono
  LV2 plugins run once per side; NAM blocks (too costly to double) play the
  mix of both sides. Mono mode (rack toggle, saved in presets) keeps the whole
  path mono and sends the same signal to both outputs. The looper records in
  stereo. In the rack a single line carries a mono signal and a double line
  a stereo one.
- **Touch rack**: blocks are drawn after their gear (flat amp head, combo,
  cabinet with speakers, pedal with footswitch, reverb pill; LV2 plugins keep
  a plain card, OpenRig FX plugins their faceplate), coloured by family (amp red, cab orange, drive yellow,
  reverb teal, delay green, modulation blue, pitch lime…) or with a colour picked in the
  block editor. The UI is styled like dark, minimal hardware: near-square
  corners, amber accent, key-like buttons with status LEDs, recessed displays,
  input / output LED meters with clip LEDs on the rack, knobs tinted with the block's colour, LED
  tuner ramp, footswitch tiles on the Live page. Tap to select:
  the block's controls show at the bottom of the rack (five per page)
  for quick tweaks: knobs, switches, and lists that open just above the
  strip, then the block's settings (saved, then factory) and its model (the NAM capture,
  IR, sample…: the presets of the same file type to switch to, or the
  file picker); double tap opens the full editor, whose parameter grid
  goes by pages (arrows on the right) when it does not fit the screen. Arrange, in the
  editor, sets the order of a plugin's controls and which ones the knob
  strip shows, for every instance of the plugin (Reset goes back to the
  plugin's order). Hold (about half a second) and
  release in place to bypass, hold and drag to move a block anywhere,
  including into a split branch. A quick swipe scrolls the rack.
- **Real-time safe audio**: chains are built off the audio thread and swapped
  with a 20 ms equal-power crossfade. Parameters, bypass (10 ms ramp), A/B and
  mix changes are applied live without rebuilding. The JACK callback does no
  allocation and takes no blocking lock.
- **Plugin guard**: a plugin that takes more than half of the audio period
  for about 0.3 s, three quarters of it a few times in quick succession, or
  more than the whole period five times within a few seconds, is switched
  off (bypassed) so it cannot freeze the board. So is a plugin
  that keeps putting out invalid samples (NaN); a single bad block is
  silenced. A toast says why ("Delay was switched off: it used too much
  CPU"); switch the block back on to try again.
- **Multi-core DSP**: a heavy rig runs on up to 8 cores (as many as the CPU has: one on a single core) with no added
  latency and the same samples as on one core. The branches of a split play
  at once on two cores; a long chain is cut into stages of about the same
  cost, each on its core, that pass every period along in 8 slices (a stage
  starts a slice as soon as the one before has finished it). During a preset
  change, the old and new chains play on two cores. Light rigs stay on one
  core; a block feeding a send bus stays on the audio thread. Settings →
  Processing sets the cores (Auto: all of them). `pedalboard-bench` times a
  rig of NAM blocks offline on 1 to 8 cores.
- **Presets, scenes and setlists**: presets store the whole chain (splits,
  parameter values by port symbol, so plugin updates keep them, block
  colours) with 8 scenes and a tempo. A scene
  recalls bypass, parameters and split settings instantly, without
  rebuilding the chain. Settings → Scenes chooses whether stomps and tweaks
  stay in a scene when leaving it (Keep) or every scene comes back as saved
  (Discard); saving stores the scene as heard, and unsaved edits show on the
  Save buttons (Presets page, Live page, and the top bar of the Rack and the
  block editor) and as a dot by the scene name. Loading another preset never
  asks: unsaved edits are dropped with a toast whose Undo brings them back.
  Clear, on the Presets page, starts an empty chain the same way.
  Scenes are renamed, moved
  (the ones in between shift), copied and cleared from the Live page
  (Edit in Scenes mode); switches and MIDI follow the slots. A setlist maps footswitch
  slots to presets, all preloaded in memory.
- **Block settings** (block presets): the editor's Settings card saves a
  block's values (and its model or files, and the plugin's LV2 state when it
  keeps one) under a name, for every block of that plugin, and loads them
  in any preset. The list shows the saved ones
  (rename, delete) first, then the plugin's factory presets; the knob
  strip's Settings field lists both. Loading one is an ordinary edit of the
  current scene, applied live unless it changes a file or the plugin state. Stored in
  `<data>/block-presets/` and backed up with the presets. See
  [SCENES.md](SCENES.md#block-settings).
- **Rigs**: share a preset as a `.openrig` file with the plugins and models
  it needs (built-in, store, TONE3000 or local). Importing one installs
  what the store and your TONE3000 account can provide, then adds it as a
  new preset. Files live in `<data>/rigs` and on USB drives (the OpenRig
  OS mounts them when plugged in; **Eject** before pulling them out). The
  **openrig.eu** tab browses, installs, favourites and publishes rigs on
  the community site, with the pedalboard linked to an account by a code
  in **Settings → openrig.eu**. Linking fills your board on the site
  with the hardware the pedalboard finds (USB devices, sound cards,
  screen, computer model), and keeps it in step on its own after a
  hardware change or an app update. With TONE3000 connected, a switch links
  your TONE3000 profile from your openrig.eu profile.
  See [RIGS.md](RIGS.md).
- **Live page**: 8 switch tiles in Stomp (block on/off, assignable),
  Scenes or Setlist mode, tempo display with TAP. A stomp switch can also
  play a switch of its plugin (Hold, Freeze…), latching or momentary (on
  while held, from a footswitch, a tile, a key or MIDI CC 49–56). The last footswitch taps
  the tempo and, held, opens the tuner. Switches 1–4 sit on the top row,
  or on the bottom row (Settings → Hardware) for controllers numbered from
  the player's side, like the FCB1010; the web remote follows. The tempo drives the BPM ports of
  LV2 plugins and the bar position of the plugins that follow the
  transport: a tap lands on a beat, a MIDI Start on the first beat.
- **Tails (spillover)**: delays and reverbs keep ringing when bypassed,
  when the scene changes and, with Spillover on (Settings), when the preset
  changes, for up to 30 seconds; only they and the blocks after them keep
  running. LV2 plugins with an `lv2:enabled` port keep running bypassed
  with that port at 0, and play their own tail. A **Trails** switch in the
  block's editor turns it off per block (saved in the preset). See
  [SCENES.md](SCENES.md#tails-spillover).
- **Session**: the current chain is saved a few seconds after each change (and on exit)
  and restored at startup, so switching the pedalboard off is safe.
- **Backup and restore**: Settings → Backup writes presets, setlists, rigs,
  loops and settings to one `.tar.gz` file on a USB drive (or on the pedal),
  with models and plugins as an option. Without them, store plugins and
  TONE3000 models are downloaded again after a restore. A restore is
  checked first, applied at the next start with one undo, and never touches
  passwords, accounts or Wi-Fi. The remote control downloads and uploads
  backups too. See [BACKUP.md](BACKUP.md).
- **Tuner** down to 38 Hz (7- and 8-string drop tunings, bass; the note shows within about 0.1 s of the pluck, even on a quiet input, and stays while the string rings out; analysis only while the tuner page is open; Mute, on by default and remembered with the reference pitch, silences the outputs only while the tuner is open, here or on the web remote) and
  **looper** (four tracks, record, overdub layers, undo and redo, up to 3 minutes) after the effects.
  On the tempo of the preset (tap tempo on the page too, MIDI clock) and a
  bar of 2 to 12 beats (6/8, 9/8 and 12/8 click in eighth notes), the
  looper can count one bar in before a recording, or before an overdub
  started from a stop (a click on each beat, higher on the first; it starts
  on the next downbeat; any transport key during the count-in cancels it),
  and quantize the first recording: stopping it carries on to the end of
  the bar, so the loop is a whole number of bars, or ends on the bar line
  just crossed when the stop comes within an eighth of a beat (100 ms at
  most) after it. A fixed length (Free, 1, 2, 4 or 8 bars) ends the first
  recording by itself, to the sample, on the last bar line counted from
  the first recorded beat (after the count-in), and the loop plays at once;
  Stop or Overdub pressed before then choose what follows the end instead
  (stopped, or overdubbing), Record starts over. Lengths that do not fit
  the 3 minutes at the tempo and bar cannot be picked; when a tempo or bar change
  makes the length set too long, the recording gets the longest length
  that fits (Free when not even one bar fits), and the length set comes
  back once it fits again. A metronome click can run while recording, playing and
  overdubbing (the bars are then always quantized). The click has its own
  level, is heard on the main mix and never recorded. The page shows the
  selected track's state, bar and beat, and a row per track with its
  waveform and playhead. Overdubs keep the length; Loop ×2 doubles it (the loop plays
  twice, later overdubs span both), up to 3 minutes. ½ Speed plays every
  track an octave down at half speed (MIDI CC66 too), once no track is
  being recorded over the others; overdubs go back to full speed. Saved
  loops: the loops as they sound are saved under a name (the date and time
  by default) in `loops/` of the data directory: a WAV file of the loop
  with its bar grid, its track, level and mute; with several tracks, the
  WAV file is the tracks mixed (levels and mutes applied) and one WAV per
  track sits beside it, so they load back on their tracks with their
  levels and mutes; loaded back or deleted from the Loops
  list. A WAV file copied there is listed too, as a free-length loop on
  track 1. Loops last up to 3 minutes at 44.1 and 48 kHz; above, the buffer
  keeps its size (69 MB), so 90 s at 96 kHz. The first recording gets the
  whole buffer, allocated when the looper is first used (never on the audio
  thread), with one more kept ready for the next recording; each overdub
  gets the loop's length only. Undo takes the last overdub off and Redo puts it back (MIDI CC63
  and CC73), several steps either way, until a new overdub, recording,
  clear or load; on an overdub still waiting for the other loops, Undo
  only cancels it. **First note**: Record arms the looper (WAITING FOR A
  NOTE) and the recording starts on the first note played, when the input
  reaches about -34 dBFS, with the 10 ms before it kept so the attack is
  not cut; it goes before the count-in, a fixed length counts from there,
  and any transport key while armed cancels (MIDI CC75 switches it). The
  count-in, quantize, click, length and first note settings are kept with
  the session.
  **Tracks**: four, as on Boss RC-series loopers. Touch a track's row (or
  the Track stepper, MIDI CC76) to select it: the transport keys, Undo,
  Redo, Clear, Loop ×2 and the level slider act on it. The first loop
  recorded sets the length; every other track lasts a whole number of
  them and stays in time with it. A track recorded over the others starts
  at once (on the next bar line when quantizing or with the count-in) and
  its free end is rounded up to a whole number of loops (silence fills
  the rest); a fixed length is counted in bars, then rounded up the same
  way. Play on a stopped track cues it (CUED) until the start of the next
  loop; Play pressed again on a playing track starts every other track,
  Stop pressed on a stopped one stops them all (fading out in 10 ms).
  One track writes at a time: recording or overdubbing another ends the
  overdub running, which plays on. M mutes a track (MIDI CC77, the
  selected one): it plays on, silent, after a 10 ms fade. Clear on an
  empty track clears every track; with them all clear, the next loop sets
  the length again.
- **Metronome**, independent of the looper, on any page: the top bar key
  (or `m`, or MIDI CC70) starts it, its panel sets the tempo (− / +, TAP),
  the beats per bar (accent on the first) and the level. It follows the
  pedalboard's tempo and beat position (preset tempo, tap tempo, MIDI
  clock and Start), sample-accurately, plays on the main mix and is never
  recorded in a loop; it steps aside while the looper clicks. See
  [SCENES.md](SCENES.md#metronome).
- **Resource monitor**: the top bar shows the DSP load (time spent in the
  audio callback vs. the buffer period) and the SoC temperature, coloured
  green / orange / red. Tapping it opens the details: DSP average and peak,
  JACK load, CPU (total and busiest core), memory, dropouts (xruns), latency
  (input to output, and what the effects add: "6.3 ms · fx 1.0")
  and, on the Pi, under-voltage / throttling. Adding an effect while the load
  is already high shows a warning. The block editor shows the share of a
  CPU core the block uses, and its latency when it adds some.
- **MIDI** (feature `midi`, default): every USB / DIN MIDI input is heard,
  hot-plugged. Helix-compatible map: Program Change and CC0 banks for
  presets (or setlist slots), CC69 scenes, CC64 tap, CC68 tuner, CC70 metronome, CC49–56
  footswitches, CC60–63, CC66, CC73 and CC75–77 looper, CC57–58 navigate the screen like
  the encoder, CC102–112 turn and push the knob strip like the I2C encoders; MIDI clock sets the tempo; MIDI learn on any
  block parameter or on / off (expression pedals) with a heel / toe range,
  saved with the preset; an expression pedal set once in Settings → MIDI
  is assigned to the pedal of every block that has one (a wah stating
  `openrig:pedalPosition`) when it is added or its preset loads, with an
  optional auto on / off per block (on when the pedal moves, off at rest
  heel down, as Helix's wah auto-engage); notes and free CCs go to LV2
  plugins taking MIDI. See [MIDI.md](MIDI.md).
- **Hardware** (feature `gpio`): footswitches follow the Live page mode
  (act when pressed; the tap switch also reads the hold), and keys `1`–`8`
  and `t` do the same on a keyboard (`m` switches the metronome). The rotary encoder drives the UI
  without the touch screen (arrows, Return and Escape on a keyboard): turn
  to move, press to open or adjust, hold to go back. In the rack it picks a
  block and opens it, or, past the last block, the add button (the browser
  then adds the focused effect); in the editor it goes through the parameters, On/Off
  and Remove (press twice; while arranging, a press picks a control and
  the turns move it, or puts it in or out of the strip), a press makes the turns change the parameter
  (in steps of 1/100 of its range, per octave for frequencies, one option
  for lists; a toggle flips at once), another press keeps the value and
  holding goes back to the value before. Presets: turn to pick, press to
  load. Live: the switches (a press acts like the footswitch), then the
  tempo (press, then turn), tap and the mode. Looper: Record, Overdub,
  Play, Stop, Undo, Clear, Loop ×2, ½ Speed, Loops, the tempo, tap, the
  bar, the length, count-in, quantize, the click, the click level, the track and its level. Tuner: mute and the reference
  pitch. Holding on a main page opens a page switcher (Rack, Presets,
  Live, Tuner, Looper, Settings, Click for the metronome panel: on /
  off, tempo, tap, beats per bar, level, and Save, which saves the edits
  into the current preset as the Save buttons do). Settings → Hardware sets what is wired: from
  no footswitch to 8, the GPIO of each (with a LED that lights while it is
  pressed, to check the wiring), the encoder or none, its push button or
  none, its steps per detent. Kept in `hardware.json` in the data
  directory; changes apply at once. The inputs are taken through the
  kernel (GPIO character device): one on a GPIO a driver holds, such as an
  audio HAT's I2S lines (18–21, or 18–27 on 8-channel HATs), is left out
  and Settings → Hardware says so, so the default pins never cut a HAT's
  outputs.
- **External encoders** (feature `gpio`): encoder boards on the I2C bus
  (GPIO 2 and 3), one per knob of the rack's strip: Adafruit I2C rotary
  encoders (seesaw, addresses 0x36–0x3D), the Adafruit Quad (0x49–0x50) or
  the M5Stack 8Encoder (0x41); several boards of the same kind chain, in
  address order. Encoders 1–5 turn the knobs of the strip's page shown;
  pressing swaps a knob with its value before the turns (A/B), holding puts
  it back to its default; a switch flips; a list opens on a press, the turns
  then move through it and a press picks (holding closes it); the
  settings and model fields open on a press or a turn. A 6th encoder
  turns the strip's pages. Settings → Hardware: the board, counts per
  detent, reverse; it says which addresses answered. Without boards, keys
  `a s d f g h` turn encoders 1–6 (shifted: the other way) and `z x c v b n`
  press them (shifted: hold), on the rack page.
  A MIDI controller with endless knobs does the same with CC102–107 and
  CC108–112 (see [MIDI.md](MIDI.md#knob-strip-encoders)).
  The M5Stack 8Angle (0x43) has potentiometers instead: pots 1–5 set the
  parameters of the strip's page shown across their range (log scale for
  frequencies, rounded for integers, a list's options first to last, a
  switch off below the middle and on above), pot 6 picks the page by its
  position, pots 7–8 are not used, and the board's toggle switch turns the
  block shown on or off. A pot takes a parameter over only once it reaches
  its value (pickup): after a page, block, preset or scene change, or a
  change by touch, MIDI or the remote, nothing jumps. Its LEDs show it:
  amber when the pot drives its parameter, dim white while it waits to
  reach the value, off with nothing to drive (the switch's LED is amber
  when the block is on). The readings are smoothed with a deadband, so a
  pot left alone sends nothing; the settings and model fields stay
  with touch and encoders. Counts per detent do not apply; reverse flips
  the pots' direction.
- **OS image** (`os/`): Buildroot image for the Pi 5 and x86_64 mini PCs,
  `PREEMPT_RT` kernel (with Intel graphics on x86_64, and the firmware's
  framebuffer as a fallback display), read-only system, boot logo, the UI full screen
  without X11 / Wayland, signed A/B updates (RAUC) that roll back when the
  new system does not start. See [OS.md](OS.md).
- **Updates** (feature `update`, default): ⋮ → Updates checks the
  latest GitHub release and, on the OS image, installs it: the app alone
  when the system did not change, else the whole system. See
  [Updates](https://docs.openrig.eu/setup/updates/).
- **Post-quantum HTTPS**: every connection the app opens (updates, store,
  TONE3000, openrig.eu) uses rustls with the aws-lc-rs provider, which
  offers the hybrid key exchange X25519MLKEM768 first and falls back to
  X25519 when a server does not support it.
