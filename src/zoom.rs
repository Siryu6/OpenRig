//! Screen zoom: the whole UI drawn larger, `display_zoom` of
//! pedalboard.txt (Settings → Audio & system), in percent. The UI needs
//! 800 x 480 of its own pixels: a zoom that leaves less is brought down to
//! what fits, so no setting can push a control off the screen.
//!
//! Only where the app owns the whole display (the OS image) or draws in
//! memory for the web remote. A desktop window takes its scale from the
//! desktop, or from `SLINT_SCALE_FACTOR`.

use std::cell::Cell;

use slint::platform::WindowEvent;
use slint::ComponentHandle;
use tracing::info;

use crate::App;

/// Smallest window the pages are laid out for (min-width and min-height in
/// ui/app.slint)
const SMALLEST: (f32, f32) = (800.0, 480.0);

thread_local! {
    /// The zoom asked for, in percent (UI thread)
    static ZOOM: Cell<u32> = const { Cell::new(100) };
}

/// Largest zoom, in percent, that fits a window of `width` x `height`
/// pixels (at zoom 100); never under 100
pub fn largest(width: f32, height: f32) -> u32 {
    let fit = (width / SMALLEST.0).min(height / SMALLEST.1);
    ((fit * 100.0).floor() as u32).max(100)
}

/// `percent` brought down to what fits a window of `width` x `height`
/// pixels (at zoom 100)
fn fitting(percent: u32, width: f32, height: f32) -> u32 {
    percent.clamp(100, largest(width, height))
}

/// What the zoom asked for multiplies the scale by, in a window of `width`
/// x `height` pixels (at zoom 100)
pub fn factor(width: f32, height: f32) -> f32 {
    fitting(ZOOM.get(), width, height) as f32 / 100.0
}

/// What a zoom of `percent` comes down to on the app's display or, when
/// headless, in the page's window
pub fn fitting_here(app: &App, percent: u32) -> u32 {
    #[cfg(feature = "headless")]
    if crate::headless::running() {
        let size = crate::headless::window_size();
        return fitting(percent, size.width as f32, size.height as f32);
    }
    let size = app.window().size();
    fitting(percent, size.width as f32, size.height as f32)
}

/// Largest zoom on the app's display; `None` when headless, where each web
/// page has a window size of its own
pub fn largest_here(app: &App) -> Option<u32> {
    #[cfg(feature = "headless")]
    if crate::headless::running() {
        return None;
    }
    let size = app.window().size();
    Some(largest(size.width as f32, size.height as f32))
}

/// Draw the UI at `percent`, now. At the start, call it before the pictures
/// made for the window's scale (see plates).
pub fn set(app: &App, percent: u32) {
    ZOOM.set(percent);
    // The window in memory takes it with its next picture
    #[cfg(feature = "headless")]
    if crate::headless::running() {
        crate::headless::apply_zoom();
        return;
    }
    let window = app.window();
    let size = window.size();
    let scale = factor(size.width as f32, size.height as f32);
    if scale == window.scale_factor() {
        return;
    }
    info!(asked = percent, scale = %format_args!("{scale:.2}"), "Screen zoom");
    // The scale first: the size is turned into logical pixels with it
    window.dispatch_event(WindowEvent::ScaleFactorChanged {
        scale_factor: scale,
    });
    window.dispatch_event(WindowEvent::Resized {
        size: size.to_logical(scale),
    });
    window.request_redraw();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zoom_stops_at_what_the_display_holds() {
        // 7" 800x480, 1024x600, Touch Display 2, 4K
        assert_eq!(largest(800.0, 480.0), 100);
        assert_eq!(largest(1024.0, 600.0), 125);
        assert_eq!(largest(1280.0, 720.0), 150);
        assert_eq!(largest(3840.0, 2160.0), 450);
        // Turned to portrait, or no size yet: as without a zoom
        assert_eq!(largest(720.0, 1280.0), 100);
        assert_eq!(largest(0.0, 0.0), 100);

        ZOOM.set(130);
        assert_eq!(factor(1280.0, 720.0), 1.3);
        assert_eq!(factor(1024.0, 600.0), 1.25);
        assert_eq!(factor(800.0, 480.0), 1.0);
        ZOOM.set(0);
        assert_eq!(factor(1280.0, 720.0), 1.0);
    }

    /// A platform drawing in memory, not the app's headless one: `set`
    /// goes the way of a display
    #[cfg(feature = "headless")]
    mod drawn {
        use super::super::*;
        use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
        use slint::platform::{Platform, WindowAdapter};
        use slint::{PhysicalSize, PlatformError, Rgb8Pixel};
        use std::cell::RefCell;
        use std::rc::Rc;

        const SIZE: (u32, u32) = (1280, 720);

        thread_local! {
            static LAST: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
        }

        struct Memory;

        impl Platform for Memory {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
                let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
                window.set_size(PhysicalSize::new(SIZE.0, SIZE.1));
                LAST.set(Some(window.clone()));
                Ok(window)
            }
        }

        /// An app, its window and the picture it draws into
        struct Drawn(App, Rc<MinimalSoftwareWindow>, Vec<Rgb8Pixel>);

        impl Drawn {
            fn new() -> Self {
                let app = App::new().unwrap();
                let window = app.window().size();
                assert_eq!((window.width, window.height), SIZE);
                let window = LAST.take().unwrap();
                let pixels = vec![Rgb8Pixel::default(); (SIZE.0 * SIZE.1) as usize];
                Drawn(app, window, pixels)
            }

            fn draw(&mut self) {
                let pixels = &mut self.2;
                self.1.draw_if_needed(|renderer| {
                    renderer.render(pixels, SIZE.0 as usize);
                });
            }
        }

        #[test]
        fn zooming_a_running_app_draws_as_starting_zoomed() {
            slint::platform::set_platform(Box::new(Memory)).unwrap();
            let mut running = Drawn::new();
            running.0.show().unwrap();
            running.draw();
            let before = running.2.clone();
            set(&running.0, 130);
            running.draw();
            assert_eq!(running.0.window().scale_factor(), 1.3);
            assert!(running.2 != before);

            let mut started = Drawn::new();
            set(&started.0, 130);
            started.0.show().unwrap();
            started.draw();
            assert!(running.2 == started.2, "the pictures differ");

            // And back
            set(&running.0, 100);
            running.draw();
            assert!(running.2 == before, "the picture at 100 % differs");
        }
    }
}
