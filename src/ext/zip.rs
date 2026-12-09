//! Unpacking `.crx` and `.xpi`/`.zip` extension packages without third-party code:
//! CRC-32, an RFC 1951 inflater, a strict ZIP reader and a CRX header stripper.
//!
//! The reader is deliberately unforgiving. An archive is rejected as a whole when any
//! entry has a name that could leave the extension directory, when two entries collide
//! (including on case-insensitive volumes), when compressed ranges overlap, when sizes or
//! checksums lie, or when it uses features Gust does not need (encryption, ZIP64, multiple
//! disks, symlinks). Output is held in memory under hard caps; [`extract_to_dir`] is the only
//! place that touches the filesystem.
//!
//! Signatures are NOT verified. A CRX's RSA/ECDSA proofs and an XPI's `META-INF` signature are
//! skipped, so the result is only as trustworthy as the channel that delivered the file.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Component, Path};

use super::manifest::{normalize_ext_path, LocaleProvider, Manifest, ManifestError};

#[derive(Clone, Copy, Debug)]
pub struct UnpackLimits {
    pub max_archive_bytes: usize,
    pub max_entries: usize,
    pub max_file_bytes: usize,
    pub max_total_bytes: usize,
}

impl Default for UnpackLimits {
    fn default() -> Self {
        UnpackLimits {
            max_archive_bytes: 128 * 1024 * 1024,
            max_entries: 20_000,
            max_file_bytes: 64 * 1024 * 1024,
            max_total_bytes: 256 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnpackError(pub String);

impl fmt::Display for UnpackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "package: {}", self.0)
    }
}

impl std::error::Error for UnpackError {}

fn err<T>(message: impl Into<String>) -> Result<T, UnpackError> {
    Err(UnpackError(message.into()))
}

// ---------------------------------------------------------------------------
// CRC-32
// ---------------------------------------------------------------------------

fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    table
}

pub fn crc32(data: &[u8]) -> u32 {
    let table = crc_table();
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = table[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

// ---------------------------------------------------------------------------
// Inflate (RFC 1951), after Mark Adler's `puff`
// ---------------------------------------------------------------------------

const MAX_BITS: usize = 15;
const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct Huffman {
    count: [u16; MAX_BITS + 1],
    symbol: Vec<u16>,
}

impl Huffman {
    /// Returns the table and the "left" value: 0 complete, >0 incomplete, <0 over-subscribed.
    fn build(lengths: &[u8]) -> (Huffman, i32) {
        let mut count = [0u16; MAX_BITS + 1];
        for &l in lengths {
            count[l as usize] += 1;
        }
        let mut table = Huffman {
            count,
            symbol: vec![0; lengths.len()],
        };
        if count[0] as usize == lengths.len() {
            return (table, 0);
        }
        let mut left = 1i32;
        for &used in &count[1..=MAX_BITS] {
            left <<= 1;
            left -= i32::from(used);
            if left < 0 {
                return (table, left);
            }
        }
        let mut offsets = [0u16; MAX_BITS + 2];
        for len in 1..=MAX_BITS {
            offsets[len + 1] = offsets[len] + count[len];
        }
        for (symbol, &l) in lengths.iter().enumerate() {
            if l != 0 {
                table.symbol[offsets[l as usize] as usize] = symbol as u16;
                offsets[l as usize] += 1;
            }
        }
        (table, left)
    }
}

struct Inflater<'a> {
    input: &'a [u8],
    pos: usize,
    bitbuf: u32,
    bitcnt: u32,
    out: Vec<u8>,
    max_out: usize,
}

impl<'a> Inflater<'a> {
    fn bits(&mut self, need: u32) -> Result<u32, UnpackError> {
        let mut value = self.bitbuf;
        while self.bitcnt < need {
            let Some(&byte) = self.input.get(self.pos) else {
                return err("deflate stream ended unexpectedly");
            };
            self.pos += 1;
            value |= u32::from(byte) << self.bitcnt;
            self.bitcnt += 8;
        }
        self.bitbuf = value >> need;
        self.bitcnt -= need;
        Ok(value & ((1u32 << need) - 1))
    }

    fn decode(&mut self, h: &Huffman) -> Result<u16, UnpackError> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..=MAX_BITS {
            code |= self.bits(1)? as i32;
            let count = i32::from(h.count[len]);
            if code - count < first {
                return Ok(h.symbol[(index + (code - first)) as usize]);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        err("invalid Huffman code in deflate stream")
    }

    fn stored(&mut self) -> Result<(), UnpackError> {
        self.bitbuf = 0;
        self.bitcnt = 0;
        let header = self
            .input
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| UnpackError("truncated stored block".into()))?;
        let len = u16::from_le_bytes([header[0], header[1]]);
        let nlen = u16::from_le_bytes([header[2], header[3]]);
        if len != !nlen {
            return err("corrupt stored block length");
        }
        self.pos += 4;
        let len = len as usize;
        let body = self
            .input
            .get(self.pos..self.pos + len)
            .ok_or_else(|| UnpackError("truncated stored block".into()))?;
        if self.out.len() + len > self.max_out {
            return err("decompressed data exceeds the declared size");
        }
        self.out.extend_from_slice(body);
        self.pos += len;
        Ok(())
    }

    fn codes(&mut self, lencode: &Huffman, distcode: &Huffman) -> Result<(), UnpackError> {
        loop {
            let symbol = self.decode(lencode)?;
            if symbol < 256 {
                if self.out.len() >= self.max_out {
                    return err("decompressed data exceeds the declared size");
                }
                self.out.push(symbol as u8);
            } else if symbol == 256 {
                return Ok(());
            } else {
                let symbol = (symbol - 257) as usize;
                if symbol >= 29 {
                    return err("invalid length symbol in deflate stream");
                }
                let len = LENGTH_BASE[symbol] as usize
                    + self.bits(u32::from(LENGTH_EXTRA[symbol]))? as usize;
                let dsym = self.decode(distcode)? as usize;
                if dsym >= 30 {
                    return err("invalid distance symbol in deflate stream");
                }
                let dist =
                    DIST_BASE[dsym] as usize + self.bits(u32::from(DIST_EXTRA[dsym]))? as usize;
                if dist > self.out.len() {
                    return err("deflate distance reaches before the start of the data");
                }
                if self.out.len() + len > self.max_out {
                    return err("decompressed data exceeds the declared size");
                }
                for _ in 0..len {
                    let byte = self.out[self.out.len() - dist];
                    self.out.push(byte);
                }
            }
        }
    }

    fn fixed(&mut self) -> Result<(), UnpackError> {
        let mut lengths = [0u8; 288];
        for (i, l) in lengths.iter_mut().enumerate() {
            *l = match i {
                0..=143 => 8,
                144..=255 => 9,
                256..=279 => 7,
                _ => 8,
            };
        }
        let (lencode, _) = Huffman::build(&lengths);
        let (distcode, _) = Huffman::build(&[5u8; 30]);
        self.codes(&lencode, &distcode)
    }

    fn dynamic(&mut self) -> Result<(), UnpackError> {
        let nlen = self.bits(5)? as usize + 257;
        let ndist = self.bits(5)? as usize + 1;
        let ncode = self.bits(4)? as usize + 4;
        if nlen > 286 || ndist > 30 {
            return err("too many length or distance codes");
        }
        let mut lengths = [0u8; 320];
        for &slot in CODE_LENGTH_ORDER.iter().take(ncode) {
            lengths[slot] = self.bits(3)? as u8;
        }
        let (lencode, left) = Huffman::build(&lengths[..19]);
        if left != 0 {
            return err("incomplete code-length code");
        }
        let mut index = 0;
        let mut lengths = [0u8; 320];
        while index < nlen + ndist {
            let symbol = self.decode(&lencode)?;
            if symbol < 16 {
                lengths[index] = symbol as u8;
                index += 1;
            } else {
                let (previous, repeat) = match symbol {
                    16 => {
                        if index == 0 {
                            return err("repeat code with nothing to repeat");
                        }
                        (lengths[index - 1], 3 + self.bits(2)? as usize)
                    }
                    17 => (0, 3 + self.bits(3)? as usize),
                    _ => (0, 11 + self.bits(7)? as usize),
                };
                if index + repeat > nlen + ndist {
                    return err("too many code lengths");
                }
                for _ in 0..repeat {
                    lengths[index] = previous;
                    index += 1;
                }
            }
        }
        if lengths[256] == 0 {
            return err("missing end-of-block code");
        }
        let (lit, left) = Huffman::build(&lengths[..nlen]);
        if left < 0 || (left > 0 && nlen != (lit.count[0] + lit.count[1]) as usize) {
            return err("invalid literal/length code");
        }
        let (dist, left) = Huffman::build(&lengths[nlen..nlen + ndist]);
        if left < 0 || (left > 0 && ndist != (dist.count[0] + dist.count[1]) as usize) {
            return err("invalid distance code");
        }
        self.codes(&lit, &dist)
    }
}

/// Inflate a raw deflate stream, refusing to produce more than `max_out` bytes.
pub fn inflate(data: &[u8], max_out: usize) -> Result<Vec<u8>, UnpackError> {
    let mut state = Inflater {
        input: data,
        pos: 0,
        bitbuf: 0,
        bitcnt: 0,
        out: Vec::new(),
        max_out,
    };
    loop {
        let last = state.bits(1)?;
        match state.bits(2)? {
            0 => state.stored()?,
            1 => state.fixed()?,
            2 => state.dynamic()?,
            _ => return err("invalid deflate block type"),
        }
        if last == 1 {
            return Ok(state.out);
        }
    }
}

// ---------------------------------------------------------------------------
// CRX
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CrxHeader {
    pub version: u32,
    /// Bytes before the embedded ZIP.
    pub zip_offset: usize,
}

const CRX_MAX_HEADER: usize = 1024 * 1024;

pub fn is_crx(data: &[u8]) -> bool {
    data.starts_with(b"Cr24")
}

/// Locate the ZIP inside a CRX2 or CRX3 file. Signatures are not checked.
pub fn strip_crx(data: &[u8]) -> Result<(CrxHeader, &[u8]), UnpackError> {
    if !is_crx(data) {
        return err("not a CRX file (missing \"Cr24\" magic)");
    }
    let u32_at = |offset: usize| -> Result<usize, UnpackError> {
        data.get(offset..offset + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
            .ok_or_else(|| UnpackError("truncated CRX header".into()))
    };
    let version = u32_at(4)? as u32;
    let zip_offset = match version {
        2 => {
            let key = u32_at(8)?;
            let sig = u32_at(12)?;
            if key > CRX_MAX_HEADER || sig > CRX_MAX_HEADER {
                return err("CRX2 key or signature is implausibly large");
            }
            16 + key + sig
        }
        3 => {
            let header = u32_at(8)?;
            if header > CRX_MAX_HEADER {
                return err("CRX3 header is implausibly large");
            }
            12 + header
        }
        other => return err(format!("unsupported CRX version {other}")),
    };
    let zip = data
        .get(zip_offset..)
        .filter(|z| !z.is_empty())
        .ok_or_else(|| UnpackError("CRX header runs past the end of the file".into()))?;
    Ok((
        CrxHeader {
            version,
            zip_offset,
        },
        zip,
    ))
}

// ---------------------------------------------------------------------------
// ZIP
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unpacked {
    pub files: BTreeMap<String, Vec<u8>>,
    pub dirs: BTreeSet<String>,
    /// Set when the package came from a CRX.
    pub crx: Option<CrxHeader>,
}

fn u16_at(d: &[u8], o: usize) -> Result<u16, UnpackError> {
    d.get(o..o + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or_else(|| UnpackError("truncated ZIP structure".into()))
}

fn u32_at(d: &[u8], o: usize) -> Result<u32, UnpackError> {
    d.get(o..o + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| UnpackError("truncated ZIP structure".into()))
}

struct CentralEntry {
    name: Vec<u8>,
    flags: u16,
    method: u16,
    crc: u32,
    compressed: usize,
    uncompressed: usize,
    local_offset: usize,
    made_by: u16,
    external_attrs: u32,
}

fn find_eocd(data: &[u8]) -> Result<usize, UnpackError> {
    if data.len() < 22 {
        return err("file is too small to be a ZIP archive");
    }
    let lowest = data.len().saturating_sub(22 + 65535);
    for pos in (lowest..=data.len() - 22).rev() {
        if data[pos..pos + 4] == [0x50, 0x4b, 0x05, 0x06] {
            let comment = u16_at(data, pos + 20)? as usize;
            if pos + 22 + comment == data.len() {
                return Ok(pos);
            }
        }
    }
    err("ZIP end-of-central-directory record not found (or trailing data after it)")
}

fn escape(name: &[u8]) -> String {
    String::from_utf8_lossy(name)
        .chars()
        .take(120)
        .flat_map(char::escape_default)
        .collect()
}

/// Validate an entry name and return `(canonical path, is_dir)`.
fn check_entry_name(raw: &[u8]) -> Result<(String, bool), UnpackError> {
    let shown = escape(raw);
    let name = std::str::from_utf8(raw)
        .map_err(|_| UnpackError(format!("entry name \"{shown}\" is not valid UTF-8")))?;
    if name.is_empty() {
        return err("entry with an empty name");
    }
    if name.starts_with('/') {
        return err(format!("entry \"{shown}\" has an absolute path"));
    }
    let (path, is_dir) = match name.strip_suffix('/') {
        Some(p) => (p, true),
        None => (name, false),
    };
    let canonical =
        normalize_ext_path(path).map_err(|m| UnpackError(format!("entry \"{shown}\": {m}")))?;
    if canonical != path {
        return err(format!(
            "entry \"{shown}\" is not in canonical form (\"{canonical}\")"
        ));
    }
    Ok((canonical, is_dir))
}

pub fn unpack_zip(data: &[u8], limits: &UnpackLimits) -> Result<Unpacked, UnpackError> {
    if data.len() > limits.max_archive_bytes {
        return err(format!(
            "archive is {} bytes, limit is {}",
            data.len(),
            limits.max_archive_bytes
        ));
    }
    let eocd = find_eocd(data)?;
    let disk = u16_at(data, eocd + 4)?;
    let cd_disk = u16_at(data, eocd + 6)?;
    let entries_here = u16_at(data, eocd + 8)?;
    let entries_total = u16_at(data, eocd + 10)?;
    let cd_size = u32_at(data, eocd + 12)?;
    let cd_offset = u32_at(data, eocd + 16)?;
    if entries_total == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF {
        return err("ZIP64 archives are not supported");
    }
    if disk != 0 || cd_disk != 0 || entries_here != entries_total {
        return err("multi-disk ZIP archives are not supported");
    }
    let (cd_size, cd_offset) = (cd_size as usize, cd_offset as usize);
    if cd_offset.checked_add(cd_size).is_none_or(|end| end > eocd) {
        return err("central directory lies outside the archive");
    }
    if entries_total as usize > limits.max_entries {
        return err(format!(
            "archive has {entries_total} entries, limit is {}",
            limits.max_entries
        ));
    }

    // Central directory.
    let mut entries = Vec::with_capacity(entries_total as usize);
    let mut pos = cd_offset;
    for _ in 0..entries_total {
        if u32_at(data, pos)? != 0x0201_4b50 {
            return err("bad central directory entry signature");
        }
        let name_len = u16_at(data, pos + 28)? as usize;
        let extra_len = u16_at(data, pos + 30)? as usize;
        let comment_len = u16_at(data, pos + 32)? as usize;
        let disk_start = u16_at(data, pos + 34)?;
        let end = pos + 46 + name_len + extra_len + comment_len;
        if end > cd_offset + cd_size {
            return err("central directory entry runs past the directory");
        }
        if disk_start != 0 {
            return err("multi-disk ZIP archives are not supported");
        }
        let compressed = u32_at(data, pos + 20)?;
        let uncompressed = u32_at(data, pos + 24)?;
        let local_offset = u32_at(data, pos + 42)?;
        if compressed == 0xFFFF_FFFF || uncompressed == 0xFFFF_FFFF || local_offset == 0xFFFF_FFFF {
            return err("ZIP64 entries are not supported");
        }
        entries.push(CentralEntry {
            name: data[pos + 46..pos + 46 + name_len].to_vec(),
            flags: u16_at(data, pos + 8)?,
            method: u16_at(data, pos + 10)?,
            crc: u32_at(data, pos + 16)?,
            compressed: compressed as usize,
            uncompressed: uncompressed as usize,
            local_offset: local_offset as usize,
            made_by: u16_at(data, pos + 4)?,
            external_attrs: u32_at(data, pos + 38)?,
        });
        pos = end;
    }
    if pos != cd_offset + cd_size {
        return err("central directory size does not match its entries");
    }

    let mut out = Unpacked::default();
    let mut seen: BTreeMap<String, String> = BTreeMap::new(); // lower-cased path -> canonical path
    let mut names: BTreeMap<String, String> = BTreeMap::new(); // every path and parent, lower-cased
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut total = 0usize;

    for entry in &entries {
        let (path, is_dir) = check_entry_name(&entry.name)?;
        let shown = escape(&entry.name);
        if entry.flags & 0x0001 != 0 || entry.flags & 0x0040 != 0 {
            return err(format!("entry \"{shown}\" is encrypted"));
        }
        if entry.made_by >> 8 == 3 {
            let kind = (entry.external_attrs >> 16) & 0o170000;
            match kind {
                0 | 0o100000 | 0o040000 => {}
                0o120000 => return err(format!("entry \"{shown}\" is a symbolic link")),
                _ => return err(format!("entry \"{shown}\" is a special file")),
            }
            if is_dir != (kind == 0o040000) && kind != 0 {
                return err(format!("entry \"{shown}\" has a name/type mismatch"));
            }
        }
        let lower = path.to_lowercase();
        match seen.get(&lower) {
            Some(existing) if *existing == path => {
                return err(format!("duplicate entry \"{shown}\""))
            }
            Some(existing) => {
                return err(format!(
                    "entries \"{existing}\" and \"{path}\" collide on case-insensitive filesystems"
                ))
            }
            None => {
                seen.insert(lower, path.clone());
            }
        }
        // Implied parent directories must not differ only by case from each other or from an entry.
        let mut prefix = String::new();
        for part in path.split('/') {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            match names.get(&prefix.to_lowercase()) {
                Some(existing) if *existing != prefix => {
                    return err(format!(
                        "\"{existing}\" and \"{prefix}\" collide on case-insensitive filesystems"
                    ))
                }
                Some(_) => {}
                None => {
                    names.insert(prefix.to_lowercase(), prefix.clone());
                }
            }
        }
        if is_dir {
            if entry.uncompressed != 0 {
                return err(format!("directory entry \"{shown}\" has data"));
            }
            out.dirs.insert(path);
            continue;
        }
        if entry.uncompressed > limits.max_file_bytes {
            return err(format!(
                "entry \"{shown}\" is {} bytes, per-file limit is {}",
                entry.uncompressed, limits.max_file_bytes
            ));
        }
        total = total.saturating_add(entry.uncompressed);
        if total > limits.max_total_bytes {
            return err(format!(
                "archive expands beyond {} bytes",
                limits.max_total_bytes
            ));
        }

        // Local header.
        let lo = entry.local_offset;
        if u32_at(data, lo)? != 0x0403_4b50 {
            return err(format!("entry \"{shown}\" has a bad local header"));
        }
        let local_flags = u16_at(data, lo + 6)?;
        if local_flags & 0x0001 != 0 {
            return err(format!("entry \"{shown}\" is encrypted"));
        }
        let name_len = u16_at(data, lo + 26)? as usize;
        let extra_len = u16_at(data, lo + 28)? as usize;
        let start = lo + 30 + name_len + extra_len;
        let end = start
            .checked_add(entry.compressed)
            .filter(|e| *e <= cd_offset);
        let Some(end) = end else {
            return err(format!("entry \"{shown}\" data lies outside the archive"));
        };
        if start > end {
            return err(format!("entry \"{shown}\" data lies outside the archive"));
        }
        ranges.push((lo, end));
        let compressed = &data[start..end];
        let content = match entry.method {
            0 => {
                if entry.compressed != entry.uncompressed {
                    return err(format!("stored entry \"{shown}\" has mismatched sizes"));
                }
                compressed.to_vec()
            }
            8 => inflate(compressed, entry.uncompressed)
                .map_err(|e| UnpackError(format!("entry \"{shown}\": {}", e.0)))?,
            other => {
                return err(format!(
                    "entry \"{shown}\" uses unsupported compression method {other}"
                ))
            }
        };
        if content.len() != entry.uncompressed {
            return err(format!(
                "entry \"{shown}\" is {} bytes but declares {}",
                content.len(),
                entry.uncompressed
            ));
        }
        if crc32(&content) != entry.crc {
            return err(format!("entry \"{shown}\" fails its CRC-32 check"));
        }
        out.files.insert(path, content);
    }

    // Overlapping local records are the signature of a zip bomb or a parser-differential attack.
    ranges.sort_unstable();
    if ranges.windows(2).any(|w| w[1].0 < w[0].1) {
        return err("entries overlap each other in the archive");
    }

    // A path cannot be both a file and a directory (or have a file as an ancestor).
    for path in out.files.keys().chain(out.dirs.iter()) {
        let mut ancestor = String::new();
        let parts: Vec<&str> = path.split('/').collect();
        for part in &parts[..parts.len() - 1] {
            if !ancestor.is_empty() {
                ancestor.push('/');
            }
            ancestor.push_str(part);
            if out.files.contains_key(&ancestor) {
                return err(format!("\"{path}\" lies under the file \"{ancestor}\""));
            }
        }
    }
    for dir in &out.dirs {
        if out.files.contains_key(dir) {
            return err(format!("\"{dir}\" is both a file and a directory"));
        }
    }
    Ok(out)
}

/// Unpack a `.crx`, `.xpi` or `.zip`, require `manifest.json` at its root, and return the contents.
pub fn unpack_extension(data: &[u8], limits: &UnpackLimits) -> Result<Unpacked, UnpackError> {
    let (crx, zip) = if is_crx(data) {
        let (header, zip) = strip_crx(data)?;
        (Some(header), zip)
    } else {
        (None, data)
    };
    let mut unpacked = unpack_zip(zip, limits)?;
    unpacked.crx = crx;
    if !unpacked.files.contains_key("manifest.json") {
        let nested = unpacked
            .files
            .keys()
            .find(|p| p.ends_with("/manifest.json"));
        return err(match nested {
            Some(p) => format!("manifest.json is not at the archive root (found \"{p}\"); zip the folder's contents, not the folder"),
            None => "manifest.json not found at the archive root".to_string(),
        });
    }
    Ok(unpacked)
}

impl LocaleProvider for Unpacked {
    fn locales(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        for path in self.files.keys() {
            if let Some(rest) = path.strip_prefix("_locales/") {
                if let Some((locale, file)) = rest.split_once('/') {
                    if file == "messages.json" {
                        names.insert(locale.to_string());
                    }
                }
            }
        }
        names.into_iter().collect()
    }

    fn read_messages(&self, locale: &str) -> Option<String> {
        let bytes = self
            .files
            .get(&format!("_locales/{locale}/messages.json"))?;
        String::from_utf8(bytes.clone()).ok()
    }
}

impl Unpacked {
    pub fn parse_manifest(&self, ui_locale: &str) -> Result<Manifest, ManifestError> {
        let bytes = self
            .files
            .get("manifest.json")
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let text = std::str::from_utf8(bytes).map_err(|_| ManifestError {
            field: String::new(),
            message: "manifest.json is not valid UTF-8".into(),
        })?;
        Manifest::parse(text, self, ui_locale)
    }

    pub fn total_bytes(&self) -> usize {
        self.files.values().map(Vec::len).sum()
    }
}

/// Write an unpacked package into `dest`, which must not exist or must be an empty directory.
///
/// Every path was validated at unpack time; this function re-checks that each is a chain of
/// plain components and creates files exclusively (`O_EXCL`), so an existing file or symlink is
/// never written through. `dest` must be a private directory that no other process is racing on.
pub fn extract_to_dir(unpacked: &Unpacked, dest: &Path) -> Result<(), UnpackError> {
    match fs::symlink_metadata(dest) {
        Ok(meta) => {
            if !meta.is_dir() {
                return err(format!("{} exists and is not a directory", dest.display()));
            }
            let mut listing = fs::read_dir(dest)
                .map_err(|e| UnpackError(format!("cannot read {}: {e}", dest.display())))?;
            if listing.next().is_some() {
                return err(format!("{} is not empty", dest.display()));
            }
        }
        Err(_) => fs::create_dir_all(dest)
            .map_err(|e| UnpackError(format!("cannot create {}: {e}", dest.display())))?,
    }
    let plain = |p: &str| {
        Path::new(p)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    };
    for dir in &unpacked.dirs {
        if !plain(dir) {
            return err(format!("refusing unsafe directory path \"{dir}\""));
        }
        fs::create_dir_all(dest.join(dir))
            .map_err(|e| UnpackError(format!("cannot create \"{dir}\": {e}")))?;
    }
    for (path, content) in &unpacked.files {
        if !plain(path) {
            return err(format!("refusing unsafe file path \"{path}\""));
        }
        let target = dest.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| UnpackError(format!("cannot create directory for \"{path}\": {e}")))?;
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(|e| UnpackError(format!("cannot create \"{path}\": {e}")))?;
        file.write_all(content)
            .map_err(|e| UnpackError(format!("cannot write \"{path}\": {e}")))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXED: &str = "cb48cdc9c957c8402701";
    const DYNAMIC: &str = "2d928b8d034108435ba135031e3efd1770667352b4c94cc03c9b7510743d020803388c8539e006d209dd8533dd9ecefd7c11754dc576926993c4e39aab38555eea6d24dbccc37b71129a21955103d1d516819386ff1ead833b6cf3fb2190e10d597bba2ed6fd676675b0aae7e4ec7ccd9a438ab5ab52e0b611f374dfa696cfc092133ae2e7b35d6c7128876bc8a7aa538017599d0799cc793d1aa4be73456bb984ec4c080b211057240935636da52eca6fcef05d6afa16032c65dc7f76e5ad8474e012cb8105f5e12a5ec5fc4b0fd6279e48df95b6dfe1e2f0db929494fd6bd726a4a1da779b52386cf24bd3f8e56c754fa188b32e0af55dc1111cb56e32d1d8412a79c75ce462d29abf8d68ebdf32ca303730247290e68373318a7eceeccbe2b5a7fb5bad48de710abdf9bf63ad271499f4f660cf4a8e22c553de8831dbef3599c7d245293bb57d397eafa7e7b225b6effcc761e20f";
    const DYNAMIC_PLAIN: &str = "62616561656261656163616163206161656965636a61206261616220616565626561616165636265646220666165656866626a616367616561656765686265656564206964656166656a2062626561646161616761616268616465682020626362686a61616161656562616362656965656565616867682063636165616161616261616161626168656161626261206a6465616162622061616965616561656a20666262616765676261206a2020206761656261616261656964696a696261616161656820656520616568676764612062206a63636966616161682061206a65626561616a656569636820616162616561636168626465686369656565616461612061646665626565206165616267656567686465656565646564696668696165692061616461616165206861666561686a616963656a206163656261626661656461626565616a206a616261676261636820616169656661616563616965206120612064626569626165616161616162626762656162616161666561646961206365206365656a62206665636261616167616161206865626162646164626a6a65616a6262616264656165616261636161626165656765666862626a61666561206865662061656520202065686565616161626120656565656561206765656561666161626661676a65626565676565616161676265616162656565626564646168616a696164206a6462616961656165696120656866616865616165646261626220616720616966686262636a65626362616120626961626561626968206569696566616664676562616961646262666a6165626563616161686561686a6461616162616161656867636365626261626a61656520616261636469206861616668646561636920206a616161656569666567646561676169656261616566616165656261656162646a65686461616a6662616565636165696161";
    const STORED: &str = "010b00f4ff73746f7265642064617461";
    const ZEROS: &str = "edc13101000000c2a0f54f6d0d0fa0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000805703";
    const REAL_ZIP: &str = "504b030414000000080000002100708a22372c000000310000000d0000006d616e69666573742e6a736f6eab56ca4dcccb4c4b2d2e892f4b2d2acecccf53b232d651ca4bcc4d55b2528a52d251820b2b19ea1928d50200504b0304140000000000ca74895d000000000000000000000000040000006469722f504b0304140000000800ca74895d7c8f74e256010000bc020000080000006469722f612e6a732d928b8d034108435ba135031e3efd1770667352b4c94cc03c9b7510743d020803388c8539e006d209dd8533dd9ecefd7c11754dc576926993c4e39aab38555eea6d24dbccc37b71129a21955103d1d516819386ff1ead833b6cf3fb2190e10d597bba2ed6fd676675b0aae7e4ec7ccd9a438ab5ab52e0b611f374dfa696cfc092133ae2e7b35d6c7128876bc8a7aa538017599d0799cc793d1aa4be73456bb984ec4c080b211057240935636da52eca6fcef05d6afa16032c65dc7f76e5ad8474e012cb8105f5e12a5ec5fc4b0fd6279e48df95b6dfe1e2f0db929494fd6bd726a4a1da779b52386cf24bd3f8e56c754fa188b32e0af55dc1111cb56e32d1d8412a79c75ce462d29abf8d68ebdf32ca303730247290e68373318a7eceeccbe2b5a7fb5bad48de710abdf9bf63ad271499f4f660cf4a8e22c553de8831dbef3599c7d245293bb57d397eafa7e7b225b6effcc761e20f504b0304140000000000ca74895dcf622019050000000500000005000000622e747874706c61696e504b0102140314000000080000002100708a22372c000000310000000d00000000000000000000008001000000006d616e69666573742e6a736f6e504b01021403140000000000ca74895d000000000000000000000000040000000000000000001000fd41570000006469722f504b01021403140000000800ca74895d7c8f74e256010000bc0200000800000000000000000000008001790000006469722f612e6a73504b01021403140000000000ca74895dcf62201905000000050000000500000000000000000000008001f5010000622e747874504b05060000000004000400d60000001d0200000000";

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    // ---- CRC and inflate ------------------------------------------------------------------------

    #[test]
    fn crc32_known_values() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b"a"), 0xE8B7_BE43);
    }

    #[test]
    fn inflate_fixed_dynamic_and_stored_blocks() {
        assert_eq!(
            inflate(&unhex(FIXED), 1000).unwrap(),
            b"hello hello hello hello"
        );
        assert_eq!(
            inflate(&unhex(DYNAMIC), 10_000).unwrap(),
            unhex(DYNAMIC_PLAIN)
        );
        assert_eq!(inflate(&unhex(STORED), 1000).unwrap(), b"stored data");
    }

    #[test]
    fn inflate_enforces_output_limit() {
        assert!(inflate(&unhex(FIXED), 22)
            .unwrap_err()
            .0
            .contains("exceeds"));
        assert!(inflate(&unhex(STORED), 10)
            .unwrap_err()
            .0
            .contains("exceeds"));
        // A 100 kB run of zeros stays within its limit...
        assert_eq!(inflate(&unhex(ZEROS), 100_000).unwrap().len(), 100_000);
        // ...and a bomb is cut off long before it is fully expanded.
        assert!(inflate(&unhex(ZEROS), 1_000).is_err());
    }

    #[test]
    fn inflate_rejects_corruption() {
        let good = unhex(DYNAMIC);
        assert!(inflate(&good[..good.len() / 2], 10_000).is_err()); // truncated
        assert!(inflate(&[], 10).is_err());
        assert!(inflate(&[0x07], 10).is_err()); // block type 3
        assert!(inflate(&[0x01, 0x05, 0x00, 0x00, 0x00], 10).is_err()); // bad stored length complement
        assert!(inflate(&[0x01, 0x05, 0x00, 0xfa, 0xff, b'a'], 10).is_err()); // stored body truncated
                                                                              // Distance before start: fixed block, literal 'a', then match with distance 2.
        assert!(inflate(&[0x4b, 0x04, 0x42, 0x00], 100).is_err());
        let mut flipped = good.clone();
        for i in 0..flipped.len() {
            flipped[i] ^= 0xFF;
            // Must never panic; most flips error, a few may decode to garbage within the cap.
            let _ = inflate(&flipped, 10_000);
            flipped[i] ^= 0xFF;
        }
    }

    // ---- ZIP building helpers ---------------------------------------------------------------------

    struct E {
        name: Vec<u8>,
        method: u16,
        data: Vec<u8>,
        uncompressed: u32,
        crc: u32,
        flags: u16,
        made_by: u16,
        attrs: u32,
    }

    fn stored(name: &str, content: &[u8]) -> E {
        E {
            name: name.as_bytes().to_vec(),
            method: 0,
            data: content.to_vec(),
            uncompressed: content.len() as u32,
            crc: crc32(content),
            flags: 0,
            made_by: 20,
            attrs: 0,
        }
    }

    fn build(entries: &[E], comment: &[u8]) -> Vec<u8> {
        build_with(entries, comment, |_, _| {})
    }

    /// `tweak(local_offsets, central_dir)` may patch the central directory before the EOCD is written.
    fn build_with(entries: &[E], comment: &[u8], tweak: impl Fn(&[u32], &mut Vec<u8>)) -> Vec<u8> {
        let mut out = Vec::new();
        let mut offsets = Vec::new();
        for e in entries {
            offsets.push(out.len() as u32);
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&e.flags.to_le_bytes());
            out.extend_from_slice(&e.method.to_le_bytes());
            out.extend_from_slice(&[0, 0, 0x21, 0]);
            out.extend_from_slice(&e.crc.to_le_bytes());
            out.extend_from_slice(&(e.data.len() as u32).to_le_bytes());
            out.extend_from_slice(&e.uncompressed.to_le_bytes());
            out.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&e.name);
            out.extend_from_slice(&e.data);
        }
        let cd_start = out.len();
        let mut cd = Vec::new();
        for (e, off) in entries.iter().zip(&offsets) {
            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&e.made_by.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&e.flags.to_le_bytes());
            cd.extend_from_slice(&e.method.to_le_bytes());
            cd.extend_from_slice(&[0, 0, 0x21, 0]);
            cd.extend_from_slice(&e.crc.to_le_bytes());
            cd.extend_from_slice(&(e.data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&e.uncompressed.to_le_bytes());
            cd.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes()); // extra
            cd.extend_from_slice(&0u16.to_le_bytes()); // comment
            cd.extend_from_slice(&0u16.to_le_bytes()); // disk
            cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            cd.extend_from_slice(&e.attrs.to_le_bytes());
            cd.extend_from_slice(&off.to_le_bytes());
            cd.extend_from_slice(&e.name);
        }
        tweak(&offsets, &mut cd);
        out.extend_from_slice(&cd);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(cd.len() as u32).to_le_bytes());
        out.extend_from_slice(&(cd_start as u32).to_le_bytes());
        out.extend_from_slice(&(comment.len() as u16).to_le_bytes());
        out.extend_from_slice(comment);
        out
    }

    fn manifest_entry() -> E {
        stored(
            "manifest.json",
            br#"{"manifest_version":3,"name":"Z","version":"1.0"}"#,
        )
    }

    fn unpack(entries: &[E]) -> Result<Unpacked, UnpackError> {
        unpack_zip(&build(entries, b""), &UnpackLimits::default())
    }

    fn rejected(entries: &[E]) -> String {
        unpack(entries).expect_err("should be rejected").0
    }

    // ---- ZIP reading --------------------------------------------------------------------------------

    #[test]
    fn reads_a_real_deflate_zip() {
        let u = unpack_extension(&unhex(REAL_ZIP), &UnpackLimits::default()).unwrap();
        assert_eq!(u.files.len(), 3);
        assert_eq!(u.files["b.txt"], b"plain");
        assert_eq!(u.files["dir/a.js"], unhex(DYNAMIC_PLAIN));
        assert!(u.dirs.contains("dir"));
        let m = u.parse_manifest("en").unwrap();
        assert_eq!(m.name, "Z");
        assert_eq!(u.total_bytes(), 5 + 700 + 49);
    }

    #[test]
    fn reads_stored_entries_and_directories() {
        let mut dir = stored("assets/", b"");
        dir.made_by = 3 << 8;
        dir.attrs = 0o040755 << 16;
        let mut file = stored("assets/a.txt", b"hi");
        file.made_by = 3 << 8;
        file.attrs = 0o100644 << 16;
        let u = unpack(&[manifest_entry(), dir, file]).unwrap();
        assert_eq!(u.files["assets/a.txt"], b"hi");
        assert!(u.dirs.contains("assets"));
        assert_eq!(u.crx, None);
    }

    #[test]
    fn rejects_dangerous_names() {
        for name in [
            "../evil.js",
            "a/../../evil",
            "/etc/passwd",
            "a/../b",
            "./a.js",
            "a/./b.js",
            "a//b",
            "a\\b",
            "..\\evil",
            "C:/Windows/x",
            "C:\\x",
            "a/..",
            "%2e%2e/x",
            "a/%2E%2e/b",
            "",
            "a\u{0}b",
            "dir/\u{7}x",
        ] {
            let mut e = stored(name, b"x");
            e.name = name.as_bytes().to_vec();
            let message = rejected(&[manifest_entry(), e]);
            assert!(
                message.contains("entry") || message.contains("empty"),
                "{name:?}: {message}"
            );
        }
    }

    #[test]
    fn rejects_non_utf8_names() {
        let mut e = stored("x", b"x");
        e.name = vec![0xff, 0xfe, b'a'];
        assert!(rejected(&[manifest_entry(), e]).contains("UTF-8"));
    }

    #[test]
    fn rejects_duplicates_and_case_collisions() {
        assert!(
            rejected(&[manifest_entry(), stored("a.js", b"1"), stored("a.js", b"2")])
                .contains("duplicate")
        );
        assert!(
            rejected(&[manifest_entry(), stored("a.js", b"1"), stored("A.JS", b"2")])
                .contains("case-insensitive")
        );
        assert!(
            rejected(&[manifest_entry(), stored("Dir/", b""), stored("dir/x", b"2")])
                .contains("case-insensitive")
        );
    }

    #[test]
    fn rejects_file_directory_conflicts() {
        assert!(
            rejected(&[manifest_entry(), stored("a", b"1"), stored("a/b", b"2")])
                .contains("lies under the file")
        );
        assert!(
            rejected(&[manifest_entry(), stored("a/", b""), stored("a", b"2")])
                .contains("duplicate")
        );
        let mut dir_with_data = stored("d/", b"x");
        dir_with_data.uncompressed = 1;
        assert!(rejected(&[manifest_entry(), dir_with_data]).contains("has data"));
    }

    #[test]
    fn rejects_symlinks_and_special_files() {
        let mut link = stored("evil", b"../../etc/passwd");
        link.made_by = 3 << 8;
        link.attrs = 0o120777 << 16;
        assert!(rejected(&[manifest_entry(), link]).contains("symbolic link"));
        let mut fifo = stored("pipe", b"");
        fifo.made_by = 3 << 8;
        fifo.attrs = 0o010644 << 16;
        assert!(rejected(&[manifest_entry(), fifo]).contains("special file"));
    }

    #[test]
    fn rejects_encryption_and_unsupported_methods() {
        let mut enc = stored("a", b"x");
        enc.flags = 1;
        assert!(rejected(&[manifest_entry(), enc]).contains("encrypted"));
        let mut weird = stored("a", b"x");
        weird.method = 12; // bzip2
        assert!(rejected(&[manifest_entry(), weird]).contains("unsupported compression method 12"));
    }

    #[test]
    fn rejects_lying_sizes_and_checksums() {
        let mut bad_crc = stored("a", b"data");
        bad_crc.crc ^= 1;
        assert!(rejected(&[manifest_entry(), bad_crc]).contains("CRC"));
        let mut bad_size = stored("a", b"data");
        bad_size.uncompressed = 3;
        assert!(rejected(&[manifest_entry(), bad_size]).contains("mismatched sizes"));
        // Deflate entry that claims fewer bytes than it inflates to.
        let mut shrunk = stored("a", b"x");
        shrunk.method = 8;
        shrunk.data = unhex(FIXED);
        shrunk.uncompressed = 5;
        shrunk.crc = 0;
        assert!(rejected(&[manifest_entry(), shrunk]).contains("exceeds"));
        // ...or more.
        let mut grown = stored("a", b"x");
        grown.method = 8;
        grown.data = unhex(FIXED);
        grown.uncompressed = 500;
        grown.crc = 0;
        assert!(rejected(&[manifest_entry(), grown]).contains("declares"));
    }

    #[test]
    fn enforces_limits() {
        let entries = [
            manifest_entry(),
            stored("a", &[1u8; 100]),
            stored("b", &[2u8; 100]),
        ];
        let zip = build(&entries, b"");
        let tight = |f: fn(&mut UnpackLimits)| {
            let mut l = UnpackLimits::default();
            f(&mut l);
            unpack_zip(&zip, &l).unwrap_err().0
        };
        assert!(tight(|l| l.max_entries = 2).contains("entries"));
        assert!(tight(|l| l.max_file_bytes = 50).contains("per-file limit"));
        assert!(tight(|l| l.max_total_bytes = 150).contains("expands beyond"));
        assert!(tight(|l| l.max_archive_bytes = 100).contains("archive is"));
        assert!(unpack_zip(&zip, &UnpackLimits::default()).is_ok());
    }

    #[test]
    fn rejects_overlapping_entries() {
        // Two central entries that point at the same local record.
        let entries = [manifest_entry(), stored("a", b"data"), stored("b", b"data")];
        let zip = build_with(&entries, b"", |offsets, cd| {
            // Rewrite entry 2's local offset (last 4 bytes before its name) to entry 1's.
            let first_len = 46 + entries[0].name.len();
            let second_len = 46 + entries[1].name.len();
            let at = first_len + second_len + 42;
            cd[at..at + 4].copy_from_slice(&offsets[1].to_le_bytes());
        });
        assert!(unpack_zip(&zip, &UnpackLimits::default())
            .unwrap_err()
            .0
            .contains("overlap"));
    }

    #[test]
    fn rejects_structural_damage() {
        let good = build(&[manifest_entry(), stored("a", b"data")], b"");
        for cut in [0, 10, 21, good.len() - 1] {
            assert!(
                unpack_zip(&good[..cut], &UnpackLimits::default()).is_err(),
                "cut {cut}"
            );
        }
        let mut trailing = good.clone();
        trailing.extend_from_slice(b"junk");
        assert!(unpack_zip(&trailing, &UnpackLimits::default())
            .unwrap_err()
            .0
            .contains("end-of-central-directory"));
        // Bad central signature.
        let mut bad = good.clone();
        let eocd = find_eocd(&bad).unwrap();
        let cd_off = u32_at(&bad, eocd + 16).unwrap() as usize;
        bad[cd_off] = 0;
        assert!(unpack_zip(&bad, &UnpackLimits::default())
            .unwrap_err()
            .0
            .contains("signature"));
        // ZIP64 marker, multi-disk.
        let mut z64 = good.clone();
        let e = find_eocd(&z64).unwrap();
        z64[e + 10..e + 12].copy_from_slice(&0xFFFFu16.to_le_bytes());
        assert!(unpack_zip(&z64, &UnpackLimits::default())
            .unwrap_err()
            .0
            .contains("ZIP64"));
        let mut disks = good.clone();
        disks[e + 4] = 1;
        assert!(unpack_zip(&disks, &UnpackLimits::default())
            .unwrap_err()
            .0
            .contains("multi-disk"));
        // Local header pointing outside the file.
        let mut lost = good.clone();
        let cd_off = u32_at(&lost, e + 16).unwrap() as usize;
        lost[cd_off + 42..cd_off + 46].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
        assert!(unpack_zip(&lost, &UnpackLimits::default()).is_err());
    }

    #[test]
    fn corrupting_any_byte_never_panics() {
        let good = unhex(REAL_ZIP);
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0xA5;
            let _ = unpack_zip(&bad, &UnpackLimits::default());
        }
    }

    #[test]
    fn manifest_must_be_at_the_root() {
        let nested = build(
            &[stored("ext/manifest.json", b"{}"), stored("ext/a.js", b"1")],
            b"",
        );
        let message = unpack_extension(&nested, &UnpackLimits::default())
            .unwrap_err()
            .0;
        assert!(
            message.contains("not at the archive root") && message.contains("ext/manifest.json"),
            "{message}"
        );
        let none = build(&[stored("a.js", b"1")], b"");
        assert!(unpack_extension(&none, &UnpackLimits::default())
            .unwrap_err()
            .0
            .contains("not found"));
    }

    // ---- CRX ---------------------------------------------------------------------------------------------

    fn crx3(header: &[u8], zip: &[u8]) -> Vec<u8> {
        let mut v = b"Cr24".to_vec();
        v.extend_from_slice(&3u32.to_le_bytes());
        v.extend_from_slice(&(header.len() as u32).to_le_bytes());
        v.extend_from_slice(header);
        v.extend_from_slice(zip);
        v
    }

    fn crx2(key: &[u8], sig: &[u8], zip: &[u8]) -> Vec<u8> {
        let mut v = b"Cr24".to_vec();
        v.extend_from_slice(&2u32.to_le_bytes());
        v.extend_from_slice(&(key.len() as u32).to_le_bytes());
        v.extend_from_slice(&(sig.len() as u32).to_le_bytes());
        v.extend_from_slice(key);
        v.extend_from_slice(sig);
        v.extend_from_slice(zip);
        v
    }

    #[test]
    fn unpacks_crx2_and_crx3() {
        let zip = build(&[manifest_entry(), stored("a.js", b"1")], b"");
        let u = unpack_extension(&crx3(&[7u8; 40], &zip), &UnpackLimits::default()).unwrap();
        assert_eq!(
            u.crx,
            Some(CrxHeader {
                version: 3,
                zip_offset: 52
            })
        );
        assert_eq!(u.files.len(), 2);
        let u = unpack_extension(
            &crx2(&[1u8; 30], &[2u8; 20], &zip),
            &UnpackLimits::default(),
        )
        .unwrap();
        assert_eq!(u.crx.unwrap().version, 2);
        assert_eq!(u.crx.unwrap().zip_offset, 66);
        assert_eq!(
            unpack_extension(&zip, &UnpackLimits::default())
                .unwrap()
                .crx,
            None
        );
    }

    #[test]
    fn rejects_bad_crx() {
        let zip = build(&[manifest_entry()], b"");
        assert!(strip_crx(&zip).is_err());
        assert!(strip_crx(b"Cr24").is_err());
        assert!(strip_crx(b"Cr24\x03\x00\x00\x00").is_err());
        let mut v4 = crx3(&[], &zip);
        v4[4] = 4;
        assert!(strip_crx(&v4).unwrap_err().0.contains("version 4"));
        let mut huge = b"Cr24".to_vec();
        huge.extend_from_slice(&3u32.to_le_bytes());
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        huge.extend_from_slice(&zip);
        assert!(strip_crx(&huge).unwrap_err().0.contains("implausibly"));
        let mut past = b"Cr24".to_vec();
        past.extend_from_slice(&3u32.to_le_bytes());
        past.extend_from_slice(&100u32.to_le_bytes());
        past.extend_from_slice(&[0; 50]);
        assert!(strip_crx(&past).unwrap_err().0.contains("past the end"));
        assert!(strip_crx(&crx3(&[], &[])).is_err());
    }

    // ---- locales through Unpacked ----------------------------------------------------------------------------

    #[test]
    fn unpacked_serves_locales_to_the_manifest_parser() {
        let manifest =
            br#"{"manifest_version":3,"name":"__MSG_n__","version":"1","default_locale":"en"}"#;
        let zip = build(
            &[
                stored("manifest.json", manifest),
                stored(
                    "_locales/en/messages.json",
                    br#"{"n":{"message":"English name"}}"#,
                ),
                stored(
                    "_locales/de/messages.json",
                    br#"{"n":{"message":"Deutscher Name"}}"#,
                ),
                stored("_locales/readme.txt", b"ignored"),
            ],
            b"",
        );
        let u = unpack_extension(&zip, &UnpackLimits::default()).unwrap();
        assert_eq!(u.locales(), ["de", "en"]);
        assert_eq!(u.parse_manifest("de").unwrap().name, "Deutscher Name");
        assert_eq!(u.parse_manifest("fr").unwrap().name, "English name");
    }

    // ---- Extraction ---------------------------------------------------------------------------------------------

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let dir =
                std::env::temp_dir().join(format!("gust-ext-zip-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn extracts_into_a_fresh_directory_only() {
        let tmp = TempDir::new("extract");
        let sentinel = tmp.0.join("sentinel.txt");
        fs::write(&sentinel, b"keep").unwrap();
        let u = unpack_extension(&unhex(REAL_ZIP), &UnpackLimits::default()).unwrap();
        let dest = tmp.0.join("out");
        extract_to_dir(&u, &dest).unwrap();
        assert_eq!(fs::read(dest.join("b.txt")).unwrap(), b"plain");
        assert_eq!(
            fs::read(dest.join("dir/a.js")).unwrap(),
            unhex(DYNAMIC_PLAIN)
        );
        assert!(dest.join("manifest.json").is_file());
        assert_eq!(fs::read(&sentinel).unwrap(), b"keep");
        // A populated destination is refused, and nothing is overwritten.
        assert!(extract_to_dir(&u, &dest)
            .unwrap_err()
            .0
            .contains("not empty"));
        // An existing empty directory is fine.
        let empty = tmp.0.join("empty");
        fs::create_dir(&empty).unwrap();
        extract_to_dir(&u, &empty).unwrap();
        // A file at the destination is refused.
        assert!(extract_to_dir(&u, &sentinel)
            .unwrap_err()
            .0
            .contains("not a directory"));
    }

    #[test]
    fn extraction_refuses_unsafe_paths_even_if_unpacked_is_hand_built() {
        let tmp = TempDir::new("unsafe");
        let mut u = Unpacked::default();
        u.files.insert("../escape.txt".into(), b"x".to_vec());
        assert!(extract_to_dir(&u, &tmp.0.join("a"))
            .unwrap_err()
            .0
            .contains("unsafe"));
        assert!(!tmp.0.join("escape.txt").exists());
        let mut u = Unpacked::default();
        u.files.insert("/abs.txt".into(), b"x".to_vec());
        assert!(extract_to_dir(&u, &tmp.0.join("b")).is_err());
        let mut u = Unpacked::default();
        u.dirs.insert("a/../../x".into());
        assert!(extract_to_dir(&u, &tmp.0.join("c")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn extraction_does_not_write_through_existing_symlinks() {
        let tmp = TempDir::new("symlink");
        let dest = tmp.0.join("dest");
        fs::create_dir(&dest).unwrap();
        let outside = tmp.0.join("outside.txt");
        fs::write(&outside, b"original").unwrap();
        // The destination is "empty" only if the link is absent; plant one and expect a refusal.
        std::os::unix::fs::symlink(&outside, dest.join("a.txt")).unwrap();
        let mut u = Unpacked::default();
        u.files.insert("a.txt".into(), b"overwritten".to_vec());
        assert!(extract_to_dir(&u, &dest).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"original");
        // A symlinked destination directory is refused as "not a directory".
        let link = tmp.0.join("link");
        std::os::unix::fs::symlink(&dest, &link).unwrap();
        assert!(extract_to_dir(&u, &link).is_err());
    }
}
