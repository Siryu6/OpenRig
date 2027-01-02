# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.36.0](https://github.com/Siryu6/OpenRig/compare/v0.35.0...v0.36.0) - 2027-01-02

### Added

- *(midi)* CC102–112 drive the knob strip like the I2C encoders ([#454](https://github.com/Siryu6/OpenRig/pull/454))
- *(ui)* easier editing on a touchscreen ([#451](https://github.com/Siryu6/OpenRig/pull/451))

## [0.35.0](https://github.com/Siryu6/OpenRig/compare/v0.34.1...v0.35.0) - 2026-12-29

### Added

- *(looper)* four tracks in time with the first loop ([#449](https://github.com/Siryu6/OpenRig/pull/449))
- *(routing)* pick the input of each split branch ([#448](https://github.com/Siryu6/OpenRig/pull/448))
- *(looper)* record loops of up to 3 minutes ([#447](https://github.com/Siryu6/OpenRig/pull/447))
- *(looper)* add redo and record on the first note ([#444](https://github.com/Siryu6/OpenRig/pull/444))

### Fixed

- *(looper)* draw the track waveforms, and tidy the four-track code ([#450](https://github.com/Siryu6/OpenRig/pull/450))

### Other

- satisfy clippy 1.101 lints ([#445](https://github.com/Siryu6/OpenRig/pull/445))

## [0.34.1](https://github.com/Siryu6/OpenRig/compare/v0.34.0...v0.34.1) - 2026-12-23

### Fixed

- *(tuner)* mute only while the tuner is open, and remember the Mute switch ([#442](https://github.com/Siryu6/OpenRig/pull/442))

## [0.34.0](https://github.com/Siryu6/OpenRig/compare/v0.33.0...v0.34.0) - 2026-12-20

### Added

- *(remote)* send the Live page's footswitch tiles in the WebSocket state ([#440](https://github.com/Siryu6/OpenRig/pull/440))

### Fixed

- *(midi)* add Switches send a release for press-and-release controllers ([#438](https://github.com/Siryu6/OpenRig/pull/438))
- *(ui)* tone3000_view/rigs_online button rows take the height of a button ([#429](https://github.com/Siryu6/OpenRig/pull/429))
- *(remote)* full backup download answers 400 ([#428](https://github.com/Siryu6/OpenRig/pull/428))
- *(os)* let the app open the I2C bus for external encoders ([#437](https://github.com/Siryu6/OpenRig/pull/437))

## [0.33.0](https://github.com/Siryu6/OpenRig/compare/v0.32.0...v0.33.0) - 2026-12-15

### Added

- *(ui)* make the whole screen larger with Screen zoom ([#431](https://github.com/Siryu6/OpenRig/pull/431))

## [0.32.0](https://github.com/Siryu6/OpenRig/compare/v0.31.0...v0.32.0) - 2026-12-14

### Added

- undo a preset switch that dropped unsaved edits ([#426](https://github.com/Siryu6/OpenRig/pull/426))
- *(ui)* save the preset from the rack and the block editor ([#425](https://github.com/Siryu6/OpenRig/pull/425))

## [0.31.0](https://github.com/Siryu6/OpenRig/compare/v0.30.0...v0.31.0) - 2026-12-13

### Added

- move, copy and clear scenes from the Live page ([#424](https://github.com/Siryu6/OpenRig/pull/424))
- *(lv2)* remove plugin state files nothing saved names any more ([#412](https://github.com/Siryu6/OpenRig/pull/412))
- *(lv2)* keep the plugin state in block settings ([#408](https://github.com/Siryu6/OpenRig/pull/408))
- *(lv2)* save and restore plugin state with presets and rigs ([#401](https://github.com/Siryu6/OpenRig/pull/401))
- *(remote)* add the Editor to the phone's home screen and open it by the pedal's name ([#394](https://github.com/Siryu6/OpenRig/pull/394))
- *(os)* give each pedal its own name, openrig-xxxx.local, at home and on the hotspot ([#393](https://github.com/Siryu6/OpenRig/pull/393))
- *(os)* switch off with the computer's power button ([#389](https://github.com/Siryu6/OpenRig/pull/389))

### Fixed

- *(os)* build an image again over an earlier build ([#417](https://github.com/Siryu6/OpenRig/pull/417))
- *(os)* keep the pedal's name on IPv4 only, without its IPv6 address ([#414](https://github.com/Siryu6/OpenRig/pull/414))
- *(remote)* run headless when the display cannot be opened, instead of restarting in a loop ([#415](https://github.com/Siryu6/OpenRig/pull/415))
- *(backup)* keep the files plugin states name with the presets ([#410](https://github.com/Siryu6/OpenRig/pull/410))
- *(remote)* show the UI on any connected display with display=auto ([#406](https://github.com/Siryu6/OpenRig/pull/406))
- *(midi)* keep MIDI working when the sequencer is not ready at boot ([#404](https://github.com/Siryu6/OpenRig/pull/404))
- *(remote)* draw the Editor at the screen's pixel density so it is sharp on phones and Retina screens ([#391](https://github.com/Siryu6/OpenRig/pull/391))
- *(os)* restore sound card mixer settings before JACK starts ([#390](https://github.com/Siryu6/OpenRig/pull/390))

### Other

- *(os)* build the image's app at opt-level 3 ([#421](https://github.com/Siryu6/OpenRig/pull/421))
- *(os)* try an app change without building a new image ([#420](https://github.com/Siryu6/OpenRig/pull/420))
- *(os)* keep the compiler cache out of the app's build copy ([#419](https://github.com/Siryu6/OpenRig/pull/419))
- *(os)* vendor the app's crates again only when Cargo.lock changes ([#418](https://github.com/Siryu6/OpenRig/pull/418))
- *(os)* boot the QEMU test without any display (QEMU_GPU=none) ([#416](https://github.com/Siryu6/OpenRig/pull/416))
- *(remote)* serve every built-in web file through the router ([#407](https://github.com/Siryu6/OpenRig/pull/407))
- tidy up the v0.31 batch before the release ([#395](https://github.com/Siryu6/OpenRig/pull/395))

## [0.30.0](https://github.com/Siryu6/OpenRig/compare/v0.29.0...v0.30.0) - 2026-12-10

### Added

- *(utils)* add a metronome that runs on any page, independent of the looper ([#383](https://github.com/Siryu6/OpenRig/pull/383))
- *(live)* show footswitches 1-4 on the bottom row as an option ([#380](https://github.com/Siryu6/OpenRig/pull/380))

### Fixed

- *(metronome)* flash the top bar light on every click, and clean up the v0.30 batch ([#384](https://github.com/Siryu6/OpenRig/pull/384))
- *(tuner)* show a quiet pluck at once and hold the note while it rings ([#382](https://github.com/Siryu6/OpenRig/pull/382))
- *(session)* keep a session that cannot be restored instead of overwriting it ([#381](https://github.com/Siryu6/OpenRig/pull/381))
- *(wifi)* join a network while the remote control's hotspot is on ([#379](https://github.com/Siryu6/OpenRig/pull/379))
- *(store)* delete old store copies of built-in plugins once no update is on trial ([#369](https://github.com/Siryu6/OpenRig/pull/369))
- *(ci)* reuse the cached system build instead of rebuilding the whole os ([#367](https://github.com/Siryu6/OpenRig/pull/367))

## [0.29.0](https://github.com/Siryu6/OpenRig/compare/v0.28.0...v0.29.0) - 2026-12-08

### Added

- *(os)* ship OpenRig FX 0.4.0 with the app ([#364](https://github.com/Siryu6/OpenRig/pull/364))

## [0.28.0](https://github.com/Siryu6/OpenRig/compare/v0.27.0...v0.28.0) - 2026-12-08

### Added

- *(os)* ship OpenRig FX preinstalled with the app ([#355](https://github.com/Siryu6/OpenRig/pull/355))

### Fixed

- *(ui)* keep the reverb graph's band labels apart on small screens ([#362](https://github.com/Siryu6/OpenRig/pull/362))
- *(ui)* keep the editor's controls in sight on 800x480 with Trails or Pedal cards ([#357](https://github.com/Siryu6/OpenRig/pull/357))

### Other

- cleanup before 0.28.0 ([#360](https://github.com/Siryu6/OpenRig/pull/360))

## [0.27.0](https://github.com/Siryu6/OpenRig/compare/v0.26.0...v0.27.0) - 2026-12-07

### Added

- *(views)* show a swell's rise and live level in the reverb view, keep slow LFO rates readable ([#349](https://github.com/Siryu6/OpenRig/pull/349))
- *(views)* draw the sweep of a wah or envelope filter ([#343](https://github.com/Siryu6/OpenRig/pull/343))
- *(midi)* expression pedal drives pedal controls, with auto on / off ([#341](https://github.com/Siryu6/OpenRig/pull/341)) ([#344](https://github.com/Siryu6/OpenRig/pull/344))

### Fixed

- *(routing)* settle late blocks on their saved settings, fade compensation with them ([#347](https://github.com/Siryu6/OpenRig/pull/347))

### Other

- fold the side paths of the last PRs into the core ([#353](https://github.com/Siryu6/OpenRig/pull/353))
- *(audio)* drive the chain switcher tests without wall-clock time ([#351](https://github.com/Siryu6/OpenRig/pull/351))
- build only the app on the cached system when the OS has not changed ([#340](https://github.com/Siryu6/OpenRig/pull/340))

## [0.26.0](https://github.com/Siryu6/OpenRig/compare/v0.25.0...v0.26.0) - 2026-12-07

### Added

- *(audio)* circuit pedals follow the interface input level ([#332](https://github.com/Siryu6/OpenRig/pull/332))
- *(audio)* delays and reverbs ring out across preset changes (spillover) ([#330](https://github.com/Siryu6/OpenRig/pull/330))
- *(audio)* per-block trails switch, endless tails capped at 30 s ([#328](https://github.com/Siryu6/OpenRig/pull/328))
- *(views)* drive transfer curve and tone-stack handles ([#326](https://github.com/Siryu6/OpenRig/pull/326))
- *(views)* filter cutoff and pitch shift views ([#324](https://github.com/Siryu6/OpenRig/pull/324))
- *(views)* draw LFO cycles on the tempo and reverb decay slopes ([#322](https://github.com/Siryu6/OpenRig/pull/322))
- *(store)* install plugins published as zip or tar.bz2 ([#311](https://github.com/Siryu6/OpenRig/pull/311))

### Fixed

- *(views)* draw sample-rate ranges, decimal bands and CAPS shelves right ([#336](https://github.com/Siryu6/OpenRig/pull/336))
- *(ui)* show the full source name on the Routing & EQ output strips ([#314](https://github.com/Siryu6/OpenRig/pull/314))
- build without the midi feature again ([#313](https://github.com/Siryu6/OpenRig/pull/313))
- *(plugins)* send tempo-synced ports one beat in their own unit ([#302](https://github.com/Siryu6/OpenRig/pull/302))

### Other

- callbacks per page, narrower chain internals, one tail limit ([#338](https://github.com/Siryu6/OpenRig/pull/338))
- split the big files (moves only) ([#334](https://github.com/Siryu6/OpenRig/pull/334))
- *(views)* one view per plugin, cached per scan, and seven more plugins drawn ([#320](https://github.com/Siryu6/OpenRig/pull/320))
- *(presets)* call setlists setlists in the code, stop writing the flat plugin list ([#318](https://github.com/Siryu6/OpenRig/pull/318))
- *(looper)* publish the looper status from the audio thread so the UI never takes its lock ([#316](https://github.com/Siryu6/OpenRig/pull/316))
- *(state)* read preset names and block URIs without cloning presets or the chain ([#309](https://github.com/Siryu6/OpenRig/pull/309))
- *(ui)* run page tasks through one job helper and batch store picture redraws ([#307](https://github.com/Siryu6/OpenRig/pull/307))
- share one HTTPS client and the count, size and date texts ([#305](https://github.com/Siryu6/OpenRig/pull/305))
- point user steps to the guide and keep the internals here ([#300](https://github.com/Siryu6/OpenRig/pull/300))

## [0.25.0](https://github.com/Siryu6/OpenRig/compare/v0.24.0...v0.25.0) - 2026-12-06

### Added

- *(midi)* navigate the screen with CC57 and CC58 like the encoder ([#298](https://github.com/Siryu6/OpenRig/pull/298))

## [0.24.0](https://github.com/Siryu6/OpenRig/compare/v0.23.1...v0.24.0) - 2026-12-05

### Added

- *(nam)* split normalize and input calibration, with the interface input level ([#295](https://github.com/Siryu6/OpenRig/pull/295))

## [0.23.1](https://github.com/Siryu6/OpenRig/compare/v0.23.0...v0.23.1) - 2026-12-04

### Fixed

- *(os)* Wi-Fi and USB Ethernet on most x86_64 PCs and dongles ([#292](https://github.com/Siryu6/OpenRig/pull/292))

### Other

- *(audio)* wait for the crew's workers instead of counting idle ones in the DSP pool test ([#293](https://github.com/Siryu6/OpenRig/pull/293))

## [0.23.0](https://github.com/Siryu6/OpenRig/compare/v0.22.2...v0.23.0) - 2026-12-03

### Added

- *(os)* say in pedalboard-report which GPU drives the display and when the fallback is on ([#290](https://github.com/Siryu6/OpenRig/pull/290))

### Fixed

- *(os)* Intel graphics on x86_64 with the real-time kernel ([#289](https://github.com/Siryu6/OpenRig/pull/289))
- *(os)* build the app after fontconfig and mesa3d it links ([#286](https://github.com/Siryu6/OpenRig/pull/286))
- use post-quantum hybrid key exchange for HTTPS ([#285](https://github.com/Siryu6/OpenRig/pull/285))

### Other

- add the OpenRig logo in SVG and PNG under brand/ ([#284](https://github.com/Siryu6/OpenRig/pull/284))

## [0.22.2](https://github.com/Siryu6/OpenRig/compare/v0.22.1...v0.22.2) - 2026-12-01

### Fixed

- *(rigs)* leave out the Pi's headphone and HDMI outputs on newer kernels ([#281](https://github.com/Siryu6/OpenRig/pull/281))

### Other

- *(rigs)* one prefix list for the ALSA drivers left out ([#283](https://github.com/Siryu6/OpenRig/pull/283))

## [0.22.1](https://github.com/Siryu6/OpenRig/compare/v0.22.0...v0.22.1) - 2026-11-30

### Fixed

- *(rigs)* detect the official Raspberry Pi Touch Displays ([#279](https://github.com/Siryu6/OpenRig/pull/279))

## [0.22.0](https://github.com/Siryu6/OpenRig/compare/v0.21.1...v0.22.0) - 2026-11-30

### Added

- openrig.eu account in Settings, with your board's hardware ([#276](https://github.com/Siryu6/OpenRig/pull/276))

### Fixed

- *(rigs)* word the board result for a site that always makes the board ([#278](https://github.com/Siryu6/OpenRig/pull/278))

## [0.21.1](https://github.com/Siryu6/OpenRig/compare/v0.21.0...v0.21.1) - 2026-11-30

### Fixed

- *(build)* update NeuralAudio so it builds with CMake 4.5 ([#273](https://github.com/Siryu6/OpenRig/pull/273))

### Other

- *(ui)* one text dialog for every name and password entry ([#269](https://github.com/Siryu6/OpenRig/pull/269))
- *(editor)* block settings wiring in its own module ([#270](https://github.com/Siryu6/OpenRig/pull/270))
- *(backup)* one rule for what a restore takes, leaves out or refuses ([#271](https://github.com/Siryu6/OpenRig/pull/271))

## [0.21.0](https://github.com/Siryu6/OpenRig/compare/v0.20.1...v0.21.0) - 2026-11-30

### Added

- *(browser)* favorite effects on the Add effect page ([#267](https://github.com/Siryu6/OpenRig/pull/267))
- *(routing)* named EQ profiles for the output EQ ([#265](https://github.com/Siryu6/OpenRig/pull/265))
- *(scenes)* keep or discard scene edits when leaving a scene ([#262](https://github.com/Siryu6/OpenRig/pull/262))
- *(rack)* add a new block right after the selected one ([#266](https://github.com/Siryu6/OpenRig/pull/266))
- *(editor)* save and load block settings under a name ([#264](https://github.com/Siryu6/OpenRig/pull/264))

### Fixed

- *(ui)* open the on-screen keyboard with the caret after the text ([#260](https://github.com/Siryu6/OpenRig/pull/260))
- *(backup)* restore a backup from a newer version, leaving out the files it does not know ([#261](https://github.com/Siryu6/OpenRig/pull/261))
- *(scenes)* keep the preset tempo when recalling a scene ([#259](https://github.com/Siryu6/OpenRig/pull/259))

### Other

- *(backup)* use made-up file names for the newer-version backup ([#268](https://github.com/Siryu6/OpenRig/pull/268))

## [0.20.1](https://github.com/Siryu6/OpenRig/compare/v0.20.0...v0.20.1) - 2026-11-30

### Fixed

- *(os)* keep long log messages whole in /var/log/messages ([#252](https://github.com/Siryu6/OpenRig/pull/252))
- *(nam)* load models saved as UTF-16 and say why a file cannot load ([#251](https://github.com/Siryu6/OpenRig/pull/251))

## [0.20.0](https://github.com/Siryu6/OpenRig/compare/v0.19.0...v0.20.0) - 2026-11-20

### Added

- *(hardware)* M5Stack 8Angle potentiometer board ([#249](https://github.com/Siryu6/OpenRig/pull/249))
- *(looper)* fixed loop length in bars ([#246](https://github.com/Siryu6/OpenRig/pull/246))

## [0.19.0](https://github.com/Siryu6/OpenRig/compare/v0.18.0...v0.19.0) - 2026-11-19

### Added

- *(os)* boot messages entry in a hidden GRUB menu on x86_64 ([#244](https://github.com/Siryu6/OpenRig/pull/244))

### Fixed

- *(os)* ship firmware for older Intel Wi-Fi chips on x86_64 ([#241](https://github.com/Siryu6/OpenRig/pull/241))

## [0.18.0](https://github.com/Siryu6/OpenRig/compare/v0.17.1...v0.18.0) - 2026-11-17

### Added

- *(ui)* search the Add effect page as you type ([#238](https://github.com/Siryu6/OpenRig/pull/238))

## [0.17.1](https://github.com/Siryu6/OpenRig/compare/v0.17.0...v0.17.1) - 2026-11-17

### Fixed

- *(os)* let the hotspot give the Wi-Fi card to a network being joined ([#235](https://github.com/Siryu6/OpenRig/pull/235))
- *(os)* keep chrony's state on /data owned by chrony across updates ([#233](https://github.com/Siryu6/OpenRig/pull/233))
- *(os)* keep the app's files on /data owned by its user across updates ([#230](https://github.com/Siryu6/OpenRig/pull/230))

## [0.17.0](https://github.com/Siryu6/OpenRig/compare/v0.16.0...v0.17.0) - 2026-11-16

### Added

- play a plugin switch from a momentary footswitch ([#228](https://github.com/Siryu6/OpenRig/pull/228))

### Fixed

- say "1 beat" and "2 beats" on unit labels ([#226](https://github.com/Siryu6/OpenRig/pull/226))

## [0.16.0](https://github.com/Siryu6/OpenRig/compare/v0.15.0...v0.16.0) - 2026-11-16

### Added

- draw a step grid view from a plugin's StepGrid stream ([#222](https://github.com/Siryu6/OpenRig/pull/222))
- print a plate name in its glitch style ([#221](https://github.com/Siryu6/OpenRig/pull/221))
- add a Pitch family for pitch shifters ([#215](https://github.com/Siryu6/OpenRig/pull/215))
- *(audio)* give plugins a running bar and beat position ([#214](https://github.com/Siryu6/OpenRig/pull/214))
- read the view, roles and strip controls OpenRig FX plugins state ([#209](https://github.com/Siryu6/OpenRig/pull/209))
- show OpenRig FX faces and badges in the Add effect page and the store ([#200](https://github.com/Siryu6/OpenRig/pull/200)) ([#201](https://github.com/Siryu6/OpenRig/pull/201))
- show signature OpenRig FX plugins as mini pedals in the rack ([#198](https://github.com/Siryu6/OpenRig/pull/198)) ([#199](https://github.com/Siryu6/OpenRig/pull/199))
- draw signature OpenRig FX plugins on their plate ([#197](https://github.com/Siryu6/OpenRig/pull/197))
- read OpenRig FX faceplates and give basic plugins their look ([#194](https://github.com/Siryu6/OpenRig/pull/194))

### Fixed

- show whole knob rows on plates and a legible page count ([#224](https://github.com/Siryu6/OpenRig/pull/224))
- give a plate without a view its height for its controls ([#218](https://github.com/Siryu6/OpenRig/pull/218))
- show the knob strip in the rack's order on the web remote ([#217](https://github.com/Siryu6/OpenRig/pull/217))
- show a drive's measured tone in a dark window on its plate ([#205](https://github.com/Siryu6/OpenRig/pull/205))
- show short modes of OpenRig FX plugins as a switch at every size ([#207](https://github.com/Siryu6/OpenRig/pull/207))

### Other

- fold the OpenRig FX look into the block face and colour rules ([#203](https://github.com/Siryu6/OpenRig/pull/203))

## [0.15.0](https://github.com/Siryu6/OpenRig/compare/v0.14.3...v0.15.0) - 2026-11-15

### Added

- *(lv2)* bypass plugins through their lv2:enabled port ([#174](https://github.com/Siryu6/OpenRig/pull/174))
- compensate plugin latency and report it to JACK ([#147](https://github.com/Siryu6/OpenRig/pull/147))
- back up and restore presets, setlists, rigs, loops and settings ([#138](https://github.com/Siryu6/OpenRig/pull/138))
- *(audio)* global output EQ and limiter per output ([#135](https://github.com/Siryu6/OpenRig/pull/135))

### Fixed

- *(hardware)* build with the gpio feature again, and check it in CI ([#186](https://github.com/Siryu6/OpenRig/pull/186))
- *(os)* vendor the app's crates before each build so pedalboard-rebuild sees a new Cargo.lock ([#184](https://github.com/Siryu6/OpenRig/pull/184))
- *(os)* give the app an OpenRig folder on ext4 USB drives ([#154](https://github.com/Siryu6/OpenRig/pull/154))
- drop the USB drive messages when the drive goes ([#152](https://github.com/Siryu6/OpenRig/pull/152))
- eject only the USB drive the panel shows ([#150](https://github.com/Siryu6/OpenRig/pull/150))
- *(os)* mount USB drives and eject them from the app ([#148](https://github.com/Siryu6/OpenRig/pull/148))
- *(ui)* draw rack wires as rectangles ([#143](https://github.com/Siryu6/OpenRig/pull/143))
- *(remote)* stop the Editor lagging on slow links ([#140](https://github.com/Siryu6/OpenRig/pull/140))

### Other

- build the app binary and its unit tests one at a time, so the Tests runner keeps enough memory ([#192](https://github.com/Siryu6/OpenRig/pull/192))
- *(ui)* wire block view handles and plots to PlotEvents once ([#188](https://github.com/Siryu6/OpenRig/pull/188))
- build the tests without debug info and with two jobs, so the runner keeps enough memory ([#190](https://github.com/Siryu6/OpenRig/pull/190))
- *(tone3000)* save model downloads through the shared download helper ([#182](https://github.com/Siryu6/OpenRig/pull/182))
- *(audio)* fold the guard and latency patch layers into the chain ([#172](https://github.com/Siryu6/OpenRig/pull/172))
- *(ui)* share the EQ curve builder and give EQ plots their own callbacks ([#170](https://github.com/Siryu6/OpenRig/pull/170))
- *(t3k)* one TONE3000 format table and one load rule ([#164](https://github.com/Siryu6/OpenRig/pull/164))
- *(os)* Linux 6.18.63 on x86_64, latest rpi-6.18.y on the Pi ([#180](https://github.com/Siryu6/OpenRig/pull/180))
- list the image's headless and remote features, drop the lilv bindings ([#162](https://github.com/Siryu6/OpenRig/pull/162))
- share the checked download and the encoder constants ([#178](https://github.com/Siryu6/OpenRig/pull/178))
- *(ui)* merge the duplicated UI glue and name the views ([#176](https://github.com/Siryu6/OpenRig/pull/176))
- *(drives)* one drive model for the rigs panel, backup and eject ([#168](https://github.com/Siryu6/OpenRig/pull/168))
- *(remote)* one frame pipeline for the Editor stream ([#166](https://github.com/Siryu6/OpenRig/pull/166))
- *(deps)* update crates, jack 0.14, argon2 0.6 and getrandom 0.4 ([#160](https://github.com/Siryu6/OpenRig/pull/160))
- *(remote)* send only the pixels that changed ([#158](https://github.com/Siryu6/OpenRig/pull/158))
- *(remote)* size the frame budget to the link ([#156](https://github.com/Siryu6/OpenRig/pull/156))
- *(remote)* encode Editor frames off the UI thread ([#145](https://github.com/Siryu6/OpenRig/pull/145))

## [0.14.3](https://github.com/Siryu6/OpenRig/compare/v0.14.2...v0.14.3) - 2026-11-14

### Fixed

- *(audio)* switch off a plugin that overruns the period now and then ([#130](https://github.com/Siryu6/OpenRig/pull/130))
- *(t3k)* load a capture in every block of its kind, whatever its gear ([#128](https://github.com/Siryu6/OpenRig/pull/128))

### Other

- Open the T3K browser on every gear, narrowed to the block's format ([#133](https://github.com/Siryu6/OpenRig/pull/133))

## [0.14.2](https://github.com/Siryu6/OpenRig/compare/v0.14.1...v0.14.2) - 2026-11-10

### Fixed

- *(rack)* draw the dragged block above the bottom panels and the trash ([#126](https://github.com/Siryu6/OpenRig/pull/126))
- *(ui)* show the encoder focus only while the encoder is in use ([#124](https://github.com/Siryu6/OpenRig/pull/124))

## [0.14.1](https://github.com/Siryu6/OpenRig/compare/v0.14.0...v0.14.1) - 2026-11-09

### Fixed

- *(audio)* switch off a plugin that overloads the CPU or puts out NaN ([#120](https://github.com/Siryu6/OpenRig/pull/120))

## [0.14.0](https://github.com/Siryu6/OpenRig/compare/v0.13.0...v0.14.0) - 2026-11-09

### Added

- *(looper)* click, multiply, half speed, waveform and saved loops ([#118](https://github.com/Siryu6/OpenRig/pull/118))
- *(ui)* reorganize Settings, Routing and Updates in the ⋮ menu, Hardware page ([#117](https://github.com/Siryu6/OpenRig/pull/117))
- *(remote)* full screen button in the web remote ([#114](https://github.com/Siryu6/OpenRig/pull/114))
- *(ui)* add a Quit OpenRig menu entry outside the OS image ([#115](https://github.com/Siryu6/OpenRig/pull/115))

### Fixed

- *(os)* wait for the Wi-Fi card before giving up on the hotspot ([#110](https://github.com/Siryu6/OpenRig/pull/110))
- *(os)* ship rtpmidid again by breaking its Kconfig dependency loop ([#107](https://github.com/Siryu6/OpenRig/pull/107)) ([#108](https://github.com/Siryu6/OpenRig/pull/108))
- *(remote)* draw rounded gradient shapes flat in the remote view ([#105](https://github.com/Siryu6/OpenRig/pull/105))

### Other

- *(remote)* stream the editor at 30 fps and draw right after input ([#112](https://github.com/Siryu6/OpenRig/pull/112))

## [0.13.0](https://github.com/Siryu6/OpenRig/compare/v0.12.1...v0.13.0) - 2026-11-09

### Added

- web remote control, phone or tablet as the pedal's screen ([#99](https://github.com/Siryu6/OpenRig/pull/99))
- network MIDI over RTP-MIDI with device approval ([#97](https://github.com/Siryu6/OpenRig/pull/97))

### Fixed

- *(os)* ship xkb keymap data so a physical keyboard no longer crashes the app ([#101](https://github.com/Siryu6/OpenRig/pull/101))

## [0.12.1](https://github.com/Siryu6/OpenRig/compare/v0.12.0...v0.12.1) - 2026-11-07

### Fixed

- *(os)* join WPA3 Wi-Fi networks and log why a join fails ([#94](https://github.com/Siryu6/OpenRig/pull/94))

## [0.12.0](https://github.com/Siryu6/OpenRig/compare/v0.11.0...v0.12.0) - 2026-11-07

### Added

- *(rigs)* find my rigs with /me/rigs and read favourited from the rig detail ([#91](https://github.com/Siryu6/OpenRig/pull/91))
- *(rigs)* browse, install, favourite and publish rigs on openrig.eu ([#89](https://github.com/Siryu6/OpenRig/pull/89))

## [0.11.0](https://github.com/Siryu6/OpenRig/compare/v0.10.1...v0.11.0) - 2026-11-06

### Added

- *(looper)* count-in and bar-quantized recording ([#81](https://github.com/Siryu6/OpenRig/pull/81)) ([#82](https://github.com/Siryu6/OpenRig/pull/82))
- *(rig)* export and import shareable rigs ([#85](https://github.com/Siryu6/OpenRig/pull/85))

### Fixed

- *(tone3000)* show the pictures TONE3000 now serves from assets.tone3000.com ([#84](https://github.com/Siryu6/OpenRig/pull/84))
- *(gpio)* leave GPIOs held by a driver alone ([#83](https://github.com/Siryu6/OpenRig/pull/83))

### Other

- *(release)* give the rig crate its own tag name so release-plz finds the app's releases ([#87](https://github.com/Siryu6/OpenRig/pull/87))
- point to docs.openrig.eu and Siryu6/openrig-doc ([#86](https://github.com/Siryu6/OpenRig/pull/86))

## [0.10.1](https://github.com/Siryu6/OpenRig/compare/v0.10.0...v0.10.1) - 2026-11-03

### Fixed

- *(os)* Raspberry Pi Touch Display 2 on the Pi 5 ([#79](https://github.com/Siryu6/OpenRig/pull/79))

## [0.10.0](https://github.com/Siryu6/OpenRig/compare/v0.9.0...v0.10.0) - 2026-11-01

### Added

- *(audio)* split branches run on two cores and long chains are cut into pipeline stages over up to 4 cores, with no added latency and sample-identical sound; Settings → Processing → DSP cores (Auto or 1–4), "· N cores" in the resource monitor ([#77](https://github.com/Siryu6/OpenRig/pull/77))
- *(os)* Settings → Audio & system: change pedalboard.txt from the screen (audio interface, sample rate, buffer, periods, screen rotation, Wi-Fi country) ([#77](https://github.com/Siryu6/OpenRig/pull/77))
- `pedalboard-bench`, in the images, times a rig of neural models offline ([#77](https://github.com/Siryu6/OpenRig/pull/77))

### Changed

- *(os)* the x86_64 image is built for x86-64-v3: neural models run about 1.8 times faster; it needs a CPU with AVX2 (Intel N100, Haswell or newer) ([#77](https://github.com/Siryu6/OpenRig/pull/77))
- structured logs, without time or colours under syslog ([#77](https://github.com/Siryu6/OpenRig/pull/77))

### Fixed

- a plugin that crashes in the audio callback no longer stops the audio: the dry signal plays and the chain is rebuilt ([#77](https://github.com/Siryu6/OpenRig/pull/77))
- no more crashes on bad input: presets, IR WAV files, plugin ranges, store index and archives, MIDI and I2C data, more than 16 audio ports ([#77](https://github.com/Siryu6/OpenRig/pull/77))
- a store index could write outside the cache, and a corrupt TONE3000 settings file could show a token in the logs ([#77](https://github.com/Siryu6/OpenRig/pull/77))

## [0.9.0](https://github.com/Siryu6/OpenRig/compare/v0.8.0...v0.9.0) - 2026-10-31

### Added

- *(ui)* presets and model fields in the strip, editor pages ([#76](https://github.com/Siryu6/OpenRig/pull/76))
- *(hardware)* external I2C encoders on the rack's knob strip ([#72](https://github.com/Siryu6/OpenRig/pull/72))
- *(ui)* add a block with the encoder alone ([#70](https://github.com/Siryu6/OpenRig/pull/70))
- *(rack)* pick a list option from a pull-up list in the knob strip ([#66](https://github.com/Siryu6/OpenRig/pull/66))
- *(editor)* arrange a plugin's parameters and its knob strip ([#65](https://github.com/Siryu6/OpenRig/pull/65))
- *(ui)* presets, Live page, looper and tuner with the encoder alone ([#64](https://github.com/Siryu6/OpenRig/pull/64))
- *(ui)* drive the editor and pages with the encoder alone ([#62](https://github.com/Siryu6/OpenRig/pull/62))
- *(editor)* browse the model folders, TONE3000 first in the list ([#49](https://github.com/Siryu6/OpenRig/pull/49))
- *(ui)* double tap a knob to reset it, hold it to compare A/B ([#51](https://github.com/Siryu6/OpenRig/pull/51))
- *(rack)* undo a removed block, remove it from the editor or by dragging ([#47](https://github.com/Siryu6/OpenRig/pull/47))
- *(os)* pedalboard-report for bug reports, speaker-test in the image

### Fixed

- *(ui)* break the top bar's compact/width binding loop
- *(ui)* keep the plugin editor's parameters visible on 800x480 screens

### Other

- *(deps)* move to Slint 1.18.1 and lilv 0.3.1 ([#75](https://github.com/Siryu6/OpenRig/pull/75))
- *(os)* build the app with Rust 1.99.1 ([#74](https://github.com/Siryu6/OpenRig/pull/74))
- build the tests with line tables only to stay within the runner's memory ([#73](https://github.com/Siryu6/OpenRig/pull/73))
- *(os)* move both images to Linux 6.18 ([#67](https://github.com/Siryu6/OpenRig/pull/67))
- *(store)* drop the unused bundle_path ([#71](https://github.com/Siryu6/OpenRig/pull/71))
- trim the UI's public surface and test-only helpers ([#69](https://github.com/Siryu6/OpenRig/pull/69))
- one atomic JSON save and load for every settings file ([#68](https://github.com/Siryu6/OpenRig/pull/68))
- Merge pull request #63 from Siryu6/fix/top-bar-binding-loop
- Merge pull request #61 from Siryu6/chore/deps-majors
- Merge pull request #60 from Siryu6/feat/model-folders
- *(deps)* update jack, thiserror, dirs, rppal, minisign-verify and blake2
- Merge pull request #57 from Siryu6/feat/delete-undo
- Merge pull request #59 from Siryu6/feat/param-reset-compare
- Merge pull request #58 from Siryu6/chore/neuralaudio-bump
- *(deps)* update NeuralAudio to b98dfbdfdc
- Merge pull request #56 from Siryu6/chore/deps-rust
- *(deps)* update Rust dependencies within semver ranges
- Merge pull request #55 from Siryu6/fix/editor-compact

## [0.8.0](https://github.com/Siryu6/OpenRig/compare/v0.7.0...v0.8.0) - 2026-10-28

### Added

- *(lv2)* load the factory presets of LV2 plugins
- *(lv2)* load files in LV2 plugins with file parameters

### Fixed

- *(ui)* keep the menu button on screen at 800x480

### Other

- Merge pull request #43 from Siryu6/feat/lv2-file-params

## [0.7.0](https://github.com/Siryu6/OpenRig/compare/v0.6.1...v0.7.0) - 2026-10-27

### Added

- *(tone3000)* select all the models of a page, 25 at a time
- *(tone3000)* search, ticked model downloads and request pacing
- *(tone3000)* sign in through the OpenRig application

## [0.6.1](https://github.com/Siryu6/OpenRig/compare/v0.6.0...v0.6.1) - 2026-10-22

### Fixed

- *(os)* keep every stereo pair of 8-output Pi 5 HATs after an xrun

## [0.6.0](https://github.com/Siryu6/OpenRig/compare/v0.5.0...v0.6.0) - 2026-10-22

### Added

- *(store)* install bundles from Debian packages

### Fixed

- *(plugins)* host the LV2 Worker so plugins needing work:schedule load ([#31](https://github.com/Siryu6/OpenRig/pull/31))

### Other

- Merge pull request #33 from Siryu6/feat/store-deb

## [0.5.0](https://github.com/Siryu6/OpenRig/compare/v0.4.0...v0.5.0) - 2026-10-20

### Added

- *(editor)* search in long lists of tones and presets ([#21](https://github.com/Siryu6/OpenRig/pull/21))
- *(nam)* EQ position Pre / Post on the amp blocks ([#23](https://github.com/Siryu6/OpenRig/pull/23))
- *(settings)* show the device IP addresses ([#20](https://github.com/Siryu6/OpenRig/pull/20))

### Fixed

- *(audio)* log the interface ports and the JACK connections ([#19](https://github.com/Siryu6/OpenRig/pull/19))

### Other

- Merge pull request #28 from Siryu6/feat/nam-eq-position
- Merge pull request #29 from Siryu6/fix/jack-connect-logging
- Merge pull request #30 from Siryu6/feat/choice-search

## [0.4.0](https://github.com/Siryu6/OpenRig/compare/v0.3.0...v0.4.0) - 2026-10-20

### Added

- *(store)* show plugin pictures in the rack and the Add effect page
- *(editor)* plugin views inferred from LV2 ports
- *(store)* install LV2 plugins from the signed catalog
- *(presets)* keep LV2 values by port symbol
- *(ui)* light theme

### Fixed

- *(editor)* clippy some_filter on the ratio handle

### Other

- community health files

## [0.3.0](https://github.com/Siryu6/OpenRig/compare/v0.2.0...v0.3.0) - 2026-10-18

### Added

- *(rack)* Send and Return blocks ([#9](https://github.com/Siryu6/OpenRig/pull/9))
- *(audio)* sends and returns on the blocks of a preset ([#9](https://github.com/Siryu6/OpenRig/pull/9))
- *(ui)* routing view for the inputs and outputs ([#9](https://github.com/Siryu6/OpenRig/pull/9))
- *(audio)* use every input and output of the interface ([#9](https://github.com/Siryu6/OpenRig/pull/9))

### Other

- inputs, outputs, sends and returns ([#9](https://github.com/Siryu6/OpenRig/pull/9))
- *(routing)* tidy the sends, returns and routing view ([#9](https://github.com/Siryu6/OpenRig/pull/9))
- point the README to openrig.eu and its user guide
- Merge pull request #7 from Siryu6/ci/shellcheck
- check the OS shell scripts with shellcheck

## [0.2.0](https://github.com/Siryu6/OpenRig/compare/v0.1.0...v0.2.0) - 2026-10-17

### Added

- in-app updates and hardware settings

### Other

- open release PRs only for feat, fix and perf commits
- save the compiler cache of the OS image builds

## [0.1.0](https://github.com/Siryu6/OpenRig/releases/tag/v0.1.0) - 2026-10-16

### Added

- *(tone3000)* follow the TONE3000 branding guidelines

### Other

- add PR checks, release-plz releases and release builds
- Import OpenRig
- Initial commit
