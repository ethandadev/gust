//! Blocking WSS transport for a native worker thread.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::slice;

const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSED: u8 = 3;
const SENT: u8 = 4;

#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    Text(String),
    Binary(Vec<u8>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Message(Message),
    Closed(u16),
}

#[repr(C)]
struct NativeBytes {
    data: *const u8,
    len: usize,
}

impl From<&[u8]> for NativeBytes {
    fn from(bytes: &[u8]) -> Self {
        Self {
            data: bytes.as_ptr(),
            len: bytes.len(),
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct NativeResult {
    owner: *const c_void,
    data: *const u8,
    len: usize,
    close_code: u16,
    kind: u8,
}

impl NativeResult {
    fn bytes(&self) -> &[u8] {
        if self.len == 0 {
            return &[];
        }
        // SAFETY: The native result retains the buffer until this value is dropped.
        unsafe { slice::from_raw_parts(self.data, self.len) }
    }

    fn error(&self) -> String {
        String::from_utf8_lossy(self.bytes()).into_owned()
    }
}

impl Drop for NativeResult {
    fn drop(&mut self) {
        if !self.owner.is_null() {
            // SAFETY: The result owns one native retain.
            unsafe { gust_socket_release_data(self.owner) };
        }
    }
}

unsafe extern "C" {
    fn gust_socket_connect(
        endpoint: NativeBytes,
        document_origin: NativeBytes,
        fixture_root: NativeBytes,
        result: *mut NativeResult,
    ) -> *mut c_void;
    fn gust_socket_send(
        socket: *mut c_void,
        kind: u8,
        bytes: NativeBytes,
        result: *mut NativeResult,
    );
    fn gust_socket_receive(socket: *mut c_void, result: *mut NativeResult);
    fn gust_socket_release(socket: *mut c_void, graceful: u8);
    fn gust_socket_release_data(owner: *const c_void);
}

#[derive(Debug)]
pub struct Socket {
    handle: Option<NonNull<c_void>>,
}

impl Socket {
    /// Opens a WSS endpoint using the caller's HTTPS document origin.
    /// The handshake has a ten-second deadline.
    pub fn connect(url: &str, document_origin: &str) -> Result<Self, String> {
        Self::connect_inner(url, document_origin, &[])
    }

    fn connect_inner(
        url: &str,
        document_origin: &str,
        fixture_root: &[u8],
    ) -> Result<Self, String> {
        let mut result = NativeResult::default();
        // SAFETY: Native code borrows the slices for this call and returns an owned handle on success.
        let handle = unsafe {
            gust_socket_connect(
                url.as_bytes().into(),
                document_origin.as_bytes().into(),
                fixture_root.into(),
                &mut result,
            )
        };
        let handle = NonNull::new(handle).ok_or_else(|| result.error())?;
        Ok(Self {
            handle: Some(handle),
        })
    }

    /// Sends one message of at most 1 MiB. A network failure closes the connection.
    pub fn send(&mut self, message: &Message) -> Result<(), String> {
        let handle = self.open_handle()?;
        let (kind, bytes) = match message {
            Message::Text(text) => (TEXT, text.as_bytes()),
            Message::Binary(bytes) => (BINARY, bytes.as_slice()),
        };
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err("WebSocket message exceeds 1 MiB".into());
        }
        let mut result = NativeResult::default();
        // SAFETY: The handle remains live and the native call borrows the buffer for this call.
        unsafe { gust_socket_send(handle.as_ptr(), kind, bytes.into(), &mut result) };
        if result.kind == SENT {
            Ok(())
        } else {
            self.release(false);
            Err(result.error())
        }
    }

    /// Waits up to thirty seconds for a message or peer close. A timeout closes the connection.
    pub fn receive(&mut self) -> Result<Event, String> {
        let handle = self.open_handle()?;
        let mut result = NativeResult::default();
        // SAFETY: The handle remains live and the result owns its buffer.
        unsafe { gust_socket_receive(handle.as_ptr(), &mut result) };
        match result.kind {
            TEXT => String::from_utf8(result.bytes().to_vec())
                .map(|text| Event::Message(Message::Text(text)))
                .map_err(|_| "WebSocket text is not valid UTF-8".into()),
            BINARY => Ok(Event::Message(Message::Binary(result.bytes().to_vec()))),
            CLOSED => {
                self.close();
                Ok(Event::Closed(result.close_code))
            }
            _ => {
                self.release(false);
                Err(result.error())
            }
        }
    }

    /// Initiates normal closure and releases the local handle.
    pub fn close(&mut self) {
        self.release(true);
    }

    fn release(&mut self, graceful: bool) {
        if let Some(handle) = self.handle.take() {
            // SAFETY: The handle owns one native retain and is consumed here.
            unsafe { gust_socket_release(handle.as_ptr(), u8::from(graceful)) };
        }
    }

    fn open_handle(&self) -> Result<NonNull<c_void>, String> {
        self.handle.ok_or_else(|| "WebSocket is closed".into())
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
#[path = "../tests/support/socket_tests.rs"]
mod tests;
