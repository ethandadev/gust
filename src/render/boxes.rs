//! Box decoration: borders, radii, shadows, gradients, clips and opacity.

use std::ffi::c_void;

use super::css::{BorderStyle, Length, Style};
use super::values::{Gradient, Shadow, MAX_STOPS};
use super::Layout;

#[repr(C)]
struct NativeBox {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    radii: [f64; 4],
    background: u32,
    reserved: u32,
    widths: [f64; 4],
    colors: [u32; 4],
    styles: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NativeShadow {
    dx: f64,
    dy: f64,
    blur: f64,
    spread: f64,
    color: u32,
    inset: u32,
}

#[repr(C)]
struct NativeGradient {
    angle: f64,
    corner_x: i32,
    corner_y: i32,
    count: u32,
    positions: [f32; MAX_STOPS],
    colors: [u32; MAX_STOPS],
}

unsafe extern "C" {
    fn gust_canvas_box(
        canvas: *mut c_void,
        shape: *const NativeBox,
        shadows: *const NativeShadow,
        shadow_count: usize,
        gradient: *const NativeGradient,
    );
    fn gust_canvas_clip_push(
        canvas: *mut c_void,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        radii: *const f64,
    );
    fn gust_canvas_clip_pop(canvas: *mut c_void);
    fn gust_canvas_opacity_push(canvas: *mut c_void, alpha: f64);
    fn gust_canvas_opacity_pop(canvas: *mut c_void);
}

/// Everything painted for one CSS box: shadows, background, gradient and borders.
pub(super) struct Decor {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub radius_source: [Length; 4],
    pub radii: [f64; 4],
    pub background: u32,
    pub gradient: Option<Gradient>,
    pub widths: [f64; 4],
    pub colors: [u32; 4],
    pub styles: [BorderStyle; 4],
    pub shadows: [Option<Shadow>; 2],
    pub font_size: f64,
    pub text_color: u32,
    pub viewport: (f64, f64),
}

impl Decor {
    pub fn new(style: &Style, x: f64, y: f64, width: f64, viewport: (f64, f64)) -> Self {
        let color = style.text.color;
        Self {
            x,
            y,
            width,
            height: 0.0,
            radius_source: style.radius,
            radii: [0.0; 4],
            background: style.background.filter(|c| c & 255 != 0).unwrap_or(0),
            gradient: style.gradient,
            widths: style.border_widths(),
            colors: style.border.map(|b| b.color.unwrap_or(color)),
            styles: style.border.map(|b| b.style),
            shadows: style.shadow,
            font_size: style.text.size,
            text_color: color,
            viewport,
        }
    }

    /// Does the box paint anything at all?
    pub fn visible(&self) -> bool {
        self.background != 0
            || self.gradient.is_some()
            || self.widths.iter().any(|w| *w > 0.0)
            || self.shadows.iter().any(Option::is_some)
    }

    /// Sets the final height and resolves percentage radii.
    pub fn set_height(&mut self, height: f64) {
        let viewport = self.viewport;
        self.height = height.max(0.0);
        let mut radii = self.radius_source.map(|r| {
            r.resolve(self.width, self.font_size, viewport)
                .unwrap_or(0.0)
                .max(0.0)
        });
        // Radii that overlap are scaled down proportionally.
        let w = self.width;
        let h = self.height;
        let mut factor: f64 = 1.0;
        for (sum, limit) in [
            (radii[0] + radii[1], w),
            (radii[3] + radii[2], w),
            (radii[0] + radii[3], h),
            (radii[1] + radii[2], h),
        ] {
            if sum > limit && sum > 0.0 {
                factor = factor.min(limit / sum);
            }
        }
        if factor < 1.0 {
            for r in &mut radii {
                *r *= factor;
            }
        }
        self.radii = radii;
    }

    pub fn paint(&self, canvas: *mut c_void, scroll_y: f64) {
        if !self.visible() || self.width <= 0.0 || self.height <= 0.0 {
            return;
        }
        let shape = NativeBox {
            x: self.x,
            y: self.y - scroll_y,
            w: self.width,
            h: self.height,
            radii: self.radii,
            background: self.background,
            reserved: 0,
            widths: self.widths,
            colors: self.colors,
            styles: self.styles.map(|style| match style {
                BorderStyle::None => 0,
                BorderStyle::Solid => 1,
                BorderStyle::Dashed => 2,
                BorderStyle::Dotted => 3,
                BorderStyle::Double => 4,
                BorderStyle::Inset => 5,
            }),
        };
        let mut shadows = Vec::with_capacity(2);
        for shadow in self.shadows.iter().flatten() {
            shadows.push(NativeShadow {
                dx: shadow.x,
                dy: shadow.y,
                blur: shadow.blur,
                spread: shadow.spread,
                color: shadow.color.unwrap_or(self.text_color),
                inset: u32::from(shadow.inset),
            });
        }
        let gradient = self.gradient.map(|g| {
            let mut native = NativeGradient {
                angle: g.angle,
                corner_x: g.corner.map_or(0, |c| i32::from(c.0)),
                corner_y: g.corner.map_or(0, |c| i32::from(c.1)),
                count: g.count as u32,
                positions: [0.0; MAX_STOPS],
                colors: [0; MAX_STOPS],
            };
            for (index, (position, color)) in g.stops.iter().take(g.count).enumerate() {
                native.positions[index] = *position;
                native.colors[index] = *color;
            }
            native
        });
        unsafe {
            gust_canvas_box(
                canvas,
                &shape,
                shadows.as_ptr(),
                shadows.len(),
                gradient
                    .as_ref()
                    .map_or(std::ptr::null(), std::ptr::from_ref),
            )
        };
    }
}

pub(super) fn clip_push(canvas: *mut c_void, rect: (f64, f64, f64, f64), radii: &[f64; 4]) {
    unsafe { gust_canvas_clip_push(canvas, rect.0, rect.1, rect.2, rect.3, radii.as_ptr()) };
}

pub(super) fn clip_pop(canvas: *mut c_void) {
    unsafe { gust_canvas_clip_pop(canvas) };
}

pub(super) fn opacity_push(canvas: *mut c_void, alpha: f64) {
    unsafe { gust_canvas_opacity_push(canvas, alpha) };
}

pub(super) fn opacity_pop(canvas: *mut c_void) {
    unsafe { gust_canvas_opacity_pop(canvas) };
}

/// Padding plus border widths on each side (top, right, bottom, left).
pub(super) struct Insets {
    /// Padding and border together: the distance from the border edge to the content.
    pub total: [f64; 4],
    pub border: [f64; 4],
}

impl Layout<'_> {
    pub(super) fn insets(&self, index: usize, basis: f64) -> Insets {
        let style = self.styles[index];
        let total = self.insets_of(&style, basis);
        Insets {
            total,
            border: style.border_widths(),
        }
    }

    /// Padding plus border on each side for a style.
    pub(super) fn insets_of(&self, style: &Style, basis: f64) -> [f64; 4] {
        let style = *style;
        let border = style.border_widths();
        let padding = style
            .padding
            .map(|v| self.length(v, basis, style).unwrap_or(0.0).max(0.0));
        [
            padding[0] + border[0],
            padding[1] + border[1],
            padding[2] + border[2],
            padding[3] + border[3],
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::super::{render, Frame};

    // Frame pixels are BGRA.
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [0, 0, 255, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];

    fn pixel(frame: &Frame, width: usize, x: usize, y: usize) -> [u8; 4] {
        let offset = (y * width + x) * 4;
        frame.pixels[offset..offset + 4].try_into().unwrap()
    }

    fn page(body: &str) -> Frame {
        let html = format!("<body style='margin:0'>{body}");
        render(html.as_bytes(), 120, 120, 1.0).unwrap()
    }

    #[test]
    fn borders_take_space_and_paint_around_the_padding_box() {
        let frame = page(
            "<div style='width:40px;height:20px;padding:5px;border:4px solid red;background:blue'></div>",
        );
        // Outer box is 58 wide and 38 tall.
        assert_eq!(pixel(&frame, 120, 1, 1), RED);
        assert_eq!(pixel(&frame, 120, 56, 36), RED);
        assert_eq!(pixel(&frame, 120, 20, 20), BLUE);
        assert_eq!(pixel(&frame, 120, 59, 20), WHITE);
        assert_eq!(pixel(&frame, 120, 20, 39), WHITE);
    }

    #[test]
    fn border_box_sizing_includes_padding_and_border_in_the_declared_size() {
        let frame = page(
            "<div style='box-sizing:border-box;width:50px;height:30px;padding:5px;border:5px solid red'></div>",
        );
        assert_eq!(pixel(&frame, 120, 48, 28), RED);
        assert_eq!(pixel(&frame, 120, 51, 15), WHITE);
        assert_eq!(pixel(&frame, 120, 25, 31), WHITE);
    }

    #[test]
    fn border_radius_cuts_the_corners_of_the_background() {
        let frame =
            page("<div style='width:40px;height:40px;border-radius:20px;background:red'></div>");
        assert_eq!(pixel(&frame, 120, 20, 20), RED);
        assert_eq!(pixel(&frame, 120, 1, 1), WHITE);
        assert_eq!(pixel(&frame, 120, 38, 38), WHITE);
        assert_eq!(pixel(&frame, 120, 20, 1), RED);
    }

    #[test]
    fn linear_gradients_blend_between_stops() {
        let frame = page(
            "<div style='width:100px;height:10px;background:linear-gradient(to right, red, blue)'></div>",
        );
        let left = pixel(&frame, 120, 2, 5);
        let right = pixel(&frame, 120, 97, 5);
        assert!(left[2] > 230 && left[0] < 25, "{left:?}");
        assert!(right[0] > 230 && right[2] < 25, "{right:?}");
    }

    #[test]
    fn overflow_hidden_clips_descendants_to_the_padding_box() {
        let frame = page(
            "<div style='width:30px;height:30px;overflow:hidden'><div style='width:80px;height:80px;background:red'></div></div>",
        );
        assert_eq!(pixel(&frame, 120, 10, 10), RED);
        assert_eq!(pixel(&frame, 120, 50, 10), WHITE);
        assert_eq!(pixel(&frame, 120, 10, 50), WHITE);
    }

    #[test]
    fn opacity_blends_the_whole_box_with_the_page() {
        let frame = page("<div style='width:20px;height:20px;background:red;opacity:.5'></div>");
        let mixed = pixel(&frame, 120, 10, 10);
        assert!((120..=135).contains(&mixed[0]), "{mixed:?}");
        assert!(mixed[2] > 250);
    }

    #[test]
    fn box_shadow_paints_outside_the_box_but_not_under_it() {
        let frame = page(
            "<div style='margin:20px;width:20px;height:20px;background:white;box-shadow:10px 10px 0 blue'></div>",
        );
        assert_eq!(pixel(&frame, 120, 45, 45), BLUE);
        assert_eq!(pixel(&frame, 120, 30, 30), WHITE);
        assert_eq!(pixel(&frame, 120, 15, 15), WHITE);
    }

    #[test]
    fn overlapping_radii_scale_down_and_never_panic() {
        let frame =
            page("<div style='width:10px;height:10px;border-radius:500px;background:red'></div>");
        assert_eq!(pixel(&frame, 120, 5, 5), RED);
        let frame = page(
            "<div style='width:0;height:0;border:0 solid red;border-radius:-5px 9999px'></div>",
        );
        assert_eq!(pixel(&frame, 120, 5, 5), WHITE);
    }
}
