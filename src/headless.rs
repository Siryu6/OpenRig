//! The app without a display: the UI is drawn in memory by Slint's
//! software renderer and streamed to the full editor of the web remote,
//! whose pointer and keys come back as window events.
//!
//! A Slint platform of its own: one window (MinimalSoftwareWindow, which
//! keeps its picture and reports the areas that changed), and an event
//! loop running Slint's timers and the closures of other threads. Nothing
//! is drawn while no client shows the full editor; then at most `FRAME`
//! apart, and only what changed. Input from the client cuts the wait
//! short: the picture showing its effect leaves as soon as the UI has
//! handled it (no closer than `INPUT_FRAME` to the last one, see Pacer).
//! Pictures are encoded on a thread of their own (see Encoder).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{EventLoopProxy, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{LogicalPosition, PhysicalSize, PlatformError, Rgb8Pixel};
use tracing::{debug, info, warn};

use pedalboard::remote::frames::{self, Areas, Encoding, Rect, Sent, WindowSize};
use pedalboard::remote::protocol::{Command, PointerKind};
use pedalboard::remote::Remote;

use crate::zoom;

/// Pictures at most this often (about 30 per second): animations and
/// changes nobody asked for
const FRAME: Duration = Duration::from_millis(33);
/// After input, the next picture waits only this long since the last one
/// (moves come at most once per browser frame, so about 60 per second)
const INPUT_FRAME: Duration = Duration::from_millis(16);
/// Window until a client asks for one
pub const DEFAULT_SIZE: WindowSize = WindowSize {
    width: 1024,
    height: 600,
    scale: 1.0,
};

enum Event {
    Invoke(Box<dyn FnOnce() + Send>),
    Quit,
}

struct Proxy(mpsc::Sender<Event>);

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        self.0
            .send(Event::Quit)
            .map_err(|_| slint::EventLoopError::EventLoopTerminated)
    }

    fn invoke_from_event_loop(
        &self,
        event: Box<dyn FnOnce() + Send>,
    ) -> Result<(), slint::EventLoopError> {
        self.0
            .send(Event::Invoke(event))
            .map_err(|_| slint::EventLoopError::EventLoopTerminated)
    }
}

thread_local! {
    /// The window, for input from the remote (UI thread)
    static WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
    /// The remote to stream to, once it runs
    static STREAM: RefCell<Option<Arc<Remote>>> = const { RefCell::new(None) };
    /// The pointer is down (a press not released yet)
    static PRESSED: Cell<bool> = const { Cell::new(false) };
    /// Input arrived since the last frame: draw its effect without waiting
    static INPUT: Cell<bool> = const { Cell::new(false) };
    /// The window as the pages asked for it, before the screen zoom (its
    /// picture is `physical()` pixels)
    static WINDOW_SIZE: Cell<WindowSize> = const { Cell::new(DEFAULT_SIZE) };
}

struct HeadlessPlatform {
    window: Rc<MinimalSoftwareWindow>,
    sender: mpsc::Sender<Event>,
    receiver: RefCell<Option<mpsc::Receiver<Event>>>,
}

impl Platform for HeadlessPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.sender.clone())))
    }

    fn run_event_loop(&self) -> Result<(), PlatformError> {
        let receiver = self
            .receiver
            .borrow_mut()
            .take()
            .ok_or_else(|| PlatformError::Other("event loop already ran".into()))?;
        let mut screen = Screen::new(self.window.clone());
        loop {
            slint::platform::update_timers_and_animations();
            let next_frame = screen.frame();
            let mut wait = slint::platform::duration_until_next_timer_update()
                .unwrap_or(Duration::from_secs(1));
            if let Some(next) = next_frame {
                wait = wait.min(next);
            }
            match receiver.recv_timeout(wait) {
                Ok(Event::Invoke(f)) => f(),
                Ok(Event::Quit) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            // Everything waiting, then timers again
            loop {
                match receiver.try_recv() {
                    Ok(Event::Invoke(f)) => f(),
                    Ok(Event::Quit) => return Ok(()),
                    Err(_) => break,
                }
            }
        }
        Ok(())
    }
}

/// The picture of the window, streamed when clients want it: drawn on
/// the UI thread, the areas the pages do not have copied out, encoded on
/// a thread of its own (see remote::frames for the whole pipeline)
struct Screen {
    window: Rc<MinimalSoftwareWindow>,
    pixels: Vec<Rgb8Pixel>,
    /// The screen zoom it is drawn with
    zoom: f32,
    /// Areas the renderer redrew, reused
    drawn: Vec<Rect>,
    sent: Sent<Rgb8Pixel>,
    pacer: Pacer,
    encoding: Encoding,
    encoder: Encoder,
    stats: Stats,
}

/// Frames and bytes sent, time spent on the UI thread and in the encoder,
/// logged every minute
struct Stats {
    frames: usize,
    bytes: usize,
    ui: Duration,
    ui_max: Duration,
    encode: Duration,
    encode_max: Duration,
    since: Instant,
}

impl Stats {
    fn new() -> Self {
        Self {
            frames: 0,
            bytes: 0,
            ui: Duration::ZERO,
            ui_max: Duration::ZERO,
            encode: Duration::ZERO,
            encode_max: Duration::ZERO,
            since: Instant::now(),
        }
    }

    fn encoded(&mut self, done: &Done) {
        self.frames += done.frames;
        self.bytes += done.bytes;
        self.encode += done.spent;
        self.encode_max = self.encode_max.max(done.spent);
    }

    fn drawn(&mut self, spent: Duration) {
        self.ui += spent;
        self.ui_max = self.ui_max.max(spent);
        if self.since.elapsed() > Duration::from_secs(60) {
            let ms = |d: Duration| d.as_millis() as u64;
            info!(
                frames = self.frames,
                kib = self.bytes / 1024,
                ui_ms = ms(self.ui),
                ui_max_ms = ms(self.ui_max),
                encode_ms = ms(self.encode),
                encode_max_ms = ms(self.encode_max),
                seconds = self.since.elapsed().as_secs(),
                "Remote screen stream"
            );
            *self = Self::new();
        }
    }
}

/// When the next picture may go: at most every FRAME, sooner after input
struct Pacer {
    /// When the last picture went
    last: Instant,
}

impl Pacer {
    fn new(now: Instant) -> Self {
        Self { last: now - FRAME }
    }

    /// How long until a picture may go, None when it may now
    fn wait(&self, now: Instant, input: bool) -> Option<Duration> {
        let gap = if input { INPUT_FRAME } else { FRAME };
        gap.checked_sub(now.saturating_duration_since(self.last))
            .filter(|wait| !wait.is_zero())
    }

    fn sent(&mut self, now: Instant) {
        self.last = now;
    }
}

/// A picture for the encoder: the pixels of its areas (see Areas::pack)
struct Job {
    pixels: Vec<Rgb8Pixel>,
    areas: Areas,
    window: (usize, usize),
    /// The scale it was drawn at
    scale: f32,
    encoding: Encoding,
    remote: Arc<Remote>,
}

/// A job done: its buffer, to reuse, and what it cost
struct Done {
    pixels: Vec<Rgb8Pixel>,
    frames: usize,
    bytes: usize,
    spent: Duration,
}

/// Encode a job and send its frames, together: the areas of a picture
/// reach the page together. `rgb` is the encoder's own buffer.
fn encode(job: Job, rgb: &mut Vec<u8>) -> Done {
    let started = Instant::now();
    let picture = frames::encode_picture(
        &job.pixels,
        &job.areas,
        job.window,
        job.encoding,
        job.scale,
        rgb,
    );
    let frames = picture.len();
    let bytes = picture.iter().map(|frame| frame.message.len()).sum();
    job.remote.publish_picture(picture);
    Done {
        pixels: job.pixels,
        frames,
        bytes,
        spent: started.elapsed(),
    }
}

/// Encodes pictures on a thread of its own, so a large one (a page change
/// in a big window takes tens of ms) never holds up the UI. One job at a
/// time: while it runs, the UI keeps drawing into its window and the next
/// picture takes all that changed meanwhile. Its buffer comes back with
/// each job done, so the memory stays that of one picture.
struct Encoder {
    worker: Option<(mpsc::Sender<Job>, mpsc::Receiver<Done>)>,
    /// Buffer of the next job: None while a job runs
    idle: Option<Vec<Rgb8Pixel>>,
    /// Encoder buffer when there is no thread (encoding on the UI thread)
    rgb: Vec<u8>,
}

impl Encoder {
    fn new() -> Self {
        let (jobs, job_receiver) = mpsc::channel::<Job>();
        let (done_sender, done) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("remote-encode".into())
            .spawn(move || {
                let mut rgb = Vec::new();
                for job in job_receiver {
                    if done_sender.send(encode(job, &mut rgb)).is_err() {
                        break;
                    }
                    // Wake the UI loop: changes may wait for the next frame
                    let _ = slint::invoke_from_event_loop(|| {});
                }
            });
        let worker = match spawned {
            Ok(_) => Some((jobs, done)),
            Err(e) => {
                warn!("No encoder thread, encoding on the UI thread: {e}");
                None
            }
        };
        Self {
            worker,
            idle: Some(Vec::new()),
            rgb: Vec::new(),
        }
    }

    /// The buffer for a new job, None while one runs
    fn ready(&mut self, stats: &mut Stats) -> Option<Vec<Rgb8Pixel>> {
        if self.idle.is_none() {
            let (_, done) = self.worker.as_ref()?;
            match done.try_recv() {
                Ok(done) => self.finished(done, stats),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    warn!("Encoder thread gone, encoding on the UI thread");
                    self.worker = None;
                    self.idle = Some(Vec::new());
                }
            }
        }
        self.idle.take()
    }

    /// The buffer back, unused
    fn unused(&mut self, pixels: Vec<Rgb8Pixel>) {
        self.idle = Some(pixels);
    }

    fn start(&mut self, job: Job, stats: &mut Stats) {
        let job = match &self.worker {
            Some((jobs, _)) => match jobs.send(job) {
                Ok(()) => return,
                Err(mpsc::SendError(job)) => job,
            },
            None => job,
        };
        let done = encode(job, &mut self.rgb);
        self.finished(done, stats);
    }

    fn finished(&mut self, done: Done, stats: &mut Stats) {
        stats.encoded(&done);
        self.idle = Some(done.pixels);
    }
}

impl Screen {
    fn new(window: Rc<MinimalSoftwareWindow>) -> Self {
        Self {
            window,
            pixels: Vec::new(),
            zoom: 1.0,
            drawn: Vec::new(),
            sent: Sent::default(),
            pacer: Pacer::new(Instant::now()),
            encoding: Encoding::from_env(),
            encoder: Encoder::new(),
            stats: Stats::new(),
        }
    }

    /// Draw and send what changed, when a client streams and the last
    /// picture is old enough. Returns how long to wait for the next one.
    fn frame(&mut self) -> Option<Duration> {
        let remote = STREAM.with(|s| s.borrow().clone())?;
        if !remote.stream_wanted() {
            return None;
        }
        if let Some(wait) = self.pacer.wait(Instant::now(), INPUT.with(Cell::get)) {
            return Some(wait);
        }
        // The encoder wakes the loop when it is done with the last picture
        let Some(mut packed) = self.encoder.ready(&mut self.stats) else {
            return Some(FRAME);
        };
        let requests = remote.take_requests();
        let last_size = window_size();
        let size = requests.size.unwrap_or(last_size);
        let zoom = zoom::factor(size.width as f32, size.height as f32);
        if size != last_size || zoom != self.zoom {
            let (w, h) = size.physical();
            info!(
                width = size.width,
                height = size.height,
                scale = %format_args!("{:.2}", size.scale),
                zoom = %format_args!("{zoom:.2}"),
                "Remote screen resized"
            );
            WINDOW_SIZE.with(|s| s.set(size));
            self.zoom = zoom;
            // The scale first: the size is turned into logical pixels with it
            self.window.dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: size.scale * zoom,
            });
            self.window.set_size(PhysicalSize::new(w, h));
            self.window.request_redraw();
        }
        INPUT.with(|i| i.set(false));
        let (w, h) = size.physical();
        let (w, h) = (w as usize, h as usize);
        if self.pixels.len() != w * h {
            self.pixels.resize(w * h, Rgb8Pixel::default());
            self.window.request_redraw();
        }
        let started = Instant::now();
        let (pixels, drawn) = (&mut self.pixels, &mut self.drawn);
        drawn.clear();
        self.window.draw_if_needed(|renderer| {
            let region = renderer.render(pixels, w);
            drawn.extend(region.iter().map(|(origin, size)| Rect {
                x: origin.x.max(0) as usize,
                y: origin.y.max(0) as usize,
                width: size.width as usize,
                height: size.height as usize,
            }));
        });
        let areas = self
            .sent
            .update(&self.pixels, (w, h), &self.drawn, &requests);
        if areas.is_empty() {
            self.encoder.unused(packed);
            // Nothing to send: look again soon (an animation may be running)
            return Some(if self.window.has_active_animations() {
                FRAME
            } else {
                FRAME * 2
            });
        }
        // Only the areas sent leave the window
        areas.pack(&self.pixels, w, &mut packed);
        let job = Job {
            pixels: packed,
            areas,
            window: (w, h),
            scale: size.scale * zoom,
            encoding: self.encoding,
            remote,
        };
        self.encoder.start(job, &mut self.stats);
        self.pacer.sent(Instant::now());
        self.stats.drawn(started.elapsed());
        Some(FRAME)
    }
}

/// Make the app headless: call before the UI is created
pub fn install() -> Result<(), PlatformError> {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    let (width, height) = DEFAULT_SIZE.physical();
    window.set_size(PhysicalSize::new(width, height));
    WINDOW.with(|w| *w.borrow_mut() = Some(window.clone()));
    let (sender, receiver) = mpsc::channel();
    slint::platform::set_platform(Box::new(HeadlessPlatform {
        window,
        sender,
        receiver: RefCell::new(Some(receiver)),
    }))
    .map_err(|e| PlatformError::Other(format!("{e}")))
}

/// Whether the UI is drawn in memory
pub fn running() -> bool {
    WINDOW.with(|w| w.borrow().is_some())
}

/// The window as the pages asked for it, before the screen zoom (UI thread)
pub fn window_size() -> WindowSize {
    WINDOW_SIZE.with(Cell::get)
}

/// Redraw with the screen zoom just set (UI thread)
pub fn apply_zoom() {
    INPUT.with(|i| i.set(true));
}

/// Stream the window to the clients of `remote` that want it
pub fn stream_to(remote: Option<Arc<Remote>>) {
    STREAM.with(|s| *s.borrow_mut() = remote);
}

/// Pointer or key from the full editor (UI thread)
pub fn input(command: Command) {
    let Some(window) = WINDOW.with(|w| w.borrow().clone()) else {
        return;
    };
    let event = match command {
        Command::Pointer { kind, x, y, dx, dy } => {
            // The page sends picture pixels
            let scale = window.window().scale_factor();
            let position = LogicalPosition::new(x / scale, y / scale);
            match kind {
                PointerKind::Down => {
                    PRESSED.with(|p| p.set(true));
                    WindowEvent::PointerPressed {
                        position,
                        button: PointerEventButton::Left,
                    }
                }
                PointerKind::Up => {
                    PRESSED.with(|p| p.set(false));
                    WindowEvent::PointerReleased {
                        position,
                        button: PointerEventButton::Left,
                    }
                }
                PointerKind::Move => WindowEvent::PointerMoved { position },
                PointerKind::Scroll => {
                    // Wheel steps come in the page's pixels: the same
                    // distance on the page at any zoom
                    let size = window_size();
                    let zoom = zoom::factor(size.width as f32, size.height as f32);
                    WindowEvent::PointerScrolled {
                        position,
                        delta_x: dx / zoom,
                        delta_y: dy / zoom,
                    }
                }
                PointerKind::Leave => {
                    // A press the page lost (finger off the canvas) ends here
                    if PRESSED.with(|p| p.replace(false)) {
                        window.dispatch_event(WindowEvent::PointerReleased {
                            position,
                            button: PointerEventButton::Left,
                        });
                    }
                    WindowEvent::PointerExited
                }
            }
        }
        Command::Key { text, down } => {
            let text: slint::SharedString = text.into();
            if down {
                WindowEvent::KeyPressed { text }
            } else {
                WindowEvent::KeyReleased { text }
            }
        }
        other => {
            debug!(?other, "Not an input event");
            return;
        }
    };
    window.dispatch_event(event);
    // The loop draws right after this (it runs frame() once the events
    // waiting are handled): show the result without the full period
    INPUT.with(|i| i.set(true));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_shortens_the_wait_for_the_next_picture() {
        let start = Instant::now();
        let mut pacer = Pacer::new(start);
        assert_eq!(pacer.wait(start, false), None, "the first one goes at once");
        pacer.sent(start);
        let ms = Duration::from_millis;
        assert_eq!(pacer.wait(start + ms(10), false), Some(FRAME - ms(10)));
        assert_eq!(pacer.wait(start + ms(10), true), Some(INPUT_FRAME - ms(10)));
        assert_eq!(pacer.wait(start + INPUT_FRAME, true), None);
        assert_eq!(pacer.wait(start + FRAME, false), None);
        // Still a cap: never a picture per event
        assert!(INPUT_FRAME >= ms(8) && INPUT_FRAME < FRAME);
    }
}
