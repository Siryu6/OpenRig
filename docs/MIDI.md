# MIDI

The pedalboard listens to every MIDI input it finds: USB controllers, the
DIN input of an audio interface (e.g. PreSonus AudioBox), a DAW. Devices
can be plugged in or out while it runs; there is nothing to select
("Midi Through" and the pedalboard's own ports are ignored).
Settings → MIDI shows the devices, an activity LED, the channel, the
clock option and **Switches send a release** (see CC49–56 below).

Nothing has to be configured on the pedalboard side: it follows the map
most floor units share, so a MIDI controller set up for a Helix (or a
HeadRush, a Quad Cortex, a Boss…) works as is.

## Conventions followed

| Convention | Source |
|---|---|
| Program Change selects a preset, CC0 / CC32 Bank Select | MIDI 1.0 specification, every unit |
| Banks of 128 presets with CC0 | Quad Cortex, Boss GT-1000, Fractal |
| CC1 / CC2 / CC3 for expression pedals | Helix / HX, Quad Cortex (learnable, not fixed) |
| CC49–56 footswitches, CC64 tap, CC68 tuner, CC69 scenes, CC71 modes, CC72 presets | Line 6 Helix / HX (also HeadRush) |
| CC60–63, CC66 looper | Line 6 Helix / HX |
| CC70 metronome on / off | None common (Helix Stadium uses a panel-button CC; Quad Cortex has none): a CC the Helix map leaves free |
| CC73 looper redo, CC75 looper first note | None common (the Helix toggles undo and redo on CC63, one step only): CCs the Helix map leaves free, CC74 left to MPE synths (timbre) |
| CC76 looper track, CC77 track mute | None common (the Helix looper has one track; Boss RC loopers map their tracks per unit): the next CCs the Helix map leaves free |
| CC102–107 knob strip encoders turning, CC108–112 their push buttons | None common (Helix and Quad Cortex take no relative knobs for their parameters; MIDI control surfaces such as the Behringer X-Touch Mini send relative CCs of the user's choice): the MIDI specification leaves CC102–119 undefined, so no defined synth control is taken from the plugins |
| Relative knobs in binary offset (64 ± n) | A relative mode every control surface offers (Behringer's "Relative 2", often named "binary offset"), as CC57 already reads |
| MIDI clock (24 ppqn) drives the tempo, MIDI Start the first beat of the bar | MIDI 1.0 specification |
| CC learn on any parameter, saved with the preset | Helix controller assign, Quad Cortex, Kemper |
| The expression pedal assigned to a wah when it is added; auto on / off when the pedal moves | Helix / HX (EXP 1, wah auto-engage), Boss GT-1000, HeadRush |
| Omni or channel 1–16 | MIDI 1.0 specification |

## Fixed map

| Message | Action |
|---|---|
| PC n | Setlist loaded: slot n+1 of the setlist. Otherwise: preset n+1 of the group (presets sorted by name) |
| CC0 n | Preset group: PC n then loads preset n × 128 + PC |
| CC32 0 | Leave the setlist (PC selects presets again) |
| CC32 n | Load setlist n, counting from 1 (setlists sorted by name) |
| CC49–56 | Footswitch 1–8, as pressed in the current Live mode, whichever row the Live page shows them on (Settings → Hardware). A momentary stomp switch is down at 64–127 and up at 0–63. The other switches take each message as a press, as a Helix does, for controllers that send one message per press. With **Switches send a release** on (Settings → MIDI), for a controller that sends 64–127 when a switch goes down and 0–63 when it comes up, the release is ignored, so a latching switch toggles once per press |
| CC57 | Navigation, as the encoder turning: relative, 65–127 = 1–63 steps right, 0–63 = 64–1 steps left, 64 = no move (at most 8 steps per message) |
| CC58 | Navigation, as the encoder's button: down at 64–127, up at 0–63. Released before 600 ms = select (Return), held = back (Escape) |
| CC60 | Looper: 0–63 overdub, 64–127 record |
| CC61 | Looper: 0–63 stop, 64–127 play |
| CC63 | Looper: undo (64–127) |
| CC64 | Tap tempo (64–127) |
| CC66 | Looper: 0–63 full speed, 64–127 half speed |
| CC68 | Tuner on / off |
| CC69 | Scene: 0–7 scene 1–8, 8 next, 9 previous (scenes in use, wrapping around) |
| CC70 | Metronome: 0–63 off, 64–127 on |
| CC71 | Footswitch mode: 0 Stomp, 2 Setlist, 3 Scenes, 4 next, 5 previous (in the Live page order) |
| CC72 | Preset: 0–63 previous, 64–127 next (setlist slots when a setlist is loaded) |
| CC73 | Looper: redo (64–127), the last overdub undone comes back |
| CC75 | Looper: first note, 0–63 off, 64–127 on (Record then waits for the first note played) |
| CC76 | Looper track: 0–3 track 1–4, 4 next, 5 previous (wrapping around). The looper CCs above act on the selected track |
| CC77 | Looper: mute the selected track, 0–63 off, 64–127 on (it plays on, silent) |
| CC102–106 | Knob strip encoders 1–5, as the I2C encoders turning: relative, as CC57 |
| CC107 | Knob strip encoder 6, as the 6th I2C encoder: turns the strip's pages (relative, as CC57) |
| CC108–112 | Knob strip encoders 1–5, as the I2C encoders' buttons: down at 64–127, up at 0–63. Released before 600 ms = press, held = long press |

Loading the preset or the slot already active does nothing, so a controller
that resends its PC does not interrupt tails.

CC0, CC32, CC49–73, CC75–77, CC102–112 and CC120–127 (channel mode) are
reserved: they cannot be learned, nor set as the expression pedal, and do
not reach the LV2 plugins. A preset that learned CC73 or CC75–77 before they
drove the looper, or CC102–112 before they drove the knob strip, keeps the
assignment, but the fixed map takes the messages: learn another CC. An
expression pedal set on CC102–112 before is dropped when the session loads
(Settings → MIDI shows **None**): set it again on another CC.

### Navigation

CC57 and CC58 drive the screen like the rotary encoder of
[Settings → Hardware](FEATURES.md), for a board with no touch screen and no
GPIO (a mini PC on HDMI): they send the same key presses (Left / Right,
Return, Escape), so the focus, the page switcher on hold, dialogs and the
on-screen keyboard behave exactly as with the encoder or a keyboard. Nothing
to set in OpenRig: set a knob of the controller to send CC57 in a relative
mode (often called "Relative 1", "binary offset" or "64 ± n"), and a button
to send CC58 as a momentary switch (127 down, 0 up). An absolute knob (0–127)
is not suited: each value would read as a big jump. They keep working while
a block is learning MIDI, so **Done** can still be reached.

### Knob strip encoders

CC102–112 drive the rack's knob strip as the
[I2C encoders](FEATURES.md#features) (**External encoders**) do, from a MIDI control surface with endless
knobs (Behringer X-Touch Mini, Arturia BeatStep, a DAW controller): knob k
turns the k-th knob of the strip's page shown, CC107 turns the pages, and
the buttons do what the I2C encoders' buttons do (a knob: press = back to
its value before the turns, hold = its default; a switch flips; a list opens
on a press, the turns then move through it and a press picks). Like the I2C
encoders, they act on the rack page, on the block selected.

Set each knob of the controller to send its CC in a relative mode, binary
offset (64 ± n, as CC57), and each knob's push button to send its CC as a
momentary switch (127 down, 0 up). On the X-Touch Mini, in the X-Touch
Editor: encoders 1–6 in **CC** mode, **Relative 2**, CC102 to CC107; the
encoder pushes of knobs 1–5 as **CC**, **Momentary**, CC108 to CC112, with
127 on and 0 off. An absolute knob (0–127) is not suited: each value would
read as a big jump. A message moves at most 8 steps. A push button that
sends no release (a toggle, or 127 only) still works: until a button has
sent a release once, each message is a press, with no hold. The same goes
for CC58. A push in **Toggle** mode sends 127 then 0 on alternate pushes:
every other push would hold, so set **Momentary**.

## Learning a controller

1. Open a block (double tap in the rack) and tap **MIDI**.
2. Touch a control (a knob, a switch, or On / Off), then move a pedal or knob
   of your controller. Moving first and touching then works too.
3. The control shows a small "CC n" tag. Touch another control, or **Done**.

One controller can drive several controls (an expression pedal opening a wah
and closing a volume); a control follows one controller. **Clear** forgets
the controller of the touched control. Assignments are saved with the preset
(and the session).

By default, parameters follow the whole range of the controller (0–127 over
the parameter range; switches and lists by steps). On / Off: 0–63 off,
64–127 on.

By convention, use CC1–CC3 for expression pedals and CC11 for a volume pedal.
The pedal of a wah does not need learning: see
[Expression pedal](#expression-pedal).

### Range (heel / toe)

The learned control stays shown in the banner with **HEEL** and **TOE**: where
the controller puts it at 0 and at 127, in percent of its range (5 % steps),
as Helix's Min / Max. A toe below the heel reverses the pedal (**Swap**), e.g.
a volume closing as the pedal opens. While the banner shows it, moving that
controller plays the control as usual, to try the range. The range is kept
when the control learns another controller.

## Expression pedal

Floor units assign their expression pedal to a wah as soon as it is put in
the chain (Helix's EXP 1, Boss, HeadRush): OpenRig does the same with the
pedal of a MIDI controller.

Settings → MIDI → **Expression pedal** says which CC the pedal sends: tap
**Learn** and move the pedal, or step through the CCs (**None** by default;
the CCs of the [fixed map](#fixed-map) are not offered). From then on, the
blocks that have a pedal follow it:

- a block added to the chain;
- the blocks of a preset as it loads (the session too), when their pedal
  follows no controller. The preset does not count as modified; saving it
  keeps the assignment like any learned CC;
- the blocks of the chain playing, as soon as the CC is set.

A block has a pedal when its plugin says so: a control with the
`openrig:pedalPosition` role (see [OpenRig views](https://github.com/Siryu6/openrig-fx/blob/main/docs/OPENRIG-VIEWS.md)),
as OpenRig FX's wah. Heel down puts it at the minimum of its range, toe
down at the maximum. Any plugin stating the role gets the pedal, whatever
the effect; the list of roles is `PEDAL_ROLES` in `plugins/scanner.rs`.

The assignment is a learned CC like the others: its range (heel / toe) can
be set in the block editor's MIDI mode, it is saved with the preset, and
it can be learned on another controller. Two cases are left as the user
made them:

- a pedal already following another CC keeps it;
- a pedal whose controller was cleared (**Clear** in MIDI mode, e.g. a
  wah left half open as a fixed filter) is not assigned again; the
  preset keeps that (`pedals` → `unassigned`). Learning a controller on
  it again lifts it.

Choosing another CC moves the pedals of the chain playing that followed
the previous one; presets saved with the previous CC keep it until they
are loaded and saved again. **None** stops new assignments and leaves the
existing ones.

Without an expression pedal set, nothing happens; the block editor's
**Pedal** card says where to set one.

### Auto on / off

As Helix's wah auto-engage, a block with a pedal can switch itself: its
**Pedal** card in the block editor has an **Auto on / off** switch (off
by default, saved with the preset as `pedals` → `auto_engage`). On:

- the block turns on as soon as its pedal leaves the heel (a CC value
  above 3: pedals rarely send a clean 0);
- it turns off once the pedal has rested heel down for 0.5 s. Rocking
  back through the heel does not switch it off.

It follows the controller of the pedal control, whichever it is (the
expression pedal or a learned CC). The block is switched as from a
footswitch (the same crossfaded live command, on the UI thread where
learned CCs are applied): nothing runs on the audio thread. A footswitch
or a scene can still turn it on or off; the next pedal move takes over
again.

## MIDI to LV2 plugins

LV2 plugins with a MIDI input (synths, MIDI-controlled effects) get the notes,
pitch bend, pressure and the CCs of the channel listened to that are not in
the fixed map. Program Change stays with the presets. Every MIDI plugin of
the chain gets the same messages; a bypassed block drops them.

## Clock

With **Follow MIDI clock** on (the default), an incoming clock sets the
tempo, averaged over one beat, to 0.5 BPM. The Live page shows **MIDI CLOCK**
above the tempo while the clock is running. When it stops (1 s without a
tick), the tempo is back in the player's hands. A **Start** puts the bar
position of the plugins back on its first beat (see the tempo section of
[SCENES.md](SCENES.md)), a few milliseconds late. Stop and Continue are
ignored: the pedalboard always plays.

## Channel

**Omni** (the default) listens to all channels; otherwise only the chosen
one. The clock has no channel and is always heard.

## Network MIDI

On the pedalboard OS, a computer on the same network can play the pedal
without a cable, over RTP-MIDI (AppleMIDI), the protocol of macOS's Network
MIDI. Settings → MIDI → **Network MIDI** switches it on (it is off by
default) and names the session: the pedal's name (`openrig-xxxx`, see
[OS.md](OS.md)) unless set,
up to 32 letters, digits, spaces, dots, dashes or underscores.

Once on, the pedal is announced over mDNS/Bonjour (`_apple-midi._udp`) and
listens on UDP 5004 (control) and 5005 (MIDI). On the computer:

- **macOS**: Audio MIDI Setup → Window → Show MIDI Studio → Network (the
  globe). The pedal shows in Directory; select it, Connect. The session
  ("Session 1") is then a MIDI port in Logic, Ableton, MainStage…
- **Windows**: [rtpMIDI](https://www.tobias-erichsen.de/software/rtpmidi.html)
  by Tobias Erichsen: add a session, pick the pedal in Directory, Connect.
  The session is a MIDI port for the DAW (Reaper, Cubase…).
- **Linux**: [rtpmidid](https://github.com/davidmoreno/rtpmidid). The pedal
  appears as an ALSA sequencer port of rtpmidid; connecting to it (Reaper's
  MIDI output, `aconnect`, Qsynth…) opens the session. Without mDNS:
  `rtpmidid-cli connect pedalboard <address> 5004`.

The messages go through the same path as a cable: the [fixed map](#fixed-map),
the controls learned in the block editor, the channel, the clock and the
LV2 plugins apply unchanged. Each session shows in the device list as
"<name> (network)".

The card shows what is announced, the computers connected (name and
address) and the devices allowed or blocked. The pedal sends nothing to the
network: no MIDI output, and none of its own devices is exported.

### Security

RTP-MIDI has no authentication: anyone who can reach UDP 5004 can open a
session, and a session can change presets, scenes, parameters, the tuner…
So:

- **Off by default.** Off, rtpmidid does not run, nor avahi-daemon unless
  the remote control is on (it announces the pedal's name): nothing
  listens for MIDI.
- **New devices are asked about.** The first time a computer opens a
  session, the screen asks "Allow <name> (<address>) to control OpenRig?".
  Until the answer, its MIDI is ignored (the app does not listen to its
  port). Allow and Block are remembered by session name and address in
  `network-midi.json` (data directory), listed in the card with Remove.
  Block (or a blocked device coming back) drops the session in rtpmidid.
  Tapping outside the question leaves it waiting in the card. "Allow anyone
  on the network" skips the question; blocked devices stay blocked.
- **Local network only.** A session from an address that is not private
  (10/8, 172.16/12, 192.168/16, fc00::/7) or link-local (169.254/16,
  fe80::/10) is dropped without asking, whatever the mode. The image has no
  firewall: rtpmidid answers the protocol on any interface, and the app
  enforces this by not listening.
- mDNS (avahi) is limited to the wired and Wi-Fi interfaces and announces
  neither the machine type nor a workstation service.
- `pedalboard-report` lists the state, the sessions and the devices allowed
  or blocked (names and addresses; there are no secrets).

Limits, for the threat model: name and address are what the computer
claims; on the same network a device can take the name and address of an
allowed one (spoofing UDP from the local network is easy). The question
guards against a stranger on a shared network (a venue's Wi-Fi) taking over
the pedal by mistake or on purpose, not against an attacker in control of
the local network: on such a network, keep network MIDI off, or use a
network of your own. A blocked computer sees its session drop only when it
times out (rtpmidid has no way to say goodbye to a removed session).

## Platforms

MIDI uses midir (feature `midi`, default): ALSA sequencer on Linux
(`libasound2-dev`), CoreMIDI on macOS, WinMM on Windows. Without the feature,
or when the system has no MIDI, the Settings card says so and the rest works
as usual. On Linux, while `/dev/snd/seq` is missing or not readable yet (a
module still loading, udev not done at boot), the app tries again for 2 s
before giving up.

## Not supported yet

- MIDI output (sending PC to other gear, MIDI thru), over the network
  too.
- MIDI routing per block (all MIDI plugins get the same messages).
- CC62, CC65 and CC67 of the Helix map (looper play once / reverse, snapshot
  modes), Stop / Continue transport.
