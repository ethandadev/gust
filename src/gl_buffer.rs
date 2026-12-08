//! Bounded WebGL array-buffer and vertex-attribute state.
use std::collections::HashMap;

pub const ARRAY_BUFFER: u32 = 0x8892;
pub const FLOAT: u32 = 0x1406;
pub const TRIANGLES: u32 = 0x0004;
pub const STATIC_DRAW: u32 = 0x88e4;
pub const DYNAMIC_DRAW: u32 = 0x88e8;
pub const STREAM_DRAW: u32 = 0x88e0;
const MAX_BUFFERS: usize = 1024;
const MAX_BUFFER_BYTES: usize = 16 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
const MAX_VERTICES: usize = 1_000_000;
const MAX_ATTRIBUTES: usize = 8;

#[derive(Clone, Copy, Default)]
struct Attribute {
    enabled: bool,
    buffer: Option<u32>,
    size: usize,
    stride: usize,
    offset: usize,
}

#[derive(Default)]
pub struct BufferState {
    buffers: HashMap<u32, Vec<u8>>,
    next_id: u32,
    bound: Option<u32>,
    attributes: [Attribute; MAX_ATTRIBUTES],
}

impl BufferState {
    pub fn create_buffer(&mut self) -> Option<u32> {
        if self.buffers.len() >= MAX_BUFFERS {
            return None;
        }
        self.next_id = self.next_id.checked_add(1)?;
        self.buffers.insert(self.next_id, Vec::new());
        Some(self.next_id)
    }
    pub fn bind_buffer(&mut self, target: u32, buffer: Option<u32>) -> bool {
        if target != ARRAY_BUFFER || buffer.is_some_and(|id| !self.buffers.contains_key(&id)) {
            return false;
        }
        self.bound = buffer;
        true
    }
    /// Replace the currently bound buffer. The caller supplies already copied bytes.
    pub fn buffer_data(&mut self, target: u32, bytes: &[u8], usage: u32) -> bool {
        if target != ARRAY_BUFFER
            || !matches!(usage, STATIC_DRAW | DYNAMIC_DRAW | STREAM_DRAW)
            || bytes.len() > MAX_BUFFER_BYTES
        {
            return false;
        }
        let Some(id) = self.bound else {
            return false;
        };
        let total: usize = self
            .buffers
            .iter()
            .filter(|(key, _)| **key != id)
            .map(|(_, v)| v.len())
            .sum();
        if total
            .checked_add(bytes.len())
            .is_none_or(|n| n > MAX_TOTAL_BYTES)
        {
            return false;
        }
        self.buffers.insert(id, bytes.to_vec());
        true
    }
    /// Capture the current ARRAY_BUFFER binding in the attribute descriptor.
    pub fn vertex_attrib_pointer(
        &mut self,
        index: u32,
        size: i32,
        kind: u32,
        _normalized: bool,
        stride: i32,
        offset: usize,
    ) -> bool {
        let Some(attribute) = self.attributes.get_mut(index as usize) else {
            return false;
        };
        let Some(buffer) = self.bound else {
            return false;
        };
        if !(1..=4).contains(&size)
            || kind != FLOAT
            || !(0..=255).contains(&stride)
            || stride % 4 != 0
            || !offset.is_multiple_of(4)
        {
            return false;
        }
        *attribute = Attribute {
            enabled: attribute.enabled,
            buffer: Some(buffer),
            size: size as usize,
            stride: stride as usize,
            offset,
        };
        true
    }
    pub fn enable_vertex_attrib_array(&mut self, index: u32, enabled: bool) -> bool {
        let Some(attribute) = self.attributes.get_mut(index as usize) else {
            return false;
        };
        attribute.enabled = enabled;
        true
    }
    /// Prepare complete triangles for the fixed pipeline. Incomplete trailing vertices
    /// are ignored, as in WebGL. An empty result is a valid no-op.
    pub fn draw_arrays(
        &self,
        mode: u32,
        first: i32,
        count: i32,
        index: u32,
    ) -> Result<Vec<[f32; 4]>, &'static str> {
        if mode != TRIANGLES || first < 0 || count < 0 {
            return Err("invalid draw parameters");
        }
        let count = count as usize;
        if count > MAX_VERTICES {
            return Err("too many vertices");
        }
        let attribute = self
            .attributes
            .get(index as usize)
            .ok_or("invalid attribute")?;
        if !attribute.enabled {
            // The initial generic vertex attribute value is (0, 0, 0, 1).
            // Disabled arrays use that value for every vertex, without reading
            // or validating the attribute's captured buffer.
            return Ok(vec![[0.0, 0.0, 0.0, 1.0]; count - count % 3]);
        }
        let buffer = self
            .buffers
            .get(&attribute.buffer.ok_or("attribute has no buffer")?)
            .ok_or("invalid buffer")?;
        let width = attribute.size * 4;
        let stride = if attribute.stride == 0 {
            width
        } else {
            attribute.stride
        };
        // Validate all requested vertices, even an incomplete final primitive.
        if count != 0 {
            let last = (first as usize)
                .checked_add(count - 1)
                .and_then(|n| n.checked_mul(stride))
                .and_then(|n| n.checked_add(attribute.offset))
                .and_then(|n| n.checked_add(width))
                .ok_or("vertex range overflow")?;
            if last > buffer.len() {
                return Err("vertex range exceeds buffer");
            }
        }
        let mut result = Vec::with_capacity(count - count % 3);
        for vertex in 0..count - count % 3 {
            let base = attribute.offset + (first as usize + vertex) * stride;
            let mut position = [0.0, 0.0, 0.0, 1.0];
            for (component, out) in position.iter_mut().enumerate().take(attribute.size) {
                let start = base + component * 4;
                *out = f32::from_ne_bytes(buffer[start..start + 4].try_into().unwrap());
                if !out.is_finite() {
                    return Err("non-finite vertex");
                }
            }
            result.push(position);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bytes(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_ne_bytes()).collect()
    }
    #[test]
    fn captures_binding_and_reads_strided_positions() {
        let mut s = BufferState::default();
        let a = s.create_buffer().unwrap();
        let b = s.create_buffer().unwrap();
        assert!(s.bind_buffer(ARRAY_BUFFER, Some(a)));
        assert!(s.buffer_data(
            ARRAY_BUFFER,
            &bytes(&[9., 1., 2., 9., 3., 4., 9., 5., 6.]),
            STATIC_DRAW
        ));
        assert!(s.vertex_attrib_pointer(0, 2, FLOAT, false, 12, 4));
        assert!(s.enable_vertex_attrib_array(0, true));
        assert!(s.bind_buffer(ARRAY_BUFFER, Some(b)));
        assert_eq!(
            s.draw_arrays(TRIANGLES, 0, 3, 0).unwrap(),
            vec![[1., 2., 0., 1.], [3., 4., 0., 1.], [5., 6., 0., 1.]]
        );
        assert!(s.draw_arrays(TRIANGLES, 1, 3, 0).is_err());
        assert!(s.draw_arrays(TRIANGLES, -1, 3, 0).is_err());
        assert!(s.draw_arrays(TRIANGLES, 0, 1_000_001, 0).is_err());
    }
    #[test]
    fn rejects_invalid_state_without_mutating_it() {
        let mut s = BufferState::default();
        assert!(!s.bind_buffer(ARRAY_BUFFER, Some(1)));
        assert!(!s.vertex_attrib_pointer(0, 2, FLOAT, false, 0, 0));
        let id = s.create_buffer().unwrap();
        assert!(s.bind_buffer(ARRAY_BUFFER, Some(id)));
        assert!(s.buffer_data(ARRAY_BUFFER, &bytes(&[0.; 6]), STATIC_DRAW));
        assert!(s.vertex_attrib_pointer(0, 2, FLOAT, false, 0, 0));
        assert!(s.vertex_attrib_pointer(0, 2, FLOAT, true, 0, 0));
        assert!(!s.vertex_attrib_pointer(0, 2, FLOAT, false, 3, 0));
        assert!(!s.buffer_data(ARRAY_BUFFER, &[], 0));
        assert_eq!(
            s.draw_arrays(TRIANGLES, 0, 3, 0).unwrap(),
            vec![[0., 0., 0., 1.]; 3]
        );
        assert!(s.enable_vertex_attrib_array(0, true));
        assert_eq!(s.draw_arrays(TRIANGLES, 0, 3, 0).unwrap().len(), 3);
        assert!(s.draw_arrays(TRIANGLES, 0, 4, 0).is_err());
        assert!(s.draw_arrays(TRIANGLES, 0, 0, 0).unwrap().is_empty());
        assert!(!s.enable_vertex_attrib_array(8, true));
    }
    #[test]
    fn disabled_attribute_uses_default_without_a_buffer() {
        let mut s = BufferState::default();
        assert_eq!(
            s.draw_arrays(TRIANGLES, 20, 4, 0).unwrap(),
            vec![[0., 0., 0., 1.]; 3]
        );
        assert!(s.enable_vertex_attrib_array(0, true));
        assert!(s.draw_arrays(TRIANGLES, 0, 3, 0).is_err());
        assert!(s.enable_vertex_attrib_array(0, false));
        assert!(s.draw_arrays(TRIANGLES, 0, 0, 0).unwrap().is_empty());
        assert!(s.draw_arrays(TRIANGLES, 0, 3, 8).is_err());
    }
}
