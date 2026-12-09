//! Rust bindings for the native downloads manager (`platform/macos/net/downloads.m`).
//!
//! The manager itself is Objective-C and is driven from the AppKit side; this module
//! exposes the pure helpers and (for tests and any Rust caller) the C entry points.
//! See docs/DOWNLOADS.md.
#![allow(dead_code)]

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;

unsafe extern "C" {
    fn gust_downloads_create(
        directory: *const c_char,
        state_file: *const c_char,
        max_concurrent: u32,
        max_file_bytes: u64,
    ) -> *mut c_void;
    fn gust_downloads_destroy(manager: *mut c_void);
    fn gust_downloads_set_event_callback(
        manager: *mut c_void,
        callback: Option<extern "C" fn(*const c_char, *mut c_void)>,
        context: *mut c_void,
    );
    fn gust_downloads_set_fixture_root(manager: *mut c_void, der: *const u8, length: usize);
    fn gust_downloads_set_segment_options(
        manager: *mut c_void,
        threshold: u64,
        min_segment_bytes: u64,
        max_connections: u32,
        max_per_host: u32,
    );
    fn gust_downloads_set_retry_scale(manager: *mut c_void, scale: f64);
    fn gust_downloads_connection_stats(
        manager: *mut c_void,
        requests: *mut u64,
        reused: *mut u64,
        protocol: *mut c_char,
        protocol_capacity: usize,
    );
    fn gust_downloads_start(
        manager: *mut c_void,
        url: *const c_char,
        suggested_name: *const c_char,
        identifier_out: *mut c_char,
        identifier_capacity: usize,
        error_out: *mut c_char,
        error_capacity: usize,
    ) -> c_int;
    fn gust_downloads_info(
        manager: *mut c_void,
        identifier: *const c_char,
        out: *mut NativeInfo,
    ) -> c_int;
    fn gust_downloads_pause(manager: *mut c_void, identifier: *const c_char) -> c_int;
    fn gust_downloads_resume(manager: *mut c_void, identifier: *const c_char) -> c_int;
    fn gust_downloads_cancel(manager: *mut c_void, identifier: *const c_char) -> c_int;
    fn gust_downloads_retry(manager: *mut c_void, identifier: *const c_char) -> c_int;
    fn gust_downloads_remove(
        manager: *mut c_void,
        identifier: *const c_char,
        trash_file: c_int,
    ) -> c_int;
    fn gust_downloads_clear_finished(manager: *mut c_void);
    fn gust_downloads_reveal(manager: *mut c_void, identifier: *const c_char) -> c_int;
    fn gust_downloads_set_reveal_callback(
        manager: *mut c_void,
        callback: Option<extern "C" fn(*const c_char, *mut c_void)>,
        context: *mut c_void,
    );
    fn gust_downloads_claim_response(
        manager: *mut c_void,
        url: *const c_char,
        status: c_int,
        content_type: *const c_char,
        content_disposition: *const c_char,
    ) -> c_int;
    fn gust_downloads_list_json(manager: *mut c_void) -> *mut c_char;
    fn gust_downloads_free_string(text: *mut c_char);
    fn gust_download_sanitize_filename(
        name: *const c_char,
        out: *mut c_char,
        capacity: usize,
    ) -> usize;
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

/// Mirror of `GustSpeedMeter`; the layout must match platform/macos/net/downloads.h.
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

impl Default for SpeedMeter {
    fn default() -> Self {
        Self::new()
    }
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

/// Mirror of `GustDownloadInfo`; the layout must match platform/macos/net/downloads.h.
#[repr(C)]
struct NativeInfo {
    identifier: [u8; 40],
    state: i32,
    received_bytes: i64,
    total_bytes: i64,
    bytes_per_second: f64,
    eta_seconds: f64,
    dangerous: i32,
    quarantined: i32,
    resumable: i32,
    filename: [u8; 256],
    path: [u8; 1024],
    error: [u8; 256],
    mime_type: [u8; 128],
    connections: i32,
    segment_count: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

/// A point-in-time view of one download.
#[derive(Clone, Debug)]
pub struct Info {
    pub id: String,
    pub state: State,
    pub received: i64,
    /// -1 when the server did not say.
    pub total: i64,
    pub bytes_per_second: f64,
    /// -1 when unknown.
    pub eta_seconds: f64,
    pub dangerous: bool,
    pub quarantined: bool,
    pub resumable: bool,
    pub filename: String,
    pub path: String,
    pub error: String,
    pub mime_type: String,
    /// Network connections carrying the download right now (1 for a single stream).
    pub connections: u32,
    /// Byte ranges the download is split into; 0 for a single stream.
    pub segments: u32,
}

/// Connection counters of a manager: transactions made, how many reused a connection, and the
/// protocol of the latest one ("h2", "http/1.1").
#[derive(Clone, Debug, Default)]
pub struct ConnectionStats {
    pub requests: u64,
    pub reused: u64,
    pub protocol: String,
}

fn text(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// Owns one native downloads manager. Events (see `set_event_callback`) arrive on a
/// private native queue, so no run loop is needed.
pub struct Manager(*mut c_void);

// SAFETY: the native manager is internally synchronized and every method may be called
// from any thread.
unsafe impl Send for Manager {}
unsafe impl Sync for Manager {}

impl Manager {
    pub fn new(
        directory: &Path,
        state_file: Option<&Path>,
        max_concurrent: u32,
        max_file_bytes: u64,
    ) -> Self {
        let directory = c_string(&directory.to_string_lossy());
        let state = state_file.map(|path| c_string(&path.to_string_lossy()));
        // SAFETY: both strings outlive the call; a null state file disables persistence.
        let manager = unsafe {
            gust_downloads_create(
                directory.as_ptr(),
                state
                    .as_ref()
                    .map_or(std::ptr::null(), |state| state.as_ptr()),
                max_concurrent,
                max_file_bytes,
            )
        };
        assert!(
            !manager.is_null(),
            "the native downloads manager did not start"
        );
        Self(manager)
    }

    /// TEST ONLY: trusts one DER root certificate for loopback hosts.
    pub fn set_fixture_root(&self, der: &[u8]) {
        // SAFETY: the buffer is valid for the call; the native side copies it.
        unsafe { gust_downloads_set_fixture_root(self.0, der.as_ptr(), der.len()) };
    }

    /// Segmented downloading: files of at least `threshold` bytes are split over up to
    /// `max_connections` connections (1 turns it off), no piece smaller than `min_segment_bytes`
    /// and at most `max_per_host` connections to one host in all. Defaults are 8 MiB, 1 MiB, 8
    /// and 6. Affects downloads started afterwards.
    pub fn set_segment_options(
        &self,
        threshold: u64,
        min_segment_bytes: u64,
        max_connections: u32,
        max_per_host: u32,
    ) {
        // SAFETY: plain values; the handle is valid for the lifetime of `self`.
        unsafe {
            gust_downloads_set_segment_options(
                self.0,
                threshold,
                min_segment_bytes,
                max_connections,
                max_per_host,
            )
        };
    }

    /// TEST ONLY: multiplies the pause before a failed piece is requested again (0 < scale <= 1).
    pub fn set_retry_scale(&self, scale: f64) {
        // SAFETY: a plain value; the handle is valid for the lifetime of `self`.
        unsafe { gust_downloads_set_retry_scale(self.0, scale) };
    }

    /// Transactions made, how many reused a connection, and the latest protocol.
    pub fn connection_stats(&self) -> ConnectionStats {
        let (mut requests, mut reused) = (0u64, 0u64);
        let mut protocol = [0u8; 32];
        // SAFETY: every pointer is valid for the stated length for the call.
        unsafe {
            gust_downloads_connection_stats(
                self.0,
                &mut requests,
                &mut reused,
                protocol.as_mut_ptr().cast(),
                protocol.len(),
            )
        };
        ConnectionStats {
            requests,
            reused,
            protocol: text(&protocol),
        }
    }

    /// # Safety
    /// `context` must stay valid until the callback is cleared or the manager is dropped, and
    /// the callback must be callable from any thread.
    pub unsafe fn set_event_callback(
        &self,
        callback: Option<extern "C" fn(*const c_char, *mut c_void)>,
        context: *mut c_void,
    ) {
        unsafe { gust_downloads_set_event_callback(self.0, callback, context) };
    }

    /// Starts a download and returns its identifier.
    pub fn start(&self, url: &str, suggested_name: Option<&str>) -> Result<String, String> {
        let url = c_string(url);
        let name = suggested_name.map(c_string);
        let mut identifier = [0u8; 64];
        let mut error = [0u8; 512];
        // SAFETY: all pointers are valid for their stated lengths.
        let ok = unsafe {
            gust_downloads_start(
                self.0,
                url.as_ptr(),
                name.as_ref().map_or(std::ptr::null(), |name| name.as_ptr()),
                identifier.as_mut_ptr().cast(),
                identifier.len(),
                error.as_mut_ptr().cast(),
                error.len(),
            )
        };
        if ok != 0 {
            Ok(text(&identifier))
        } else {
            Err(text(&error))
        }
    }

    pub fn info(&self, id: &str) -> Option<Info> {
        let id = c_string(id);
        // SAFETY: NativeInfo is plain data, so all-zero is valid; the native side fills it.
        let mut raw: NativeInfo = unsafe { std::mem::zeroed() };
        if unsafe { gust_downloads_info(self.0, id.as_ptr(), &mut raw) } == 0 {
            return None;
        }
        Some(Info {
            id: text(&raw.identifier),
            state: match raw.state {
                0 => State::Queued,
                1 => State::Downloading,
                2 => State::Paused,
                3 => State::Completed,
                4 => State::Failed,
                _ => State::Cancelled,
            },
            received: raw.received_bytes,
            total: raw.total_bytes,
            bytes_per_second: raw.bytes_per_second,
            eta_seconds: raw.eta_seconds,
            dangerous: raw.dangerous != 0,
            quarantined: raw.quarantined != 0,
            resumable: raw.resumable != 0,
            filename: text(&raw.filename),
            path: text(&raw.path),
            error: text(&raw.error),
            mime_type: text(&raw.mime_type),
            connections: raw.connections.max(0) as u32,
            segments: raw.segment_count.max(0) as u32,
        })
    }

    /// Keeps the partial file; `resume` continues it. False if the state does not allow it.
    pub fn pause(&self, id: &str) -> bool {
        let id = c_string(id);
        // SAFETY: `id` is a valid NUL terminated string for the call.
        unsafe { gust_downloads_pause(self.0, id.as_ptr()) != 0 }
    }

    pub fn resume(&self, id: &str) -> bool {
        let id = c_string(id);
        // SAFETY: as in `pause`.
        unsafe { gust_downloads_resume(self.0, id.as_ptr()) != 0 }
    }

    /// Stops the transfer and deletes the partial file; the entry stays listed.
    pub fn cancel(&self, id: &str) -> bool {
        let id = c_string(id);
        // SAFETY: as in `pause`.
        unsafe { gust_downloads_cancel(self.0, id.as_ptr()) != 0 }
    }

    pub fn retry(&self, id: &str) -> bool {
        let id = c_string(id);
        // SAFETY: as in `pause`.
        unsafe { gust_downloads_retry(self.0, id.as_ptr()) != 0 }
    }

    /// Removes the entry. A finished file is kept unless `trash_file` moves it to the Trash.
    pub fn remove(&self, id: &str, trash_file: bool) -> bool {
        let id = c_string(id);
        // SAFETY: as in `pause`.
        unsafe { gust_downloads_remove(self.0, id.as_ptr(), c_int::from(trash_file)) != 0 }
    }

    /// Removes completed, failed and cancelled entries (finished files stay on disk).
    pub fn clear_finished(&self) {
        // SAFETY: the handle is valid for the lifetime of `self`.
        unsafe { gust_downloads_clear_finished(self.0) };
    }

    /// Asks Finder to show the file. False when only the folder could be shown.
    pub fn reveal(&self, id: &str) -> bool {
        let id = c_string(id);
        // SAFETY: as in `pause`.
        unsafe { gust_downloads_reveal(self.0, id.as_ptr()) != 0 }
    }

    /// Replaces the Finder call; the callback runs on the manager's event queue.
    ///
    /// # Safety
    /// As for `set_event_callback`.
    pub unsafe fn set_reveal_callback(
        &self,
        callback: Option<extern "C" fn(*const c_char, *mut c_void)>,
        context: *mut c_void,
    ) {
        unsafe { gust_downloads_set_reveal_callback(self.0, callback, context) };
    }

    /// What net.m does for a main-document response: starts a download and returns true when
    /// the response is an attachment or a type the engine cannot display.
    pub fn claim_response(
        &self,
        url: &str,
        status: u16,
        content_type: &str,
        content_disposition: &str,
    ) -> bool {
        let (url, content_type, content_disposition) = (
            c_string(url),
            c_string(content_type),
            c_string(content_disposition),
        );
        // SAFETY: all arguments are valid NUL terminated strings for the call.
        unsafe {
            gust_downloads_claim_response(
                self.0,
                url.as_ptr(),
                c_int::from(status),
                content_type.as_ptr(),
                content_disposition.as_ptr(),
            ) != 0
        }
    }

    /// JSON array describing every download.
    pub fn list_json(&self) -> String {
        // SAFETY: the native side returns a malloc'd NUL terminated string that is freed once.
        unsafe {
            let raw = gust_downloads_list_json(self.0);
            let list = CStr::from_ptr(raw).to_string_lossy().into_owned();
            gust_downloads_free_string(raw);
            list
        }
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        // SAFETY: the handle came from gust_downloads_create and is released exactly once.
        unsafe { gust_downloads_destroy(self.0) };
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
#[path = "tests/downloads.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/downloads_manager.rs"]
mod manager_tests;
