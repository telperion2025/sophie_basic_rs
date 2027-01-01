// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
//! The desktop window: shows the machine screen and feeds the keyboard
//! and mouse back to the interpreter (feature `window`, via `minifb`).
//!
//! The window must live on the main thread (macOS requires it), so the
//! interpreter runs on a worker thread with a [`WindowConsole`]. They
//! share the latest frame, a key queue, the mouse state and an Escape
//! flag. The interpreter renders frames itself (`crate::screen`); this
//! module only displays them, so a framebuffer console can reuse
//! everything else.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use minifb::{InputCallback, Key, MouseButton, MouseMode, Scale, ScaleMode, Window, WindowOptions};

use crate::platform::ConsoleIO;

struct Frame {
    width: usize,
    height: usize,
    pixels: Vec<u32>,
    serial: u64,
}

struct Shared {
    frame: Mutex<Frame>,
    keys: Mutex<VecDeque<char>>,
    key_ready: Condvar,
    /// Pointer position in frame pixels and the button bitmask.
    mouse: Mutex<(i64, i64, i64)>,
    frame_due: AtomicBool,
    escape: AtomicBool,
    closed: AtomicBool,
}

impl Shared {
    fn push_key(&self, c: char) {
        self.keys.lock().unwrap().push_back(c);
        self.key_ready.notify_all();
    }

    fn wake(&self) {
        // Take the lock so a waiter cannot miss the notification.
        let _guard = self.keys.lock().unwrap();
        self.key_ready.notify_all();
    }
}

/// The interpreter's side of the window.
pub struct WindowConsole {
    shared: Arc<Shared>,
}

impl WindowConsole {
    /// Waits for a key until `deadline` (forever when `None`). Escape and
    /// closing the window both end the wait: Escape returns ESC (the
    /// runtime then raises the `Escape` error), closing returns `None`.
    fn next_key(&mut self, deadline: Option<Instant>) -> Option<char> {
        let mut keys = self.shared.keys.lock().unwrap();
        loop {
            if self.shared.escape.load(Ordering::SeqCst) {
                return Some('\u{1b}');
            }
            if let Some(c) = keys.pop_front() {
                return Some(c);
            }
            if self.shared.closed.load(Ordering::SeqCst) {
                return None;
            }
            match deadline {
                None => keys = self.shared.key_ready.wait(keys).unwrap(),
                Some(deadline) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return None;
                    }
                    keys = self
                        .shared
                        .key_ready
                        .wait_timeout(keys, deadline - now)
                        .unwrap()
                        .0;
                }
            }
        }
    }
}

impl ConsoleIO for WindowConsole {
    fn write(&mut self, _bytes: &[u8]) {
        // Text reaches the window as part of the rendered frames.
    }

    fn read_line(&mut self) -> Option<String> {
        // Not used while `is_display` is true (the runtime's line editor
        // reads keys), but kept correct for completeness.
        let mut line = String::new();
        loop {
            match self.next_key(None)? {
                '\r' | '\n' => return Some(line),
                '\u{1b}' => return Some(String::new()),
                c => line.push(c),
            }
        }
    }

    fn read_char(&mut self) -> Option<char> {
        self.next_key(None)
    }

    fn poll_char(&mut self) -> Option<char> {
        if self.shared.escape.load(Ordering::SeqCst) {
            return Some('\u{1b}');
        }
        self.shared.keys.lock().unwrap().pop_front()
    }

    fn wait_char(&mut self, centiseconds: u32) -> Option<char> {
        let deadline = Instant::now() + Duration::from_millis(u64::from(centiseconds) * 10);
        self.next_key(Some(deadline))
    }

    fn is_display(&self) -> bool {
        true
    }

    fn frame_due(&mut self) -> bool {
        self.shared.frame_due.swap(false, Ordering::SeqCst)
    }

    fn present(&mut self, width: usize, height: usize, pixels: &[u32]) {
        let mut frame = self.shared.frame.lock().unwrap();
        frame.width = width;
        frame.height = height;
        frame.pixels.clear();
        frame.pixels.extend_from_slice(pixels);
        frame.serial += 1;
    }

    fn mouse(&mut self) -> (i64, i64, i64) {
        *self.shared.mouse.lock().unwrap()
    }

    fn take_escape(&mut self) -> bool {
        self.shared.escape.swap(false, Ordering::SeqCst)
    }
}

/// Typed text from the window (letters, digits, punctuation).
struct TextInput {
    shared: Arc<Shared>,
}

impl InputCallback for TextInput {
    fn add_char(&mut self, uni_char: u32) {
        // Control characters come from key events instead, so Enter and
        // Backspace are not delivered twice on platforms that send both.
        if uni_char < 32 || uni_char == 127 {
            return;
        }
        if let Some(c) = char::from_u32(uni_char) {
            self.shared.push_key(c);
        }
    }

    // Key events, not polling: a quick tap can start and end between
    // two frames, and polling would miss it. Held keys auto-repeat as
    // repeated press events.
    fn set_key_state(&mut self, key: Key, pressed: bool) {
        if !pressed {
            return;
        }
        if key == Key::Escape {
            self.shared.escape.store(true, Ordering::SeqCst);
            self.shared.wake();
        } else if let Some(c) = key_char(key) {
            self.shared.push_key(c);
        }
    }
}

/// The character a non-text key sends, if any. Cursor keys send the
/// BBC Micro's codes 136-139 (left, right, down, up).
fn key_char(key: Key) -> Option<char> {
    Some(match key {
        Key::Enter | Key::NumPadEnter => '\r',
        Key::Backspace => '\u{8}',
        Key::Delete => '\u{7f}',
        Key::Tab => '\t',
        Key::Left => '\u{88}',
        Key::Right => '\u{89}',
        Key::Down => '\u{8a}',
        Key::Up => '\u{8b}',
        _ => return None,
    })
}

/// Maps a window position to frame pixels, matching minifb's
/// aspect-ratio scaling (the frame is centred with borders).
fn window_to_frame(
    (mx, my): (f32, f32),
    (ww, wh): (usize, usize),
    (fw, fh): (usize, usize),
) -> (i64, i64) {
    if ww == 0 || wh == 0 || fw == 0 || fh == 0 {
        return (0, 0);
    }
    let scale = (ww as f32 / fw as f32).min(wh as f32 / fh as f32);
    let ox = (ww as f32 - fw as f32 * scale) / 2.0;
    let oy = (wh as f32 - fh as f32 * scale) / 2.0;
    let fx = ((mx - ox) / scale).clamp(0.0, fw as f32 - 1.0);
    let fy = ((my - oy) / scale).clamp(0.0, fh as f32 - 1.0);
    (fx as i64, fy as i64)
}

/// Opens the window and runs `job` on a worker thread with the
/// window's console. Returns when the window is closed or `job` ends.
/// Fails (leaving the caller free to fall back to the terminal) when no
/// window can be opened, for example with no display available.
pub fn run<F>(title: &str, job: F) -> Result<(), String>
where
    F: FnOnce(WindowConsole) + Send + 'static,
{
    // The initial size is MODE 0's frame; FitScreen picks the largest
    // whole-number scale that fits the screen.
    let (mut fw, mut fh) = (640usize, 512usize);
    let mut window = Window::new(
        title,
        fw,
        fh,
        WindowOptions {
            resize: true,
            scale: Scale::FitScreen,
            scale_mode: ScaleMode::AspectRatioStretch,
            ..WindowOptions::default()
        },
    )
    .map_err(|error| error.to_string())?;
    window.set_target_fps(60);

    let shared = Arc::new(Shared {
        frame: Mutex::new(Frame {
            width: fw,
            height: fh,
            pixels: vec![0; fw * fh],
            serial: 0,
        }),
        keys: Mutex::new(VecDeque::new()),
        key_ready: Condvar::new(),
        mouse: Mutex::new((0, 0, 0)),
        frame_due: AtomicBool::new(true),
        escape: AtomicBool::new(false),
        closed: AtomicBool::new(false),
    });
    window.set_input_callback(Box::new(TextInput {
        shared: Arc::clone(&shared),
    }));

    let console = WindowConsole {
        shared: Arc::clone(&shared),
    };
    // The interpreter recurses over program spans: give it the same big
    // stack the terminal runner uses.
    let worker = std::thread::Builder::new()
        .stack_size(512 * 1024 * 1024)
        .spawn(move || job(console))
        .map_err(|error| error.to_string())?;

    let mut buffer = vec![0u32; fw * fh];
    let mut shown = 0u64;
    while window.is_open() && !worker.is_finished() {
        if let Some(pos) = window.get_unscaled_mouse_pos(MouseMode::Clamp) {
            let (x, y) = window_to_frame(pos, window.get_size(), (fw, fh));
            let mut buttons = 0;
            if window.get_mouse_down(MouseButton::Left) {
                buttons |= 1;
            }
            if window.get_mouse_down(MouseButton::Middle) {
                buttons |= 2;
            }
            if window.get_mouse_down(MouseButton::Right) {
                buttons |= 4;
            }
            *shared.mouse.lock().unwrap() = (x, y, buttons);
        }

        {
            let frame = shared.frame.lock().unwrap();
            if frame.serial != shown {
                shown = frame.serial;
                fw = frame.width;
                fh = frame.height;
                buffer.clear();
                buffer.extend_from_slice(&frame.pixels);
            }
        }
        if window.update_with_buffer(&buffer, fw, fh).is_err() {
            break;
        }
        // One frame per screen refresh at most.
        shared.frame_due.store(true, Ordering::SeqCst);
    }
    shared.closed.store(true, Ordering::SeqCst);
    shared.wake();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_maps_through_letterbox() {
        // 640x512 frame in a 1280x1280 window: 2x scale, 128 px bars
        // above and below.
        assert_eq!(
            window_to_frame((0.0, 128.0), (1280, 1280), (640, 512)),
            (0, 0)
        );
        assert_eq!(
            window_to_frame((1279.0, 1151.0), (1280, 1280), (640, 512)),
            (639, 511)
        );
        assert_eq!(
            window_to_frame((640.0, 0.0), (1280, 1280), (640, 512)),
            (320, 0)
        );
    }
}
