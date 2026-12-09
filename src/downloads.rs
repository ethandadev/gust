//! Rust bindings for the native downloads manager (`native/downloads.m`).
//!
//! The manager itself is Objective-C and is driven from the AppKit side; this module
//! exposes the pure helpers and (for tests and any Rust caller) the C entry points.
//! See docs/DOWNLOADS.md.
#![allow(dead_code)]

use std::ffi::{c_char, c_int, CString};

unsafe extern "C" {
    fn gust_download_sanitize_filename(name: *const c_char, out: *mut c_char, capacity: usize)
        -> usize;
    fn gust_download_parse_content_disposition(
        header: *const c_char,
        out: *mut c_char,
        capacity: usize,
        is_attachment: *mut c_int,
    ) -> usize;
    fn gust_download_is_dangerous(filename: *const c_char, mime_type: *const c_char) -> c_int;
    fn gust_download_should_handle_response(
        content_type: *const c_char,
        content_disposition: *const c_char,
    ) -> c_int;
    fn gust_speed_reset(meter: *mut SpeedMeter);
    fn gust_speed_record(meter: *mut SpeedMeter, now: f64, total_bytes: u64);
    fn gust_speed_bytes_per_second(meter: *const SpeedMeter, now: f64) -> f64;
    fn gust_speed_eta_seconds(meter: *const SpeedMeter, now: f64, remaining_bytes: u64) -> f64;
}

const SPEED_SAMPLES: usize = 64;

/// Mirror of `GustSpeedMeter`; the layout must match native/downloads.h.
#[repr(C)]
pub struct SpeedMeter {
    times: [f64; SPEED_SAMPLES],
    bytes: [u64; SPEED_SAMPLES],
    head: u32,
    count: u32,
    pending_time: f64,
    pending_bytes: u64,
    has_pending: c_int,
}

impl SpeedMeter {
    pub fn new() -> Self {
        let mut meter = Self {
            times: [0.0; SPEED_SAMPLES],
            bytes: [0; SPEED_SAMPLES],
            head: 0,
            count: 0,
            pending_time: 0.0,
            pending_bytes: 0,
            has_pending: 0,
        };
        // SAFETY: the struct is valid, writable and matches the native layout.
        unsafe { gust_speed_reset(&mut meter) };
        meter
    }

    /// Records the cumulative byte count at monotonic time `now` (seconds).
    pub fn record(&mut self, now: f64, total_bytes: u64) {
        // SAFETY: as in `new`.
        unsafe { gust_speed_record(self, now, total_bytes) };
    }

    pub fn bytes_per_second(&self, now: f64) -> f64 {
        // SAFETY: as in `new`.
        unsafe { gust_speed_bytes_per_second(self, now) }
    }

    /// Seconds remaining, or `None` when the speed is too low to estimate.
    pub fn eta_seconds(&self, now: f64, remaining_bytes: u64) -> Option<f64> {
        // SAFETY: as in `new`.
        let eta = unsafe { gust_speed_eta_seconds(self, now, remaining_bytes) };
        (eta >= 0.0).then_some(eta)
    }
}

fn c_string(text: &str) -> CString {
    // Interior NULs cannot be represented; cut there like a C caller would.
    let end = text.find('\0').unwrap_or(text.len());
    CString::new(&text[..end]).expect("no interior NUL")
}

fn read_out(buffer: &[u8], length: usize) -> String {
    String::from_utf8_lossy(&buffer[..length.min(buffer.len())]).into_owned()
}

/// Reduces an untrusted name to one safe path component. Never empty.
pub fn sanitize_filename(name: &str) -> String {
    let name = c_string(name);
    let mut buffer = vec![0u8; 512];
    // SAFETY: both pointers are valid for the stated lengths and the output is NUL terminated.
    let length = unsafe {
        gust_download_sanitize_filename(name.as_ptr(), buffer.as_mut_ptr().cast(), buffer.len())
    };
    read_out(&buffer, length)
}

/// Parsed `Content-Disposition`: the raw (unsanitized) filename, if any, and whether the
/// disposition type is `attachment`.
pub fn parse_content_disposition(header: &str) -> (Option<String>, bool) {
    let header = c_string(header);
    let mut buffer = vec![0u8; 1024];
    let mut attachment: c_int = 0;
    // SAFETY: as above; `attachment` outlives the call.
    let length = unsafe {
        gust_download_parse_content_disposition(
            header.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut attachment,
        )
    };
    let name = read_out(&buffer, length);
    ((!name.is_empty()).then_some(name), attachment != 0)
}

/// True for executable or script-like file names and MIME types.
pub fn is_dangerous(filename: &str, mime_type: &str) -> bool {
    let (filename, mime_type) = (c_string(filename), c_string(mime_type));
    // SAFETY: both arguments are valid NUL terminated strings for the call.
    unsafe { gust_download_is_dangerous(filename.as_ptr(), mime_type.as_ptr()) != 0 }
}

/// True when a navigation response should be saved instead of displayed.
pub fn should_handle_response(content_type: &str, content_disposition: &str) -> bool {
    let (content_type, content_disposition) =
        (c_string(content_type), c_string(content_disposition));
    // SAFETY: both arguments are valid NUL terminated strings for the call.
    unsafe {
        gust_download_should_handle_response(content_type.as_ptr(), content_disposition.as_ptr())
            != 0
    }
}

#[cfg(test)]
#[path = "../tests/support/downloads.rs"]
mod tests;
