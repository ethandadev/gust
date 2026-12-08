use std::ffi::c_void;
use std::slice;
use std::time::Duration;

pub struct Response {
    pub url: String,
    pub status: u16,
    pub content_type: String,
    pub restricts_scripts: bool,
    pub body: Vec<u8>,
    pub headers_elapsed: Option<Duration>,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NativeBytes {
    data: *const u8,
    len: usize,
}

impl NativeBytes {
    fn borrowed(bytes: &[u8]) -> Self {
        if bytes.is_empty() {
            return Self::default();
        }

        Self {
            data: bytes.as_ptr(),
            len: bytes.len(),
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct NativeResponse {
    owner: *const c_void,
    url: NativeBytes,
    content_type: NativeBytes,
    body: NativeBytes,
    error: NativeBytes,
    headers_elapsed_nanos: u64,
    status: u16,
    has_headers_elapsed: u8,
    restricts_scripts: u8,
}

impl NativeResponse {
    fn bytes(&self, bytes: NativeBytes) -> &[u8] {
        if bytes.len == 0 {
            return &[];
        }

        // SAFETY: The native result retains its nonempty buffers until its owner is released.
        // This reference cannot outlive the result.
        unsafe { slice::from_raw_parts(bytes.data, bytes.len) }
    }
}

impl Drop for NativeResponse {
    fn drop(&mut self) {
        if !self.owner.is_null() {
            // SAFETY: rustweb_fetch transferred one retain, released here exactly once.
            unsafe { rustweb_release_fetch_response(self.owner) };
        }
    }
}

unsafe extern "C" {
    fn rustweb_fetch(
        url: NativeBytes,
        document_url: NativeBytes,
        fixture_root: NativeBytes,
        out: *mut NativeResponse,
    );
    fn rustweb_release_fetch_response(owner: *const c_void);
}

pub fn fetch(url: &str) -> Result<Response, String> {
    fetch_inner(url, "", &[])
}

pub fn fetch_script(document_url: &str, src: &str) -> Result<String, String> {
    fetch_script_inner(document_url, src, &[])
}

fn fetch_script_inner(
    document_url: &str,
    src: &str,
    fixture_root: &[u8],
) -> Result<String, String> {
    if document_url.is_empty() {
        return Err("expected an absolute HTTPS document URL".into());
    }

    let response = fetch_inner(src, document_url, fixture_root)?;
    String::from_utf8(response.body).map_err(|_| "script response is not valid UTF-8".into())
}

#[cfg(test)]
pub(crate) fn fetch_with_fixture_root(url: &str, der: &[u8]) -> Result<Response, String> {
    if der.is_empty() {
        return Err("missing fixture root certificate".into());
    }

    fetch_inner(url, "", der)
}

#[cfg(test)]
pub(crate) fn fetch_script_with_fixture_root(
    document_url: &str,
    src: &str,
    der: &[u8],
) -> Result<String, String> {
    if der.is_empty() {
        return Err("missing fixture root certificate".into());
    }

    fetch_script_inner(document_url, src, der)
}

fn fetch_inner(url: &str, document_url: &str, fixture_root: &[u8]) -> Result<Response, String> {
    let mut raw = NativeResponse::default();
    // SAFETY: The input slices stay alive through this synchronous call. The native side
    // initializes raw and retains the allocations needed to copy out the result.
    unsafe {
        rustweb_fetch(
            NativeBytes::borrowed(url.as_bytes()),
            NativeBytes::borrowed(document_url.as_bytes()),
            NativeBytes::borrowed(fixture_root),
            &mut raw,
        );
    }

    if raw.owner.is_null() {
        return Err("the macOS HTTPS loader returned no response".into());
    }

    if raw.error.len != 0 {
        return Err(String::from_utf8_lossy(raw.bytes(raw.error)).into_owned());
    }

    Ok(Response {
        url: String::from_utf8_lossy(raw.bytes(raw.url)).into_owned(),
        status: raw.status,
        content_type: String::from_utf8_lossy(raw.bytes(raw.content_type)).into_owned(),
        restricts_scripts: raw.restricts_scripts != 0,
        body: raw.bytes(raw.body).to_vec(),
        headers_elapsed: (raw.has_headers_elapsed != 0)
            .then(|| Duration::from_nanos(raw.headers_elapsed_nanos)),
    })
}

#[cfg(test)]
#[path = "../tests/support/net.rs"]
mod tests;
