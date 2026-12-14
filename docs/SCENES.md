# Live: scenes, setlists, footswitches and tempo

Three levels, as on a Helix or a Quad Cortex:

| Level | What it holds | Switch time |
|-------|---------------|-------------|
| **Preset** | The whole chain: blocks, splits, parameters, colours, its scenes and its tempo | 20 ms crossfade, tails ring on (spillover) |
| **Scene** (in a preset) | Bypass, parameters and split settings of the blocks of the preset | Instant, no rebuild, tails ring on |
| **Setlist** | 8 preset slots for a gig, all preloaded in memory | 20 ms crossfade, tails ring on (spillover) |

## Scenes

A preset has 8 scenes. A scene stores, for every block of the chain, whether
it is on, its parameter values, and for each split the A/B side, the mix and
the pans. It does not change the blocks themselves: adding, removing or
moving a block is done on the preset and applies to every scene.

- **Settings → Scenes → Scene edits** decides what leaving a scene does with
  the stomps and tweaks made on it (saved in the session, Keep by default):
  - **Keep**: leaving a scene keeps them in it, so a tweak made in the rack
    stays with the scene where it was made, until the preset is loaded again.
  - **Discard**: leaving a scene (or selecting it again) drops them, so every
    scene comes back as saved. A footswitch, a MIDI CC or a tap on the screen
    is a stomp for the song, not an edit of the scene.
  Switching from Keep to Discard keeps the edits made so far.
- Selecting an empty scene copies what is heard into it, stomps included.
  Build the verse, select scene 2, turn the drive on: that is the chorus.
- Saving the preset stores the current scene as it sounds now: Save means
  what I hear. The other scenes are saved as they are kept.
- Unsaved edits show: the Save button of the Presets page is greyed when
  nothing changed and amber when something did, and a small amber dot sits
  next to the scene name on the Live page (and a • on the web remote) while
  the scene played differs from the saved one. In Scenes mode the Live page
  has its own **Save** button, which updates the current preset, and the
  top bar has one too on the Rack and in the block editor (next to the
  preset, lit the same way), so a tweak is saved where it is made. With no
  preset yet, that key opens the Presets page to name a new one. Playing
  another scene is not a change; a tempo or a new block is.
- Loading another preset (a tap, a footswitch, a MIDI Program Change, a
  setlist slot, the web remote) never asks: like a Helix, a Quad Cortex or a
  Boss GT unit, it switches at once and the unsaved edits of the preset left
  are dropped. A toast says so (`Edits to "Clean" discarded`, or `Unsaved
  chain discarded` for a chain never saved) with an **Undo** button for its
  8 seconds: Undo loads the preset left back with its edits, still unsaved,
  and the setlist slot it was on. Only the last switch can be undone, and
  only while the new preset is untouched.
- The session keeps the scenes as they are kept, not as saved: after a
  restart, edits are still edits, and Discard still drops them.
- Switching scenes sends only the differences to the audio thread as live
  commands (bypass with its 10 ms ramp, parameters, A/B, mix). The chain is
  not rebuilt, so delays and reverbs keep ringing. The one exception: in
  stereo mode, moving a Mix split's pan away from or back to the centre
  switches that split between mono and stereo output, which needs a rebuild;
  and a change of more than 512 commands rebuilds the chain instead.
- Scenes are renamed, moved, copied and cleared from the Live page (see
  [Arranging scenes](#arranging-scenes)). The top bar shows the current
  scene in amber above the preset name.
- A preset whose scenes were never used saves none; older presets load with
  scene 1 only.

## Arranging scenes

In Scenes mode, **Edit** on the Live page (on the screen or the web remote)
turns the tiles into a scene list: tap a scene for **Rename**, **Move**,
**Copy** or **Clear**. Move and Copy then ask for the slot it goes to: tap
it (Cancel gives up). **Done** goes back to playing. The footswitches, keys
and MIDI keep playing scenes meanwhile; only taps on the tiles edit.

- **Move** onto an empty slot only changes the scene's place. Onto another
  scene, it takes that slot and the scenes in between shift by one towards
  the slot it left, as when reordering a list: "Clean, Clean, Lead, Lead,
  new Clean" becomes "Clean, Clean, new Clean, Lead, Lead" in one move.
- **Copy** replaces the target with the scene, its name included. The
  scene played is copied as heard, edits included (as when an empty scene
  is selected). Copied onto the scene played, the copy is heard at once.
- **Clear** empties a scene and its name. The scene played cannot be
  cleared: select another one first.
- Switches, keys `1`–`8` and MIDI (CC 69, CC 49–56) address slots, as on a
  Helix: after a move, switch 3 plays whatever sits in slot 3. The scene
  played keeps playing under its new number, edits included (Keep or
  Discard still applies when leaving it); nothing is sent to the audio.
- Like a rename, these are changes of the preset: the Save button lights
  up, and loading the preset again without saving brings the old order
  back. The preset file is unchanged in form: `scenes` is still the list of
  8 slots and `scene` the one played.
- Why a mode and not a long press: tiles act on touch down, like a
  footswitch landing on the beat, so a long press would first switch the
  scene. Helix copies and swaps snapshots from its editor, a Quad Cortex
  drags scenes and copies, pastes and clears them from a hold menu; the
  Edit mode gives the same moves on a touch screen without risking a scene
  change mid-song.

## Parameters in preset files

Presets (and their scenes, MIDI assignments and the session) save parameter
values by LV2 port symbol (`params_by_symbol`, and a `symbol` on a learned
parameter), so a plugin update that reorders or adds ports keeps the right
values: ports the preset does not know take their default, saved symbols the
plugin no longer has are ignored (a CC learned on one is dropped). The values
are also written by position (`params`, control inputs in port order) for an
older version of the app after an A/B rollback; the symbols win when present,
and presets saved before them load by position as always. A block whose
plugin is not installed keeps what was saved, so saving again loses nothing.

## Block settings

A block's settings can be saved under a name and loaded into any block of
the same plugin, in any preset (the editor's Settings card: Save, Load).
They are kept per plugin URI (built-in blocks have one too) in
`<data>/block-presets/`, one JSON file per plugin, written atomically:

```json
{
  "uri": "urn:pedalboard:nam",
  "presets": [
    { "name": "Lead", "values": { "gate": -60.0, "bass": 5.5 },
      "file": "Tone3000/Some amp [1234]/lead.nam" },
    { "name": "Slap", "values": { "time": 120.0 },
      "files": { "http://example.org/plugin#ir": "cabs/room.wav" } },
    { "name": "Plexi lead", "values": { "gain": 7.5 },
      "state": "<Turtle written by lilv>" }
  ]
}
```

- `values` are by port symbol, so a plugin update keeps them; a port a
  setting does not name keeps its value when it loads, as do ports that
  follow the tempo (they are never saved). `file` is a built-in block's
  model and `files` an LV2 plugin's file parameters, relative to `models/`
  when they are in it (as in presets). `state` is what an LV2 plugin keeps
  besides its controls (the state extension), taken from the running
  block when the setting is saved, written like a preset's `chain.states`
  (see [FEATURES.md](FEATURES.md), "LV2 plugin state"): files in the data
  directory as `/openrig-data/` paths, files the plugin made copied to
  `lv2-state/files/`. Every field but `name` has a default; values JSON
  cannot hold (NaN) are not saved. Settings saved before states were (no
  `state`) load as they always did.
- Names are unique per plugin, whatever the case: saving under a name in
  use replaces that setting. At most 48 characters.
- The Load list holds the saved settings first, by name, then the plugin's
  factory presets (`pset:Preset` of its bundle). The knob strip's Settings
  field lists the same, in the same order.
- Files are named `<end of the URI>-<FNV-1a 64 of the URI>.json`, the same
  on every machine and version. A file of a plugin under another name
  (copied or renamed by hand) still loads: its settings join the plugin's
  (a name already there gets a number, "Lead 2"), and at the next change
  of that plugin's settings they are all written to its own file and the
  other one is removed. A file that cannot be read is left out, and moved
  aside to `….json.bad` rather than overwritten when that plugin's
  settings next change.
- Loading one is an ordinary edit of the block: it changes the current
  scene and the session, and saving the preset keeps it. It is applied with
  live parameter changes (tails ring on), or with a chain rebuild when it
  loads another file or another plugin state (only a new instance can take
  a state; the usual crossfade swaps it in). There is no undo for
  parameter edits.
- A setting with a state gives the block that state, which covers every
  file the plugin keeps: its `files` then replace the block's files rather
  than add to them, so a model the block had does not win over the one the
  state names. The state is not part of the scenes (like files), and
  loading one marks the preset as changed even when the plugin's controls
  stay the same.
- Why not LV2 preset bundles in `~/.lv2`: built-in blocks are not LV2
  plugins, model files stay relative to the models folder as in presets,
  the data directory is what backups hold, and renaming or deleting a
  setting is one atomic write.
- Backups hold them with the presets. Rigs do not: a rig carries the values
  of its blocks.

## Setlists

A setlist (formerly called "scene") maps up to 8 footswitch slots to
presets. Loading it preloads every preset, so changing song is a crossfade
with no disk access. Setlists are managed on the Presets page (Presets /
Setlists / Slots) and are stored as `scenes/<id>.json` in the data
directory:

```json
{
  "id": "setlist-uuid",
  "name": "Blues Night",
  "description": "",
  "preset_slots": ["preset-uuid-1", "preset-uuid-2", null, null, null, null, null, null]
}
```

## Footswitches

How to play the Live page, assign switches and use momentary switches is
in the user guide:
[Live page and footswitches](https://docs.openrig.eu/using/live/). The
rules behind it:

| Mode | Switch n | LED |
|------|----------|-----|
| **Stomp** (default) | Turns a block on or off, or plays a switch of its plugin | Block colour, lit when on |
| **Scenes** | Recalls scene n of the preset | Amber on the current scene |
| **Setlist** | Loads preset n of the setlist | Amber on the loaded slot |

- The mode is kept across restarts; Stomp assignments are saved in the
  preset. Unassigned switches follow the chain order, so a block added or
  moved in the middle of the chain shifts the automatic switches after it;
  an assigned switch keeps its block wherever it goes.
- Scenes saved before a block was added do not know it: recalling one
  leaves the block as it is, and the scene takes it in as it is when you
  leave that scene.
- A plugin switch is one of the plugin's on/off parameters. **Latching**
  (default) flips it on each press; **Momentary** flips it while held and
  back on release, from the footswitches, the tiles, keys `1`–`8` and MIDI
  CC 49–56. The encoder has no release: a first press holds it, the next
  one lets it go.
- A held switch never leaves a parameter stuck: changing the Live mode or
  the hardware lets it go. A scene recall, a preset load or a touch on the
  parameter while it is held wins: the release then leaves the new value.
- Switches act when pressed, not on release, so a scene change lands on
  the beat. Only a momentary switch also acts on release.
- **Tap switch**: with two switches or more (Settings → Hardware), the last
  physical switch taps the tempo by default. Held for 0.8 s it opens the
  tuner; pressing any switch then goes back to the previous page. Turning
  it off gives the switch back to the mode. Keys `1`–`8` follow the same
  rules (with the same hold on the tap switch), `t` taps the tempo.
- **Switch rows**: the Live page shows switches 1–4 on the top row and
  5–8 below, the Line 6 way. Controllers numbered from the player's side
  (Behringer FCB1010 and many home-made boards) put 1–4 on the bottom row:
  Settings → Hardware → **Switches 1–4 on screen** → *Bottom row* swaps the
  two rows on the screen and on the web remote's Live view. Only the screen
  changes: switch n is still footswitch n, key `n` and CC 48+n. Kept in the
  session (`live.bottom_row_first`), off by default.

## Tempo

Each preset has a tempo (40–240 BPM, 120 by default), shown on the Live page
and in the top bar. It is set with the TAP key (or the tap switch: the
average of the last four intervals between taps, restarting after a 2 s pause), or with − / +.

The tempo is sent to every LV2 control port designated
`time:beatsPerMinute`, or whose unit is BPM, and new blocks start at the
current tempo. A port gets one beat in its own unit: the BPM itself, a rate
in Hz (bpm / 60) or a time in ms or s (60 / bpm), kept in the port's range.
Those ports take the new tempo in every scene too: the tempo
belongs to the preset, so recalling a scene never brings an old one back,
and a tempo change is not an edit of the scene. A MIDI clock can drive the
tempo too (see [MIDI.md](MIDI.md)).

The pedalboard also keeps a running bar and beat position, in 4/4. It
starts with the audio and always rolls. Plugins that follow the host
transport get it as a `time:Position` event at the start of every block
they run: the frame, the bar, the beat in the bar, the beats since the
start, the tempo, the speed (always 1) and the time signature. So
tempo-synced delays follow the tempo, and plugins that lock to the bar
(chops, gates, slicers) stay on the grid. The position stays the same
across preset and scene changes.

- A tempo change keeps the position: only the speed of the beats changes.
- A tap lands on a beat: the position moves to the nearest beat, so the
  beats follow the foot (it can move by up to half a beat).
- A MIDI Start, with **Follow MIDI clock** on, puts the position back on
  the first beat of a bar.

### Metronome

The metronome clicks on that position, so it is always in time with the
tempo-synced blocks: tap tempo, the preset's tempo and the MIDI clock move
it, a tap lands the click on the foot, a MIDI Start makes the next click
the first beat of a bar. It is independent of the looper and runs on any
page.

- **On / off**: the metronome key in the top bar opens its panel (also
  "Click" in the page switcher, for the encoder); the `m` key and MIDI
  CC70 (0–63 off, 64–127 on) switch it directly. It is always off when
  the app starts.
- **Panel**: on / off with the beat lights, the tempo (− / + and TAP), the
  beats per bar (1 to 12; the first is higher and louder, 1 means no
  accent) and the level. Beats per bar and level are kept with the session.
- **Sound**: the same short click as the looper's (a decaying sine, 1 kHz,
  1.6 kHz on the first beat), rendered once when the audio starts and played
  from the exact sample of each beat. It is added to the main mix after the
  looper, before the outputs' EQ and limiter: heard, never recorded in a
  loop. While the looper clicks its own count-in or metronome, the
  metronome stays quiet: the loop keeps its own bar grid.
- The top bar key lights while the metronome runs; its LED flashes on each
  beat, amber on the first beat of the bar.

## Tails (spillover)

Delay and reverb blocks keep ringing when they are bypassed: their input is
faded out while their output keeps playing, until it has been silent for half
a second. A block is a delay or a reverb when its view says so (the view the
plugin states, else its LV2 class or category, see `view_infer::rings_out`),
and the Space block is one. A tail that never dies out (a frozen reverb, a
delay feeding back on itself) is faded out after 30 seconds.
An LV2 plugin with an `lv2:enabled` port bypasses itself: OpenRig sets that
port to 0 and keeps running the plugin, which plays its own tail. The port is
not shown as a control and presets do not save it.

The **Trails** switch in the editor of a delay or reverb turns this off for
that block: bypassed, it then fades to dry in 10 ms and stops, as other blocks
do (a plugin with an `lv2:enabled` port still gets that port at 0). The
setting is saved in the preset (`chain.trails`, only the blocks turned off),
is the same in every scene, and is sent live (`ChainCommand::SetTrails`)
without a rebuild. Turned off while a tail is playing, it is taken once the
block is on again, so the tail playing is not cut.
Other blocks are bypassed with a 10 ms ramp. Tails survive scene changes and
footswitch bypasses.

A preset change or a structural edit crossfades to a new chain. With
**Preset change: Spillover** (Settings, Scenes and presets; on by default,
saved with the session as `live.spillover`), the tails of the old chain ring
on over the new one: its input fades out over the 20 ms instead of its
output, then every delay and reverb in it is bypassed, so each rings out
with its trails, or stops without them. The blocks after a delay or reverb
keep running and shape its tail as before; the blocks before any of them
only get silence and stop, so an amp or a drive costs nothing once the
switch is over. Returns play silence, sends keep sending the tails. The old
chain is dropped (off the audio thread) once every delay and reverb in it
is bypassed and silent, or faded out after 30 seconds. A chain with no
delay or reverb playing, with their trails off, or with **Cut** chosen,
crossfades out in 20 ms as before. At most two old chains play at once: a
third switch fades the oldest out in 10 ms. See `ChainSwitcher` and
`EffectChain::spill`.
