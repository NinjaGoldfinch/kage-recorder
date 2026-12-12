//! The capture check's window: a small window of the worker's own, repainted
//! about thirty times a second so Windows.Graphics.Capture keeps sending
//! frames, and closed when the guard goes.
//!
//! Its class is `KageCaptureCheck`, not the game's `RiotWindowClass`, so
//! nothing takes it for a game. It has the style the window test proved
//! Windows.Graphics.Capture accepts (an overlapped window, no extended style)
//! and is shown without activating it, so it does not take the keyboard from
//! what was in front. Everything about it
//! lives on one pump thread, which creates it, paints it and destroys it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, GetDC, ReleaseDC};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClientRect, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow,
    TranslateMessage, WNDCLASSW, WS_EX_LEFT, WS_OVERLAPPEDWINDOW,
};
use windows::core::{PCWSTR, w};

/// The client area's size.
const WIDTH: i32 = 640;
const HEIGHT: i32 = 360;
/// Between repaints.
const REPAINT: Duration = Duration::from_millis(33);

/// A colour as a `COLORREF` (0x00BBGGRR).
fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16)
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: forwarding the message the system just delivered, as is.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// The open window. Dropping it closes the window and joins the thread.
pub struct CheckWindow {
    handle: isize,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl CheckWindow {
    /// Opens the window and returns once it exists.
    pub fn open() -> Result<CheckWindow, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let (ready, answer) = mpsc::channel::<Result<isize, String>>();
        let thread = std::thread::Builder::new()
            .name("check-window".to_string())
            .spawn(move || pump(&thread_stop, &ready))
            .map_err(|e| format!("could not start the test window's thread: {e}"))?;
        match answer.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(handle)) => Ok(CheckWindow {
                handle,
                stop,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                stop.store(true, Ordering::Release);
                let _ = thread.join();
                Err("the test window did not open".to_string())
            }
        }
    }

    /// The window's handle, as an integer.
    pub fn handle(&self) -> isize {
        self.handle
    }
}

impl Drop for CheckWindow {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Creates the window, then paints and pumps until `stop`, then destroys it.
fn pump(stop: &AtomicBool, ready: &mpsc::Sender<Result<isize, String>>) {
    let hwnd = match create() {
        Ok(hwnd) => hwnd,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let _ = ready.send(Ok(hwnd.0 as isize));
    let mut tick = 0u32;
    let mut next = Instant::now();
    let mut msg = MSG::default();
    while !stop.load(Ordering::Acquire) {
        // SAFETY: `msg` is a live out-parameter; this thread owns the window.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: `msg` was just filled by PeekMessageW.
            let _ = unsafe { TranslateMessage(&msg) };
            // SAFETY: as above.
            unsafe { DispatchMessageW(&msg) };
        }
        if Instant::now() >= next {
            paint(hwnd, tick);
            tick = tick.wrapping_add(1);
            next += REPAINT;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    // SAFETY: this thread created the window.
    let _ = unsafe { DestroyWindow(hwnd) };
}

fn create() -> Result<HWND, String> {
    // SAFETY: a null module name is this process's own image.
    let instance = unsafe { GetModuleHandleW(PCWSTR::null()) }
        .map_err(|e| format!("no module handle for the test window: {e}"))?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        lpszClassName: w!("KageCaptureCheck"),
        ..Default::default()
    };
    // A class that is already registered (a second check in this process)
    // answers 0, which is fine: the first registration stands.
    // SAFETY: `class` is fully initialised and its strings are static.
    unsafe { RegisterClassW(&class) };
    // The outer size that leaves a client area of WIDTH x HEIGHT.
    let mut outer = RECT {
        left: 0,
        top: 0,
        right: WIDTH,
        bottom: HEIGHT,
    };
    // SAFETY: `outer` is a live in-out rectangle.
    let _ = unsafe { AdjustWindowRectEx(&mut outer, WS_OVERLAPPEDWINDOW, false, WS_EX_LEFT) };
    // SAFETY: the class was registered above; no parent, menu or param.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LEFT,
            w!("KageCaptureCheck"),
            w!("Kage capture check"),
            WS_OVERLAPPEDWINDOW,
            100,
            100,
            outer.right - outer.left,
            outer.bottom - outer.top,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
    .map_err(|e| format!("could not open the test window: {e}"))?;
    // Shown without taking the keyboard from what was in front.
    // SAFETY: `hwnd` is the window just created on this thread.
    let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    Ok(hwnd)
}

/// One repaint: a dark ground and a bar that moves 8 px a frame, so every
/// frame differs from the last.
fn paint(hwnd: HWND, tick: u32) {
    let mut client = RECT::default();
    // SAFETY: `client` is a live out-parameter.
    if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
        return;
    }
    // SAFETY: `hwnd` is this thread's window; the DC is released below.
    let dc = unsafe { GetDC(Some(hwnd)) };
    if dc.is_invalid() {
        return;
    }
    // SAFETY: plain GDI calls with no pointers beyond the live rectangles.
    unsafe {
        let ground = CreateSolidBrush(rgb(24, 28, 36));
        let bar = CreateSolidBrush(rgb(230, 190, 60));
        FillRect(dc, &client, ground);
        let width = (client.right - client.left).max(1);
        let x = client.left + ((tick as i32).wrapping_mul(8)).rem_euclid(width);
        let moving = RECT {
            left: x,
            top: client.top,
            right: (x + 40).min(client.right),
            bottom: client.bottom,
        };
        FillRect(dc, &moving, bar);
        let _ = DeleteObject(ground.into());
        let _ = DeleteObject(bar.into());
        ReleaseDC(Some(hwnd), dc);
    }
}
