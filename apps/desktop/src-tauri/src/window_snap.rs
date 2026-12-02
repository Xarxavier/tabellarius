//! Windows 11 Snap Layouts on the custom (undecorated) title bar.
//!
//! Windows shows the snap-layout flyout only for a window that answers `WM_NCHITTEST` with
//! `HTMAXBUTTON` under the cursor. The WebView2 child window covers the whole client area and
//! its input windows belong to the browser process, so the top-level window procedure never
//! sees the hit test over the HTML maximize button. WebView2's own non-client regions
//! (`app-region`) only cover dragging in windowed hosting, which is what Tauri uses.
//!
//! So a tiny invisible child window of the main window (same process, top of the z-order) is
//! placed exactly over the maximize button. It answers `HTMAXBUTTON`, handles the click itself
//! (toggle maximize/restore) and reports hover/pressed to the UI, because the webview no longer
//! receives the mouse over that rectangle. Keyboard activation still reaches the HTML button.
//!
//! Contract with the UI (`FRONT/projects/desktop/src/app/shell/snap-maximize.ts`):
//! command `window_caption_layout({ maximize: { x, y, width, height } | null })` in CSS px
//! relative to the webview's client area; event `window://caption-state` with
//! `{ maximize: "normal" | "hover" | "pressed" }`. On other platforms the command is a no-op.

use serde::{Deserialize, Serialize};

/// Event that carries the maximize button's state to the UI.
pub const CAPTION_STATE_EVENT: &str = "window://caption-state";

/// A rectangle in CSS pixels relative to the webview's client area.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct CssRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A rectangle in physical pixels relative to the window's client area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Scales a CSS rectangle to physical pixels, covering every partially covered pixel.
/// `None` for an empty, non-finite or nonsensical input (the overlay is then hidden).
pub fn to_physical(rect: CssRect, scale: f64) -> Option<PhysicalRect> {
    let values = [rect.x, rect.y, rect.width, rect.height, scale];
    if values.iter().any(|v| !v.is_finite()) || scale <= 0.0 {
        return None;
    }
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    // `as i32` saturates; the window manager clips anything outside the client area.
    let left = (rect.x * scale).floor() as i32;
    let top = (rect.y * scale).floor() as i32;
    let right = ((rect.x + rect.width) * scale).ceil() as i32;
    let bottom = ((rect.y + rect.height) * scale).ceil() as i32;
    (right > left && bottom > top).then_some(PhysicalRect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

/// Visual state of the maximize button as Windows sees the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptionState {
    Normal,
    Hover,
    Pressed,
}

/// Payload of [`CAPTION_STATE_EVENT`].
#[derive(Debug, Clone, Copy, Serialize)]
pub struct CaptionStatePayload {
    pub maximize: CaptionState,
}

/// Mouse input over the maximize overlay, already reduced from window messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseInput {
    /// The cursor moved; `inside` is false only while the button holds the capture.
    Move {
        inside: bool,
    },
    Down,
    Up {
        inside: bool,
    },
    Leave,
    CaptureLost,
}

/// What the overlay must do after an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Effects {
    /// The new state to report, only when it changed.
    pub report: Option<CaptionState>,
    /// Toggle maximize/restore (a completed click).
    pub toggle: bool,
}

/// Button behaviour of a native caption button: press, then release inside to activate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ButtonTracker {
    state: CaptionState,
    pressed: bool,
}

impl Default for ButtonTracker {
    fn default() -> Self {
        Self {
            state: CaptionState::Normal,
            pressed: false,
        }
    }
}

impl ButtonTracker {
    pub fn state(&self) -> CaptionState {
        self.state
    }

    pub fn is_pressed(&self) -> bool {
        self.pressed
    }

    pub fn on(&mut self, input: MouseInput) -> Effects {
        let mut toggle = false;
        let next = match input {
            MouseInput::Move { inside: true } if self.pressed => CaptionState::Pressed,
            MouseInput::Move { inside: true } => CaptionState::Hover,
            MouseInput::Move { inside: false } => CaptionState::Normal,
            MouseInput::Down => {
                self.pressed = true;
                CaptionState::Pressed
            }
            MouseInput::Up { inside } => {
                toggle = self.pressed && inside;
                self.pressed = false;
                if inside {
                    CaptionState::Hover
                } else {
                    CaptionState::Normal
                }
            }
            MouseInput::Leave if self.pressed => self.state,
            MouseInput::Leave => CaptionState::Normal,
            MouseInput::CaptureLost if self.pressed => {
                self.pressed = false;
                CaptionState::Normal
            }
            MouseInput::CaptureLost => self.state,
        };
        let report = (next != self.state).then_some(next);
        self.state = next;
        Effects { report, toggle }
    }
}

/// `window_caption_layout`: where the maximize button is (CSS px, client coordinates), or
/// `null` when it is not shown. Re-sent by the UI on load, resize and DPI change.
#[tauri::command]
pub fn window_caption_layout(window: tauri::WebviewWindow, maximize: Option<CssRect>) {
    #[cfg(windows)]
    native::layout(window, maximize);
    #[cfg(not(windows))]
    let _ = (window, maximize);
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod native {
    //! The Win32 part. `unsafe` is confined to this module (the desktop crate denies it
    //! elsewhere): plain user32 calls on window handles this module owns or that Tauri hands
    //! out for the live main window, all on the UI thread.

    use std::cell::RefCell;

    use tauri::Emitter;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{HBRUSH, PtInRect};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT,
        TrackMouseEvent,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, GetClientRect, HTMAXBUTTON, HWND_TOP, IDC_ARROW, IsWindow,
        IsZoomed, LoadCursorW, PostMessageW, RegisterClassW, SC_MAXIMIZE, SC_RESTORE, SW_HIDE,
        SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow, WINDOW_EX_STYLE,
        WM_CAPTURECHANGED, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WM_NCLBUTTONDBLCLK,
        WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_SYSCOMMAND,
        WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS,
    };
    use windows::core::{PCWSTR, w};

    use super::{
        ButtonTracker, CAPTION_STATE_EVENT, CaptionStatePayload, CssRect, MouseInput, to_physical,
    };

    const CLASS_NAME: PCWSTR = w!("TabellariusSnapMaximize");

    struct Overlay {
        hwnd: HWND,
        parent: HWND,
        window: tauri::WebviewWindow,
        tracker: ButtonTracker,
    }

    thread_local! {
        // Window procedures and Tauri's main-thread closures run on the UI thread only.
        static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
    }

    pub fn layout(window: tauri::WebviewWindow, maximize: Option<CssRect>) {
        let target = window.clone();
        let _ = target.run_on_main_thread(move || apply(window, maximize));
    }

    fn apply(window: tauri::WebviewWindow, maximize: Option<CssRect>) {
        let scale = window.scale_factor().unwrap_or(1.0);
        let rect = maximize.and_then(|r| to_physical(r, scale));
        let Some(hwnd) = overlay_hwnd(&window) else {
            return;
        };
        match rect {
            Some(r) => {
                // SAFETY: `hwnd` is the live overlay owned by this module (checked by
                // `overlay_hwnd`); raising it keeps it above the webview's container.
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        Some(HWND_TOP),
                        r.x,
                        r.y,
                        r.width,
                        r.height,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    )
                };
            }
            None => {
                // SAFETY: as above.
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
                with_overlay(|o| {
                    if o.tracker.state() != super::CaptionState::Normal {
                        o.tracker = ButtonTracker::default();
                        emit(&o.window, super::CaptionState::Normal);
                    }
                });
            }
        }
    }

    /// The overlay of the main window, created on first use (the webview exists by then).
    fn overlay_hwnd(window: &tauri::WebviewWindow) -> Option<HWND> {
        let parent = HWND(window.hwnd().ok()?.0);
        let existing = OVERLAY.with_borrow(|o| o.as_ref().map(|o| (o.hwnd, o.parent)));
        if let Some((hwnd, owner)) = existing {
            // SAFETY: `IsWindow` accepts any handle value.
            if owner == parent && unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                return Some(hwnd);
            }
        }
        let hwnd = create(parent)?;
        OVERLAY.set(Some(Overlay {
            hwnd,
            parent,
            window: window.clone(),
            tracker: ButtonTracker::default(),
        }));
        Some(hwnd)
    }

    fn create(parent: HWND) -> Option<HWND> {
        // SAFETY: standard class registration and child window creation; every pointer passed
        // is a static wide string or null. Registering twice fails harmlessly.
        unsafe {
            let instance = GetModuleHandleW(None).ok()?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                // No background brush and no painting: the HTML button shows through.
                hbrBackground: HBRUSH::default(),
                lpszClassName: CLASS_NAME,
                ..Default::default()
            };
            RegisterClassW(&class);
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                CLASS_NAME,
                PCWSTR::null(),
                WS_CHILD | WS_CLIPSIBLINGS,
                0,
                0,
                0,
                0,
                Some(parent),
                None,
                Some(instance.into()),
                None,
            )
            .ok()
        }
    }

    fn with_overlay(f: impl FnOnce(&mut Overlay)) {
        // `try_borrow_mut`: a nested message (e.g. WM_CAPTURECHANGED sent from inside a
        // handler) must not panic across the FFI boundary.
        OVERLAY.with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut()
                && let Some(o) = slot.as_mut()
            {
                f(o);
            }
        });
    }

    fn emit(window: &tauri::WebviewWindow, state: super::CaptionState) {
        let _ = window.emit(CAPTION_STATE_EVENT, CaptionStatePayload { maximize: state });
    }

    /// Feeds an input to the tracker; reports the state and toggles maximize when needed.
    fn handle(input: MouseInput) {
        with_overlay(|o| {
            let effects = o.tracker.on(input);
            if let Some(state) = effects.report {
                emit(&o.window, state);
            }
            if effects.toggle {
                // SAFETY: plain query and posted message to the live parent window.
                unsafe {
                    let command = if IsZoomed(o.parent).as_bool() {
                        SC_RESTORE
                    } else {
                        SC_MAXIMIZE
                    };
                    let _ = PostMessageW(
                        Some(o.parent),
                        WM_SYSCOMMAND,
                        WPARAM(command as usize),
                        LPARAM(0),
                    );
                }
            }
        });
    }

    fn is_pressed() -> bool {
        OVERLAY.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|o| o.as_ref().map(|o| o.tracker.is_pressed()))
                .unwrap_or(false)
        })
    }

    /// Whether a client-coordinate point (from a mouse message's `lParam`) is inside `hwnd`.
    fn inside(hwnd: HWND, lparam: LPARAM) -> bool {
        let point = POINT {
            x: i32::from(lparam.0 as u16 as i16),
            y: i32::from((lparam.0 >> 16) as u16 as i16),
        };
        let mut rect = RECT::default();
        // SAFETY: `hwnd` is the window receiving the message; `rect` is a valid out pointer.
        unsafe { GetClientRect(hwnd, &mut rect).is_ok() && PtInRect(&rect, point).as_bool() }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            // The whole overlay is the maximize button: this is what enables Snap Layouts.
            WM_NCHITTEST => LRESULT(HTMAXBUTTON as isize),
            WM_NCMOUSEMOVE => {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: `track` is a valid, initialised structure for this window.
                let _ = unsafe { TrackMouseEvent(&mut track) };
                handle(MouseInput::Move { inside: true });
                LRESULT(0)
            }
            WM_NCMOUSELEAVE => {
                handle(MouseInput::Leave);
                LRESULT(0)
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                handle(MouseInput::Down);
                // SAFETY: capturing the mouse for this window until the button is released.
                unsafe { SetCapture(hwnd) };
                LRESULT(0)
            }
            // Captured: client-area messages until release.
            WM_MOUSEMOVE if is_pressed() => {
                handle(MouseInput::Move {
                    inside: inside(hwnd, lparam),
                });
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_NCLBUTTONUP => {
                let inside = msg == WM_NCLBUTTONUP || inside(hwnd, lparam);
                handle(MouseInput::Up { inside });
                // SAFETY: releasing a capture this window may hold; harmless otherwise.
                if unsafe { GetCapture() } == hwnd {
                    let _ = unsafe { ReleaseCapture() };
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                handle(MouseInput::CaptureLost);
                LRESULT(0)
            }
            // SAFETY: default processing for every other message of this window.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn css(x: f64, y: f64, width: f64, height: f64) -> CssRect {
        CssRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn scales_a_caption_button_at_100_percent() {
        let r = to_physical(css(1348.0, 0.0, 46.0, 32.0), 1.0).unwrap();
        assert_eq!(
            r,
            PhysicalRect {
                x: 1348,
                y: 0,
                width: 46,
                height: 32
            }
        );
    }

    #[test]
    fn scales_and_covers_partial_pixels_at_fractional_scale() {
        // 125 %: 1348 * 1.25 = 1685, (1348 + 46) * 1.25 = 1742.5 -> 1743; 32 * 1.25 = 40.
        let r = to_physical(css(1348.0, 0.0, 46.0, 32.0), 1.25).unwrap();
        assert_eq!(
            r,
            PhysicalRect {
                x: 1685,
                y: 0,
                width: 58,
                height: 40
            }
        );
        let r = to_physical(css(10.3, 0.5, 1.0, 1.0), 1.5).unwrap();
        assert_eq!((r.x, r.y, r.width, r.height), (15, 0, 2, 3));
    }

    #[test]
    fn rejects_empty_or_invalid_rectangles() {
        assert_eq!(to_physical(css(0.0, 0.0, 0.0, 32.0), 1.0), None);
        assert_eq!(to_physical(css(0.0, 0.0, 46.0, -1.0), 1.0), None);
        assert_eq!(to_physical(css(f64::NAN, 0.0, 46.0, 32.0), 1.0), None);
        assert_eq!(to_physical(css(0.0, 0.0, f64::INFINITY, 32.0), 1.0), None);
        assert_eq!(to_physical(css(0.0, 0.0, 46.0, 32.0), 0.0), None);
    }

    #[test]
    fn deserializes_the_ui_contract() {
        let r: Option<CssRect> =
            serde_json::from_str(r#"{"x":1.5,"y":0,"width":46,"height":32}"#).unwrap();
        assert_eq!(r, Some(css(1.5, 0.0, 46.0, 32.0)));
        let none: Option<CssRect> = serde_json::from_str("null").unwrap();
        assert_eq!(none, None);
        let payload = serde_json::to_string(&CaptionStatePayload {
            maximize: CaptionState::Pressed,
        })
        .unwrap();
        assert_eq!(payload, r#"{"maximize":"pressed"}"#);
    }

    #[test]
    fn hover_then_leave_reports_each_change_once() {
        let mut t = ButtonTracker::default();
        let e = t.on(MouseInput::Move { inside: true });
        assert_eq!(e.report, Some(CaptionState::Hover));
        assert_eq!(t.on(MouseInput::Move { inside: true }), Effects::default());
        let e = t.on(MouseInput::Leave);
        assert_eq!(e.report, Some(CaptionState::Normal));
        assert!(!e.toggle);
    }

    #[test]
    fn a_click_released_inside_toggles() {
        let mut t = ButtonTracker::default();
        t.on(MouseInput::Move { inside: true });
        assert_eq!(t.on(MouseInput::Down).report, Some(CaptionState::Pressed));
        let e = t.on(MouseInput::Up { inside: true });
        assert!(e.toggle);
        assert_eq!(e.report, Some(CaptionState::Hover));
        // The capture released afterwards changes nothing.
        assert_eq!(t.on(MouseInput::CaptureLost), Effects::default());
    }

    #[test]
    fn dragging_out_and_releasing_cancels() {
        let mut t = ButtonTracker::default();
        t.on(MouseInput::Down);
        assert_eq!(
            t.on(MouseInput::Move { inside: false }).report,
            Some(CaptionState::Normal)
        );
        // Leaving while pressed keeps the press (the capture still tracks the mouse).
        assert_eq!(t.on(MouseInput::Leave), Effects::default());
        assert_eq!(
            t.on(MouseInput::Move { inside: true }).report,
            Some(CaptionState::Pressed)
        );
        t.on(MouseInput::Move { inside: false });
        let e = t.on(MouseInput::Up { inside: false });
        assert!(!e.toggle);
        assert_eq!(t.state(), CaptionState::Normal);
    }

    #[test]
    fn losing_the_capture_while_pressed_resets_without_toggling() {
        let mut t = ButtonTracker::default();
        t.on(MouseInput::Down);
        let e = t.on(MouseInput::CaptureLost);
        assert_eq!(e.report, Some(CaptionState::Normal));
        assert!(!e.toggle);
        assert!(!t.on(MouseInput::Up { inside: true }).toggle);
    }
}
