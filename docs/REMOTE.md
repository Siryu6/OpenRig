# Remote control

Use your phone or tablet as the pedal's screen. The pedal serves a small web
app; open it in any recent browser on the same network. It has two modes:

- **Editor**: the pedal's own UI, the same screens as on a touchscreen
  (rack, presets, store, settings…), drawn on the pedal and streamed to the
  browser. Taps, drags, scrolling and typing go back to the pedal. This is
  the main mode, and the only screen of a pedal running headless (no
  display, or `display=remote`).
  It needs a landscape view of at least 800 × 480 CSS pixels: a tablet, or a
  phone turned sideways.
- **Live**: a portrait page made for the stage: preset and scene switching,
  setlist slots, tap tempo, the tuner, the meters, and every block with its
  bypass and its controls: first its knob strip, in the rack's order (the
  plugin's `primary` controls first, unless the user arranged them), then
  all of them on demand.

A **Status** page shows the version, the pedal's addresses, the hotspot and
the devices signed in, and signs devices out.

The button at the right of the tabs puts the page in full screen (no
address bar, no system bars) and back, where the browser allows it: Android
browsers, desktop browsers and iPad. iPhone Safari has no full screen for
pages, so the button is not shown there.

The remote control is off until a password is set. Nothing of it runs while
it is off: no web server, no timers, no work in the UI's refresh.

## Set-up

Turning it on, from Settings → Remote control or from `pedalboard.txt`
before the first start, is in the user guide:
[Remote control](https://docs.openrig.eu/setup/remote/). Behind it:

- `remote_password`, `wifi_ssid` and `wifi_password` in `pedalboard.txt`
  are read at start. The pedal keeps the password as a hash and the Wi-Fi
  network as a NetworkManager profile on its data partition, then rewrites
  those lines as `remote_password=(saved)`, `wifi_ssid=(saved) Home` and
  `wifi_password=(saved)`: the card holds no secret afterwards.
  `remote_password=off` turns the remote control off (the password, the
  hotspot and every session go).
- Each pedal has its own name, `openrig-xxxx.local` (see
  [OS.md](OS.md)): avahi announces it on the network while the remote
  control is on, and the hotspot's DNS answers it, so
  `http://openrig-xxxx.local` opens the same pedal at home and on stage,
  next to its addresses and the hotspot's `http://10.42.0.1`.

## Where the screen is

`display` in `pedalboard.txt`:

| Value | |
|---|---|
| `auto` (default) | Any connected display, touchscreen or plain monitor. With no display connected, headless |
| `screen` | Always the display |
| `remote` | Headless: the UI runs offscreen and is streamed to the Editor in your browser; a connected display keeps the boot logo |

Headless, the app draws its UI in memory, never touches the display, and
streams it to the Editor tab. Footswitches, the encoder and MIDI drive that
same UI, so presets, scenes and the looper work exactly as with a screen,
and the Editor shows what they did. Without a remote control password
nobody can see it, but the pedal still plays and answers its footswitches
and MIDI; the log says to set `remote_password`.

A display without touch input (an HDMI monitor, a laptop's screen) shows the
UI too: a USB keyboard and mouse, the encoder, footswitches and MIDI control
it, and the remote's Live view works next to it. The phone is a remote, not a
replacement for a monitor someone plugged in. The Editor tab is only there
when the UI is headless: it is drawn on the display or in memory for the
browser, not both.

In `auto`, the app looks at the DRM connectors (`/sys/class/drm`;
writeback connectors are not displays). While only the firmware's
framebuffer is there (simpledrm, which reads connected with or without a
monitor) it waits up to 10 s for the real display driver (the Pi's vc4 and
Intel's i915 load as modules; a card without connectors, such as the Pi's
v3d GPU, does not count). The log says what it found:

```
No display: the UI runs headless, for the web remote reason=no display connected
UI on the display reason=display connected: HDMI-A-1
```

### When the display cannot be used

A display that cannot be opened never stops the pedal. With `screen`, or
`auto` when a connector reads connected but drawing on it fails, Slint's
KMS backend gives up (no connected connector, no renderer, the picture
refused). The app then starts again in place (the same process, so init
does not see it), headless, before the audio starts when the window could
not even be created; the session is kept either way:

```
The display cannot be opened: running headless until one is plugged in error=… displays=
No display: the UI runs headless, for the web remote reason=the display could not be opened: none connected
```

The connectors seen at that moment go to the new process
(`PEDALBOARD_DISPLAY_FAILED`): as long as they have not changed, the
display is not tried again, so the app can never restart in a loop.

While headless in `auto` or `screen`, a thread reads the connectors every
2 s. When a new one stays connected for two readings in a row (a cable
going in, not a glitch), and it is not the set that already failed, the
app saves the session, closes the audio and starts again in place, on the
display: audio stops for the few seconds of a start. Unplugging does
nothing: the UI stays where it is until the next start.

With no monitor, Slint's KMS backend used to log "Error reading DRM
resource handles: Permission denied". That was not a permission problem:
it tried every node of `/dev/dri` and reported only the last error, the
render node's (`renderD128` cannot drive a display and refuses mode
setting). Our copy of the backend (`third_party/i-slint-backend-linuxkms`,
`PATCHED.md`) tries the `card*` nodes only and reports each one's error,
e.g. "No connected display connector found".

## Hotspot

`remote_hotspot` in `pedalboard.txt` (also in Settings → Remote control):

| Value | |
|---|---|
| `auto` (default) | Started when the pedal has no Ethernet or Wi-Fi connection for 45 s. It stays on until you join a network from Settings → Wi-Fi, and starts again 45 s after that network is lost or the join fails |
| `on` | Always: the Wi-Fi card is the hotspot, it joins no network then |
| `off` | Never |

While the hotspot is on, the card is an access point and NetworkManager does
not scan. Joining a network from Settings → Wi-Fi takes the hotspot down
first, waits up to 15 s for a scan that sees the network, then joins it.

The network is `OpenRig-XXXX` (the same four characters as the pedal's name
`openrig-xxxx`), WPA2 (AES), its key the remote control password; the pedal
is `10.42.0.1`, also answered as `openrig-xxxx.local` and `openrig.local`,
and
gives addresses to the devices that join (NetworkManager's shared mode with
dnsmasq). It reaches nothing else: no Internet through the pedal. Wi-Fi
cards that cannot be an access point (some x86 ones) say so in Settings and
on the Status page; the remote control still works over Ethernet or Wi-Fi.

## On the phone's home screen

The remote can sit on a phone's home screen like an app and open its own
pedal directly, at home or on the hotspot, with no Internet and no screen on
the pedal. Steps for users: [Install the Editor on your phone](https://docs.openrig.eu/setup/home-screen/).

- **Add it from the pedal's name**, `http://<host name>.local`
  (`openrig-xxxx.local` on the pedalboard OS), shown first in Settings →
  Remote control and on the Status page. The home screen app opens the
  address it was added from. Added from `http://openrig-xxxx.local` it finds the
  pedal whatever its IP, and on the hotspot too (the hotspot's DNS answers
  the name). Added from an IP, it breaks when the router gives the pedal
  another one.
- **Opened by an address, the page offers the name.** When the page is
  opened by an IP or `openrig.local` (which only works on the hotspot), it
  loads an icon from `http://openrig-xxxx.local` first; if that works from
  this phone, a banner offers to open the remote there ("Not now" is
  remembered for that address). A phone that cannot resolve `.local` names
  never sees the offer. Cookies belong to an address: the user signs in
  again on the name.
- **Install hint.** On the name, signed in, 20 s after the remote opens and
  not already on the home screen, a small bar says how to add it: iPhone and
  iPad, Share → Add to Home Screen; Android, browser menu → Add to Home
  screen. Closed once, it never comes back; the Status page keeps the steps.
- **What the page gives the phone**: a manifest (`id`, `start_url` and
  `scope` `/`, name, theme, PNG icons 192 and 512 and a maskable 512), an
  `apple-touch-icon` (180 × 180), the Apple web app meta tags (capable,
  title, `black-translucent` status bar), `viewport-fit=cover` with the
  safe areas kept clear of the notch. The PNGs are made from `web/icon.svg`
  by `web/icons.sh` (rsvg-convert) and committed. Every file of `web/` is
  listed once in `src/remote/web.rs` (path, content type) and built into
  the program; a test fetches each one through the server's router and
  fails when a file of `web/` is missing from that table.

What browsers do with a local plain-HTTP page (checked December 2026):

| | iPhone / iPad | Android (Chrome) |
|---|---|---|
| Add to home screen | Share → Add to Home Screen, Safari and (iOS 16.4+) Chrome, Edge… | Menu → Add to Home screen |
| Opens as | A web app, full screen with the status bar ([WebKit, iOS 16.4](https://webkit.org/blog/13878/web-push-for-web-apps-on-ios-and-ipados/); every site by default since [iOS 26](https://webkit.org/blog/17333/webkit-features-in-safari-26-0/)) | A shortcut that opens a browser tab: installing as an app (WebAPK, install prompt) needs HTTPS ([web.dev](https://web.dev/articles/install-criteria)); the shortcut still takes the manifest's name, icon and `start_url` (Chromium source) |
| Display modes | `standalone`, `browser`; `fullscreen` falls back to `standalone` ([firt.dev](https://firt.dev/notes/pwa-ios/)) | Browser tab only on HTTP |
| Icon | `apple-touch-icon` first, then the manifest's | Manifest, maskable preferred ([web.dev](https://web.dev/articles/maskable-icon)) |
| `.local` names | Bonjour, always; Safari needs no Local Network permission, Chrome asks for it ([TN3179](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy)) | Android 12 and later (mDNS in the system resolver, [AOSP](https://source.android.com/docs/core/ota/modular-system/dns-resolver)), not over a VPN; Chrome sends `.local` to the system resolver even with Secure DNS. Android 11 and older: the address, or the hotspot (its DNS answers the name) |
| Pedal not reachable | The system's "cannot open the page" screen | Chrome's error page |

No service worker on plain HTTP (they need a secure context), so there is
no offline page: when the pedal is off or on another network, the phone
shows its own error. The docs and the Status page say what to do: same
network as the pedal, or its hotspot `OpenRig-XXXX`, where the name works
too (`http://10.42.0.1` always does).

Other devices on a LAN do the same: Volumio (`volumio.local`, its hotspot
at 192.168.211.1), MOD Dwarf (`moddwarf.local` or 192.168.51.1 over USB),
WLED (`<name>.local`, its access point at 4.3.2.1), Pi-hole (`pi.hole`,
answered by its own DNS like our hotspot). Home Assistant gets an installed
app on Android only over HTTPS and steers users to its native app.

## Security

What it protects against: someone on the same network, or a web page open
in the phone's browser, taking control of the pedal or reading the
password.

- Off by default. The password is 8 to 63 characters, kept as an Argon2id
  hash (`remote.json` in the data directory, mode 0600). It is not written
  in any log, and leaves the card at the first start.
- Signing in gives a random 256-bit session in an `HttpOnly`,
  `SameSite=Strict` cookie. Sessions live in memory only: a restart, a new
  password, Turn off or "Sign out all devices" end them all. 32 at most;
  unused for 30 days, one ends.
- Wrong passwords slow down: three are free, then 1 s, 2 s, 4 s… up to
  5 min before the next try, for everyone (a single pedal, few users). One
  password check runs at a time.
- Only clients with a private, link-local or loopback address are served
  (10/8, 172.16/12, 192.168/16, 169.254/16, 127/8, fc00::/7, fe80::/10).
- The `Host` header must be an IP address or one of the pedal's names
  (`openrig.local`, `openrig`, its host name with and without `.local`,
  `localhost`): another site's name resolving to the pedal is refused (DNS
  rebinding). Changes and the WebSocket need an `Origin` of the same host
  (no cross-site requests).
- Backups (Status page): `GET /api/backup` and `POST /api/restore` need a
  session; the upload also needs the same `Origin`. A backup never holds
  the password, and an uploaded one is checked in full before the pedal
  restarts to restore it. See [BACKUP.md](BACKUP.md).
- Strict Content-Security-Policy (`default-src 'self'`, no inline script;
  images may also come from the pedal's own name, for the check above),
  `X-Frame-Options: DENY`, `nosniff`, no referrer, no caching. Only the PNG
  icons may be loaded by another origin (`Cross-Origin-Resource-Policy:
  cross-origin`); the rest is `same-origin`.
- `GET /api/session` tells the pedal's name before signing in, as mDNS
  already does on the network; nothing else is shown without a session.

Limits:

- The hotspot's NetworkManager profile holds its key (the password) in
  clear, readable by root only, as for any saved Wi-Fi network.
- Plain HTTP. On the pedal's hotspot the WPA2 key encrypts the traffic; on
  someone else's Wi-Fi (a venue, a hotel), other devices on that network
  can see what the pedal and your phone exchange, the password included
  when you sign in. Use the hotspot or a network you trust. The app says so.
- Anyone with the password controls the whole pedal, settings included.
- The hotspot key is the password: share the hotspot, share the control.

## How it works

- A Rust web server (axum, on a thread of its own with a single-threaded
  tokio runtime) on port 80. The OS launcher grants the app only
  `CAP_NET_BIND_SERVICE` for it; without it the server falls back to 8080.
  `PEDALBOARD_REMOTE_PORT` sets another port.
- The page is static HTML, CSS and JavaScript built into the binary (no
  build step, no framework). One WebSocket carries everything: the state as
  JSON (sent when it changes, at most 4 times a second), the meters and tuner
  at 10 Hz while a client is connected (the tuner only runs while a client
  shows it), commands back, and the Editor's frames.
- Commands run on the UI thread through the same code as the touchscreen and
  MIDI: loading a preset, a scene, a setlist slot, bypass, a control, tap
  tempo. Two writers to the same control: the last one wins, except that a
  control held on the touchscreen ignores the remote for 300 ms.
- Hardware controllers: the state's `live` field holds the Live page as the
  screen shows it, so a bridge can light footswitch LEDs or fill scribble
  strips without its own copy of the assignment rules. `mode` is `scenes`,
  `stomp` or `setlist`; `tiles` has one entry per slot (slot 0 first) with
  `title`, `subtitle`, `active` (LED lit), `empty` (nothing on it), `color`
  (`#rrggbb`, the block's colour in stomp mode), `switch` (the physical
  footswitch number, `null` for none or the tap switch) and `momentary`.
  An LED can then be off when `empty`, dim in `color` when not `active`,
  bright when `active`. It changes whenever the screen does, from any
  source (screen, MIDI, footswitches, the web page).
- Editor: without a display, the app uses a Slint platform of its own: a
  window drawn in memory by the software renderer, at the size the browser
  asks for (800 × 480 to 1920 × 1200 CSS pixels; one window for all clients,
  the last resize wins).
- High-density screens (a phone, a Retina display): the page also sends how
  many device pixels show one pixel of the window once it fits the view
  (`devicePixelRatio` times the fit). The pedal draws the window that much
  larger with Slint's scale factor, so each pixel it sends is one pixel of
  the screen and text is sharp; the layout keeps the same size in CSS
  pixels. The scale is at least 1 and is lowered until the picture has
  at most 1920 × 1200 pixels, the cost of the largest window: a phone in
  landscape (932 × 480, about 2.4 wanted) is drawn at 2.26, nearly its full
  density, a 1440 × 900 laptop at 1.4 instead of 2. Pointer positions come back in picture pixels
  and are divided by the scale. Nothing is drawn while no client shows the Editor; then at
  most about 30 frames per second, and only the areas that changed. After
  a tap, drag or key, the frame showing its effect is sent as soon as the
  UI has handled it instead of waiting for the next slot. Drawn in memory,
  the UI turns on `Features.flat`: knobs, footswitches and rack blocks are
  drawn flat, without their rounded gradients, which the software renderer
  would draw without the rounded corners. Small areas go as
  PNG, larger ones as JPEG (quality 80); the limit is in pixels of the UI,
  so a knob stays PNG on a high-density screen. `PEDALBOARD_REMOTE_FRAMES=png` or
  `jpeg` forces one. A frame is a 14-byte header (format, position, window
  size) and the picture; pointer and key events come back as JSON.
- Pictures are encoded on a thread of their own: the UI thread only draws
  and copies the changed areas. While a frame is being encoded, the UI keeps
  drawing and the next frame takes everything that changed meanwhile.
- Only pixels that changed are sent: the areas Slint redraws are compared
  with the last picture sent and trimmed (a label redrawn as it was goes
  nowhere), and areas close to each other go as one picture. A knob drag
  sends one picture per frame, not three. A page that starts showing the
  Editor, or a new window size, gets the whole window; for a new page it
  comes from the picture already drawn, without drawing it again.
- One pipeline (`src/remote/frames.rs`): draw, compare with what was sent,
  copy the areas, encode them, then each page's flow control decides
  whether the picture goes. What a page misses comes back as a request for
  the next picture, with the window size and keyframes the pages ask for.
- Flow control: the page acknowledges each frame once drawn. The pedal
  measures how fast the page gets its messages (the bytes delivered over
  the time they took, the highest rate of the last 2 s) and the shortest
  round trip, and allows about 100 ms of data on the way (or two round
  trips, if longer), between 8 and 256 KiB. State and meter messages count
  too: while the budget is used, the state waits (the latest one goes) and
  meters are skipped. Past the budget, pictures are held back and their
  area is sent again, as it is then, once the page caught up. The areas of
  one picture go together. A slow link (weak Wi-Fi) or a slow phone gets
  fewer frames, never late ones.
- The sockets send small messages at once (`TCP_NODELAY`): a knob or a
  meter does not wait for the acknowledgement of the previous frame.

Cargo features: `remote` (the server and the Live view) and `headless` (the
Editor's renderer), both on by default and in the OS image.

| Variable | Default | Purpose |
|---|---|---|
| `PEDALBOARD_DISPLAY` | `auto` | `auto`, `screen` or `remote` (set from `display` by the OS launcher) |
| `PEDALBOARD_DISPLAY_FAILED` | | Set by the app itself when it starts again headless: the connectors that could not be opened |
| `PEDALBOARD_REMOTE_PORT` | `80`, then `8080` | Port of the web server |
| `PEDALBOARD_REMOTE_FRAMES` | `auto` | `png` or `jpeg`: one format for every frame |
| `PEDALBOARD_REMOTE_STATUS` | unset | File where the app writes its remote control status (read by `pedalboard-report`) |

## Measures

x86_64 image in QEMU (4 cores, KVM, JACK 1024 × 3), release build, CPU of
the app process (100 % = one core):

| | CPU |
|---|---|
| Remote control off, UI on a 1280 × 800 display | 6.3 % |
| On, UI on the same display, no client | 6.2 % |
| On, no display, no client | 1.2 % |
| Live view open | 1.4 % |
| Live view, tuner on | 1.4 % |
| Editor open, nothing moving | 2.3 % |
| Editor, tapping and dragging | 2.9 % |

The Editor sends 10 to 15 KiB per changed area; a still screen sends only
what moves (the meters, the DSP load: about 2 KiB a second).

Delay of the Editor (WebSocket ping behind the frames, x86_64 desktop,
1280 × 800, a page change every 0.5 s or a knob dragged; the link is a
reader limited to a given speed):

| | Before | After |
|---|---|---|
| Fast link, page changes, 95th percentile | 41 ms | 0.4 ms |
| 150 KB/s, knob dragged, median | 5.5 s, growing | 0.21 s |
| 60 KB/s, page changes, median | 2.6 s, growing | 0.27 s |

High-density screens (x86_64 desktop, release build, a 932 × 480 window as
on a phone in landscape; the CPU of the app process, 100 % = one core, and
what the Editor sends):

| | Scale 1 | Scale 2.26 (5.1 × the pixels) |
|---|---|---|
| Page changes, every 0.5 s | 1.7 %, 44 KiB/s | 4.2 %, 138 KiB/s |
| Small changes (a button, 3 a second) | 1.2 %, 18 KiB/s | 2.4 %, 51 KiB/s |
| List scrolled | 7 %, 0.4 MB/s | 18 %, 1.1 MB/s |
| Largest picture | 32 KiB | 132 KiB |

The cost grows with the pixels, up to that of a 1920 × 1200 window, the
largest the Editor already allowed; flow control lowers the frame rate of
a link or phone that cannot keep up.

## Troubleshooting

- `pedalboard-report` has a "Remote control" section: the app's status, the
  hotspot's, whether a password is set, and the hotspot's log.
- "Remote control: listening on port 8080": the app did not get port 80; open
  `http://<address>:8080`.
- The page says "Signed out": the password changed or the devices were
  signed out; sign in again.
