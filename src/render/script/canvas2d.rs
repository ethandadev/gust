use crate::js::Value;

pub(super) const CONTEXT: u64 = 1 << 39;
pub(super) const FILL_RECT: u64 = 59;
pub(super) const CLEAR_RECT: u64 = 60;

pub(super) struct Canvas2d {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    fill: [u8; 4],
}

impl Canvas2d {
    pub(super) fn new(width: u32, height: u32) -> Self {
        let length = (width as usize)
            .checked_mul(height as usize)
            .filter(|&count| count <= super::super::MAX_FRAME_PIXELS)
            .unwrap_or(0);
        Self {
            width,
            height,
            pixels: vec![0; length * 4],
            fill: [0, 0, 0, 255],
        }
    }

    pub(super) fn pixels(&self) -> Option<(u32, u32, Vec<u8>)> {
        (!self.pixels.is_empty()).then(|| (self.width, self.height, self.pixels.clone()))
    }

    pub(super) fn fill_style(&self) -> Value {
        let [r, g, b, a] = self.fill;
        Value::String(if a == 255 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            format!("rgba({r}, {g}, {b}, {})", f64::from(a) / 255.0)
        })
    }

    pub(super) fn set_fill_style(&mut self, value: Value) {
        if let Value::String(color) = value {
            if let Some(color) = super::super::css::color(&color.trim().to_ascii_lowercase()) {
                self.fill = color.to_be_bytes();
            }
        }
    }

    pub(super) fn rect(&mut self, args: &[Value], clear: bool) {
        if self.pixels.is_empty() {
            return;
        }
        let number = |index| match args.get(index) {
            Some(Value::Number(n)) => *n,
            Some(Value::Null | Value::Bool(false)) => 0.0,
            Some(Value::Bool(true)) => 1.0,
            Some(Value::String(s)) if s.trim().is_empty() => 0.0,
            Some(Value::String(s)) => s.trim().parse().unwrap_or(f64::NAN),
            _ => f64::NAN,
        };
        let [x, y, w, h] = [number(0), number(1), number(2), number(3)];
        if [x, y, w, h].iter().any(|n| !n.is_finite()) {
            return;
        }
        let left = x.min(x + w).clamp(0.0, f64::from(self.width));
        let right = x.max(x + w).clamp(0.0, f64::from(self.width));
        let top = y.min(y + h).clamp(0.0, f64::from(self.height));
        let bottom = y.max(y + h).clamp(0.0, f64::from(self.height));
        if left >= right || top >= bottom {
            return;
        }
        for row in top.floor() as usize..bottom.ceil() as usize {
            let vertical = bottom.min(row as f64 + 1.0) - top.max(row as f64);
            for column in left.floor() as usize..right.ceil() as usize {
                let horizontal = right.min(column as f64 + 1.0) - left.max(column as f64);
                let coverage = vertical * horizontal;
                let index = (row * self.width as usize + column) * 4;
                let pixel = &mut self.pixels[index..index + 4];
                if clear {
                    pixel[3] = (f64::from(pixel[3]) * (1.0 - coverage)).round() as u8;
                    if pixel[3] == 0 {
                        pixel.fill(0);
                    }
                } else if self.fill[3] != 0 {
                    let alpha = f64::from(self.fill[3]) * coverage / 255.0;
                    let previous = f64::from(pixel[3]) * (1.0 - alpha) / 255.0;
                    let total = alpha + previous;
                    for (destination, source) in pixel[..3].iter_mut().zip(self.fill) {
                        *destination = ((f64::from(source) * alpha
                            + f64::from(*destination) * previous)
                            / total)
                            .round() as u8;
                    }
                    pixel[3] = (total * 255.0).round() as u8;
                }
            }
        }
    }
}
