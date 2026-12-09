pub(crate) const MAX_SOURCE_BUFFER_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ReadyState {
    #[default]
    Open,
    Ended,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SourceBufferError {
    InvalidState,
    QuotaExceeded,
    InvalidBox,
    UnexpectedBox,
    IncompleteStream,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum SegmentState {
    #[default]
    FileType,
    Movie,
    FirstFragment,
    Fragment,
    FragmentData,
    NextFragment,
    FragmentIndex,
}

/// Collects one self-contained fragmented MP4 for a native asset. Tracks and
/// sample tables stay in their original boxes for the native decoder to validate.
#[derive(Debug, Default)]
pub(crate) struct SourceBuffer {
    bytes: Vec<u8>,
    parsed: usize,
    segment_state: SegmentState,
    ready_state: ReadyState,
}

impl SourceBuffer {
    pub(crate) fn ready_state(&self) -> ReadyState {
        self.ready_state
    }

    pub(crate) fn append(&mut self, bytes: &[u8]) -> Result<(), SourceBufferError> {
        self.append_with_limit(bytes, MAX_SOURCE_BUFFER_BYTES)
    }

    fn append_with_limit(&mut self, bytes: &[u8], limit: usize) -> Result<(), SourceBufferError> {
        if self.ready_state == ReadyState::Ended {
            return Err(SourceBufferError::InvalidState);
        }

        let original_len = self.bytes.len();
        if bytes.len() > limit.saturating_sub(original_len) {
            return Err(SourceBufferError::QuotaExceeded);
        }
        let len = original_len + bytes.len();
        if len > self.bytes.capacity() {
            let capacity = len.max(self.bytes.capacity().saturating_mul(2)).min(limit);
            self.bytes
                .try_reserve_exact(capacity - original_len)
                .map_err(|_| SourceBufferError::QuotaExceeded)?;
        }
        self.bytes.extend_from_slice(bytes);
        match self.parse_appended_boxes(limit) {
            Ok((parsed, state)) => {
                self.parsed = parsed;
                self.segment_state = state;
                Ok(())
            }
            Err(error) => {
                self.bytes.truncate(original_len);
                Err(error)
            }
        }
    }

    fn parse_appended_boxes(
        &self,
        limit: usize,
    ) -> Result<(usize, SegmentState), SourceBufferError> {
        let mut parsed = self.parsed;
        let mut state = self.segment_state;
        while let Some(header) = BoxHeader::read(&self.bytes[parsed..])? {
            if header.len > limit - parsed {
                return Err(SourceBufferError::QuotaExceeded);
            }
            let end = parsed + header.len;
            if end > self.bytes.len() {
                break;
            }
            state = state.accept(header.kind, &self.bytes[parsed + header.width..end])?;
            parsed = end;
        }
        Ok((parsed, state))
    }

    pub(crate) fn end_of_stream(&mut self) -> Result<(), SourceBufferError> {
        if self.ready_state == ReadyState::Ended {
            return Err(SourceBufferError::InvalidState);
        }
        if self.parsed != self.bytes.len()
            || !matches!(
                self.segment_state,
                SegmentState::FragmentData | SegmentState::FragmentIndex
            )
        {
            return Err(SourceBufferError::IncompleteStream);
        }
        self.ready_state = ReadyState::Ended;
        Ok(())
    }

    pub(crate) fn media_bytes(&self) -> Option<&[u8]> {
        (self.ready_state == ReadyState::Ended).then_some(self.bytes.as_slice())
    }
}

impl SegmentState {
    fn accept(self, kind: &[u8; 4], payload: &[u8]) -> Result<Self, SourceBufferError> {
        use SegmentState::*;

        match (self, kind) {
            (FileType, b"ftyp") => {
                validate_brands(payload)?;
                Ok(Movie)
            }
            (Movie, b"moov") => {
                require_children(payload, &[*b"mvhd", *b"trak", *b"mvex"])?;
                Ok(FirstFragment)
            }
            (FirstFragment | FragmentData, b"styp") => {
                validate_brands(payload)?;
                Ok(NextFragment)
            }
            (FirstFragment | FragmentData | NextFragment, b"moof") => {
                require_children(payload, &[*b"mfhd", *b"traf"])?;
                Ok(Fragment)
            }
            (Fragment | FragmentData, b"mdat") if !payload.is_empty() => Ok(FragmentData),
            (Fragment | FragmentData, b"mdat") => Err(SourceBufferError::InvalidBox),
            (FragmentData, b"mfra") => Ok(FragmentIndex),
            (
                FirstFragment | FragmentData | NextFragment,
                b"sidx" | b"ssix" | b"prft" | b"emsg",
            )
            | (_, b"free" | b"skip" | b"wide") => Ok(self),
            _ => Err(SourceBufferError::UnexpectedBox),
        }
    }
}

fn validate_brands(payload: &[u8]) -> Result<(), SourceBufferError> {
    if payload.len() < 8 || !payload.len().is_multiple_of(4) {
        return Err(SourceBufferError::InvalidBox);
    }
    Ok(())
}

fn require_children(mut payload: &[u8], required: &[[u8; 4]]) -> Result<(), SourceBufferError> {
    let mut found = 0;
    while !payload.is_empty() {
        let header = BoxHeader::read(payload)?.ok_or(SourceBufferError::InvalidBox)?;
        payload = payload
            .get(header.len..)
            .ok_or(SourceBufferError::InvalidBox)?;
        if let Some(index) = required.iter().position(|kind| kind == header.kind) {
            if header.len == header.width {
                return Err(SourceBufferError::InvalidBox);
            }
            found |= 1 << index;
        }
    }
    if found != (1 << required.len()) - 1 {
        return Err(SourceBufferError::InvalidBox);
    }
    Ok(())
}

struct BoxHeader<'a> {
    kind: &'a [u8; 4],
    len: usize,
    width: usize,
}

impl<'a> BoxHeader<'a> {
    fn read(bytes: &'a [u8]) -> Result<Option<Self>, SourceBufferError> {
        let [a, b, c, d, kind @ ..] = bytes else {
            return Ok(None);
        };
        let Some(kind) = kind.first_chunk() else {
            return Ok(None);
        };
        let (len, mut width) = match u32::from_be_bytes([*a, *b, *c, *d]) {
            // EOF-sized boxes have no explicit boundary for an incremental stream.
            0 => return Err(SourceBufferError::InvalidBox),
            1 => {
                let Some(size) = bytes.get(8..).and_then(<[u8]>::first_chunk) else {
                    return Ok(None);
                };
                (u64::from_be_bytes(*size), 16)
            }
            len => (u64::from(len), 8),
        };
        if kind == b"uuid" {
            width += 16;
        }
        if len < width as u64 {
            return Err(SourceBufferError::InvalidBox);
        }
        let len = usize::try_from(len).map_err(|_| SourceBufferError::QuotaExceeded)?;
        Ok(Some(Self { kind, len, width }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut bytes = ((8 + payload.len()) as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(kind);
        bytes.extend_from_slice(payload);
        bytes
    }

    fn initialization() -> Vec<u8> {
        [
            atom(b"ftyp", b"isom\0\0\0\0iso6"),
            atom(
                b"moov",
                &[
                    atom(b"mvhd", &[0; 4]),
                    atom(b"trak", &[0; 4]),
                    atom(b"mvex", &[0; 4]),
                ]
                .concat(),
            ),
        ]
        .concat()
    }

    fn fragment_header() -> Vec<u8> {
        atom(
            b"moof",
            &[atom(b"mfhd", &[0; 4]), atom(b"traf", &[0; 4])].concat(),
        )
    }

    #[test]
    fn incremental_appends_preserve_all_boxes_byte_for_byte() {
        let mut extended_data = b"\0\0\0\x01mdat".to_vec();
        extended_data.extend_from_slice(&18_u64.to_be_bytes());
        extended_data.extend_from_slice(&[1, 2]);
        let stream = [
            initialization(),
            atom(b"styp", b"msdh\0\0\0\0iso6"),
            fragment_header(),
            extended_data,
            atom(b"mdat", &[3, 4]),
            atom(b"styp", b"msdh\0\0\0\0iso6"),
            atom(b"sidx", &[5, 6]),
            fragment_header(),
            atom(b"mdat", &[7, 8]),
            atom(b"mfra", &atom(b"mfro", &[0; 8])),
        ]
        .concat();
        let mut buffer = SourceBuffer::default();
        for byte in &stream {
            buffer.append(&[*byte]).unwrap();
        }
        assert_eq!(buffer.ready_state(), ReadyState::Open);
        assert_eq!(buffer.media_bytes(), None);
        buffer.end_of_stream().unwrap();
        assert_eq!(buffer.ready_state(), ReadyState::Ended);
        assert_eq!(buffer.media_bytes(), Some(stream.as_slice()));
        assert_eq!(buffer.append(&[]), Err(SourceBufferError::InvalidState));
        assert_eq!(buffer.end_of_stream(), Err(SourceBufferError::InvalidState));
    }

    #[test]
    fn incomplete_stream_can_be_finished() {
        let mut buffer = SourceBuffer::default();
        assert_eq!(
            buffer.end_of_stream(),
            Err(SourceBufferError::IncompleteStream)
        );
        buffer.append(&initialization()).unwrap();
        assert_eq!(
            buffer.end_of_stream(),
            Err(SourceBufferError::IncompleteStream)
        );
        buffer.append(&fragment_header()).unwrap();
        assert_eq!(
            buffer.end_of_stream(),
            Err(SourceBufferError::IncompleteStream)
        );
        let mdat = atom(b"mdat", &[1, 2]);
        buffer.append(&mdat[..9]).unwrap();
        assert_eq!(
            buffer.end_of_stream(),
            Err(SourceBufferError::IncompleteStream)
        );
        buffer.append(&mdat[9..]).unwrap();
        buffer.end_of_stream().unwrap();
    }

    #[test]
    fn rejects_invalid_order_and_rolls_back_a_failed_append() {
        let mut buffer = SourceBuffer::default();
        assert_eq!(
            buffer.append(&fragment_header()),
            Err(SourceBufferError::UnexpectedBox)
        );
        let init = initialization();
        buffer.append(&init[..5]).unwrap();
        let invalid = [&init[5..], &atom(b"mdat", &[0])].concat();
        assert_eq!(
            buffer.append(&invalid),
            Err(SourceBufferError::UnexpectedBox)
        );
        buffer.append(&init[5..]).unwrap();
        buffer.append(&fragment_header()).unwrap();
        assert_eq!(
            buffer.append(&fragment_header()),
            Err(SourceBufferError::UnexpectedBox)
        );
        assert_eq!(
            buffer.append(&atom(b"mdat", &[])),
            Err(SourceBufferError::InvalidBox)
        );
        buffer.append(&atom(b"mdat", &[0])).unwrap();
        buffer.end_of_stream().unwrap();
    }

    #[test]
    fn rejects_non_fragmented_initialization_and_invalid_headers() {
        let mut buffer = SourceBuffer::default();
        assert_eq!(
            buffer.append(b"\0\0\0\0ftyp"),
            Err(SourceBufferError::InvalidBox)
        );
        assert_eq!(
            buffer.append(b"\0\0\0\x04ftyp"),
            Err(SourceBufferError::InvalidBox)
        );
        buffer.append(&atom(b"ftyp", b"isom\0\0\0\0")).unwrap();
        let flat_movie = atom(
            b"moov",
            &[atom(b"mvhd", &[0; 4]), atom(b"trak", &[0; 4])].concat(),
        );
        assert_eq!(
            buffer.append(&flat_movie),
            Err(SourceBufferError::InvalidBox)
        );
    }

    #[test]
    fn quota_counts_partial_boxes_and_rejects_oversized_box_headers_early() {
        let init = initialization();
        let moof = fragment_header();
        let data = atom(b"mdat", &[0; 5]);
        let limit = init.len() + moof.len() + data.len();
        let mut buffer = SourceBuffer::default();
        buffer.append_with_limit(&init, limit).unwrap();
        assert_eq!(
            buffer.append_with_limit(
                &((limit + 1) as u32)
                    .to_be_bytes()
                    .into_iter()
                    .chain(*b"moof")
                    .collect::<Vec<_>>(),
                limit
            ),
            Err(SourceBufferError::QuotaExceeded)
        );
        buffer.append_with_limit(&moof, limit).unwrap();
        buffer.append_with_limit(&data[..10], limit).unwrap();
        assert_eq!(
            buffer.append_with_limit(&[0; 4], limit),
            Err(SourceBufferError::QuotaExceeded)
        );
        buffer.append_with_limit(&data[10..], limit).unwrap();
        buffer.end_of_stream().unwrap();
        assert_eq!(buffer.media_bytes().unwrap().len(), limit);
    }
}
