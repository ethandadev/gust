//! A small, offscreen WebGL color-buffer foundation backed by Metal.
//! The surface exposes RGBA8 pixels; higher-level WebGL state and commands live elsewhere.
use std::ffi::c_void;
use std::ptr::NonNull;

extern "C" {
    fn gust_webgl_create(width: u32, height: u32) -> *mut c_void;
    fn gust_webgl_destroy(surface: *mut c_void);
    fn gust_webgl_clear(surface: *mut c_void, red: f64, green: f64, blue: f64, alpha: f64) -> i32;
    fn gust_webgl_read_rgba(surface: *mut c_void, bytes: *mut u8, length: usize) -> i32;
    fn gust_webgl_draw_triangles(
        surface: *mut c_void,
        positions: *const f32,
        count: usize,
        color: *const f32,
    ) -> i32;
}

/// Owns a non-multisampled, RGBA8 drawing buffer. Operations are synchronous.
pub struct WebGlSurface {
    handle: NonNull<c_void>,
    width: u32,
    height: u32,
    clear_color: [f64; 4],
}

impl WebGlSurface {
    pub fn new(width: u32, height: u32) -> Result<Self, &'static str> {
        let handle = NonNull::new(unsafe { gust_webgl_create(width, height) })
            .ok_or("unable to create Metal drawing buffer")?;
        let mut surface = Self {
            handle,
            width,
            height,
            clear_color: [0.0; 4],
        };
        // WebGL drawing buffers start transparent black, never uninitialized GPU data.
        surface.clear()?;
        Ok(surface)
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn clear_color(&mut self, red: f64, green: f64, blue: f64, alpha: f64) {
        self.clear_color =
            [red, green, blue, alpha].map(|x| if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) });
    }

    pub fn clear(&mut self) -> Result<(), &'static str> {
        let [r, g, b, a] = self.clear_color;
        if unsafe { gust_webgl_clear(self.handle.as_ptr(), r, g, b, a) } == 0 {
            Err("Metal clear failed")
        } else {
            Ok(())
        }
    }

    /// Draw independent triangles using clip-space homogeneous positions and a
    /// constant fragment color. This is a fixed pipeline, not a GLSL compiler.
    pub fn draw_triangles(
        &mut self,
        positions: &[[f32; 4]],
        color: &[f32; 4],
    ) -> Result<(), &'static str> {
        if positions.is_empty()
            || !positions.len().is_multiple_of(3)
            || positions
                .iter()
                .flatten()
                .chain(color.iter())
                .any(|v| !v.is_finite())
        {
            return Err("invalid triangle data");
        }
        if unsafe {
            gust_webgl_draw_triangles(
                self.handle.as_ptr(),
                positions.as_ptr().cast(),
                positions.len(),
                color.as_ptr(),
            )
        } == 0
        {
            Err("Metal draw failed")
        } else {
            Ok(())
        }
    }

    /// Returns tightly packed RGBA8 pixels, with the first row at the bottom.
    pub fn read_rgba(&self) -> Result<Vec<u8>, &'static str> {
        let row = self.width as usize * 4;
        let mut pixels = vec![0; row * self.height as usize];
        if unsafe { gust_webgl_read_rgba(self.handle.as_ptr(), pixels.as_mut_ptr(), pixels.len()) }
            == 0
        {
            return Err("Metal readback failed");
        }
        // Metal's texture origin is top-left; WebGL's framebuffer origin is bottom-left.
        for y in 0..self.height as usize / 2 {
            let opposite = self.height as usize - 1 - y;
            let (before, after) = pixels.split_at_mut(opposite * row);
            before[y * row..(y + 1) * row].swap_with_slice(&mut after[..row]);
        }
        Ok(pixels)
    }
}

impl Drop for WebGlSurface {
    fn drop(&mut self) {
        unsafe { gust_webgl_destroy(self.handle.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_size() {
        assert!(WebGlSurface::new(0, 1).is_err());
        assert!(WebGlSurface::new(16385, 1).is_err());
        assert!(WebGlSurface::new(16384, 16384).is_err());
    }

    #[test]
    fn clears_and_reads_rgba() {
        let mut surface = WebGlSurface::new(2, 3).expect("Metal device required");
        assert_eq!(surface.read_rgba().unwrap(), vec![0; 24]);
        surface.clear_color(1.0, 0.0, 0.5, 1.0);
        surface.clear().unwrap();
        for pixel in surface.read_rgba().unwrap().chunks_exact(4) {
            assert_eq!(pixel[0], 255);
            assert_eq!(pixel[1], 0);
            assert!((127..=128).contains(&pixel[2]));
            assert_eq!(pixel[3], 255);
        }
        surface.clear_color(-1.0, 2.0, f64::NAN, 0.0);
        surface.clear().unwrap();
        assert_eq!(&surface.read_rgba().unwrap()[..4], &[0, 255, 0, 0]);
    }

    #[test]
    fn draws_negative_webgl_clip_depth() {
        let mut surface = WebGlSurface::new(2, 2).expect("Metal device required");
        surface
            .draw_triangles(
                &[
                    [-1., -1., -0.5, 1.],
                    [1., -1., -0.5, 1.],
                    [-1., 1., -0.5, 1.],
                ],
                &[1., 0., 0., 1.],
            )
            .unwrap();
        assert_eq!(&surface.read_rgba().unwrap()[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn draws_triangle_and_rejects_bad_input() {
        let mut surface = WebGlSurface::new(8, 8).expect("Metal device required");
        assert!(surface.draw_triangles(&[], &[1.0; 4]).is_err());
        assert!(surface.draw_triangles(&[[0.0; 4]], &[1.0; 4]).is_err());
        assert!(surface
            .draw_triangles(&[[f32::NAN; 4]; 3], &[1.0; 4])
            .is_err());
        surface
            .draw_triangles(
                &[
                    [-1.0, -1.0, 0.0, 1.0],
                    [1.0, -1.0, 0.0, 1.0],
                    [-1.0, 1.0, 0.0, 1.0],
                ],
                &[1.0, 0.0, 0.0, 1.0],
            )
            .unwrap();
        let pixels = surface.read_rgba().unwrap();
        assert_eq!(&pixels[..4], &[255, 0, 0, 255]);
        assert_eq!(&pixels[(7 * 8 + 7) * 4..][..4], &[0, 0, 0, 0]);
    }
}
