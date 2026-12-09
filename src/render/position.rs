//! Positioned layout: `position: relative`, `absolute` and `fixed`, and the
//! `z-index` order of absolutely positioned boxes within one stacking level.

use super::css::{Position, Style};
use super::flex::{move_items, BoxArea, Fragment};
use super::{Layout, Paint};

/// An out-of-flow box waiting for its containing block to reach its final size.
pub(super) struct Pending {
    pub index: usize,
    /// Where the box would have been in normal flow.
    pub x: f64,
    pub y: f64,
    pub link: Option<usize>,
    pub fixed: bool,
}

/// A containing block: x, y, width and height of the padding box.
pub(super) type Block = (f64, f64, f64, f64);

pub(super) fn is_out_of_flow(style: &Style) -> bool {
    matches!(style.position, Position::Absolute | Position::Fixed)
}

impl Layout<'_> {
    /// Queues an absolutely positioned box on the nearest containing block.
    pub(super) fn defer_absolute(&mut self, index: usize, x: f64, y: f64, link: Option<usize>) {
        let fixed = self.styles[index].position == Position::Fixed;
        let pending = Pending {
            index,
            x,
            y,
            link,
            fixed,
        };
        let target = if fixed {
            0
        } else {
            self.frames.len().saturating_sub(1)
        };
        if let Some(frame) = self.frames.get_mut(target) {
            // Bound the work a hostile page can queue.
            if frame.len() < 4096 {
                frame.push(pending);
            }
        }
    }

    /// Offsets a `position: relative` box after it was laid out in flow.
    pub(super) fn shift_relative(
        &mut self,
        index: usize,
        available: f64,
        containing_height: Option<f64>,
        paint_start: usize,
        links_start: usize,
    ) {
        let style = self.styles[index];
        if style.position != Position::Relative {
            return;
        }
        let [top, right, bottom, left] = style.inset;
        let horizontal = self
            .length(left, available, style)
            .or_else(|| self.length(right, available, style).map(|r| -r))
            .unwrap_or(0.0);
        let vertical = self
            .definite(top, containing_height, style)
            .or_else(|| self.definite(bottom, containing_height, style).map(|b| -b))
            .unwrap_or(0.0);
        let (paint, links) = (
            &mut self.paint[paint_start..],
            &mut self.links[links_start..],
        );
        move_items(paint, links, horizontal, vertical);
    }

    /// Lays out the queued boxes of a containing block, then splices them into
    /// the display list in z-index order.
    pub(super) fn finish_frame(
        &mut self,
        pending: Vec<Pending>,
        block: Block,
        content_start: usize,
    ) -> Result<(), String> {
        let viewport = (0.0, 0.0, self.viewport.0, self.viewport.1);
        let mut layers: Vec<(i32, usize, bool, Fragment)> = Vec::new();
        for (order, item) in pending.iter().enumerate() {
            let fragment = self.layout_absolute(item, if item.fixed { viewport } else { block })?;
            let z = self.styles[item.index].z_index.unwrap_or(0);
            layers.push((z, order, item.fixed, fragment));
        }
        layers.sort_by_key(|(z, order, _, _)| (*z, *order));
        let mut below = Vec::new();
        for (z, _, fixed, mut fragment) in layers {
            if self.paint.len() + below.len() + fragment.paint.len() > super::MAX_PAINT_ITEMS {
                return Err("Document contains too many painted items".into());
            }
            if fixed {
                let start = self.links.len();
                self.paint.push(Paint::FixedStart);
                self.paint.append(&mut fragment.paint);
                self.paint.push(Paint::FixedEnd);
                self.links.append(&mut fragment.links);
                self.fixed_links.push((start, self.links.len()));
            } else if z < 0 {
                below.append(&mut fragment.paint);
                self.links.append(&mut fragment.links);
            } else {
                self.paint.append(&mut fragment.paint);
                self.links.append(&mut fragment.links);
            }
        }
        if !below.is_empty() {
            let at = content_start.min(self.paint.len());
            self.paint.splice(at..at, below);
        }
        Ok(())
    }

    fn layout_absolute(&mut self, pending: &Pending, block: Block) -> Result<Fragment, String> {
        let index = pending.index;
        let style = self.styles[index];
        let (bx, by, bw, bh) = block;
        let insets = self.insets(index, bw).total;
        let (pad_h, pad_v) = (insets[1] + insets[3], insets[0] + insets[2]);
        let [mt, mr, mb, ml] = style
            .margin
            .map(|v| self.length(v, bw, style).unwrap_or(0.0));
        let [top, right, bottom, left] = style.inset;
        let top = self.definite(top, Some(bh), style);
        let bottom = self.definite(bottom, Some(bh), style);
        let left = self.length(left, bw, style);
        let right = self.length(right, bw, style);
        let (extra_w, extra_h) = if style.border_box {
            (pad_h, pad_v)
        } else {
            (0.0, 0.0)
        };
        let spec_w = self
            .length(style.width, bw, style)
            .map(|w| (w - extra_w).max(0.0));
        let spec_h = self
            .definite(style.height, Some(bh), style)
            .map(|h| (h - extra_h).max(0.0));
        let stretched_w = match (left, right) {
            (Some(l), Some(r)) => Some((bw - l - r - ml - mr - pad_h).max(0.0)),
            _ => None,
        };
        let (media_w, media_h) =
            self.preferred_media_size(index, spec_w.or(stretched_w), spec_h, bw);
        let width = match media_w {
            Some(w) => w,
            None => {
                let room =
                    (bw - left.unwrap_or(0.0) - right.unwrap_or(0.0) - ml - mr - pad_h).max(0.0);
                self.intrinsic_width(index)?.min(room)
            }
        };
        let width = self
            .limits(style.min_width, style.max_width, Some(bw), style)
            .shrink(extra_w)
            .clamp(width);
        let height = media_h.or(match (top, bottom) {
            (Some(t), Some(b)) => Some((bh - t - b - mt - mb - pad_v).max(0.0)),
            _ => None,
        });
        let height_limits = self
            .limits(style.min_height, style.max_height, Some(bh), style)
            .shrink(extra_h);

        let paint_start = self.paint.len();
        let links_start = self.links.len();
        let end = self.box_contents(
            index,
            BoxArea {
                x: 0.0,
                y: 0.0,
                width,
                height,
                padding: insets,
                height_limits,
                collapse: false,
            },
            pending.link,
        )?;
        let outer_w = width + pad_h;
        let x = match (left, right) {
            (Some(l), _) => bx + l + ml,
            (None, Some(r)) => bx + bw - r - mr - outer_w,
            _ => pending.x + ml,
        };
        let y = match (top, bottom) {
            (Some(t), _) => by + t + mt,
            (None, Some(b)) => by + bh - b - mb - end,
            _ => pending.y + mt,
        };
        let mut fragment = Fragment {
            paint: self.paint.split_off(paint_start),
            links: self.links.split_off(links_start),
        };
        move_items(&mut fragment.paint, &mut fragment.links, x, y);
        Ok(fragment)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{render, Frame};

    // Frame pixels are BGRA.
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [0, 0, 255, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 128, 0, 255];

    fn page(body: &str) -> Frame {
        let html = format!("<body style='margin:0'>{body}");
        render(html.as_bytes(), 200, 200, 1.0).unwrap()
    }

    fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
        frame.pixels[(y * 200 + x) * 4..][..4].try_into().unwrap()
    }

    #[test]
    fn absolute_boxes_position_against_the_nearest_positioned_ancestor() {
        let f = page(
            "<div style='margin:20px;position:relative;width:100px;height:100px'>\
             <div style='position:absolute;right:10px;bottom:10px;width:30px;height:30px;background:red'></div></div>",
        );
        assert_eq!(pixel(&f, 20 + 100 - 10 - 15, 20 + 100 - 10 - 15), RED);
        assert_eq!(pixel(&f, 20 + 100 - 10 + 5, 50), WHITE);
        assert_eq!(pixel(&f, 20 + 100 - 10 - 40, 100), WHITE);
    }

    #[test]
    fn absolute_boxes_without_offsets_keep_their_static_position_and_leave_the_flow() {
        let f = page(
            "<div style='height:20px'></div>\
             <div style='position:absolute;width:10px;height:10px;background:red'></div>\
             <div style='height:10px;background:blue'></div>",
        );
        assert_eq!(pixel(&f, 5, 25), RED);
        // The blue block follows the first one directly.
        assert_eq!(pixel(&f, 15, 25), BLUE);
    }

    #[test]
    fn z_index_orders_overlapping_positioned_boxes() {
        let f = page(
            "<div style='position:relative'>\
             <div style='position:absolute;left:0;top:0;width:40px;height:40px;background:red;z-index:2'></div>\
             <div style='position:absolute;left:20px;top:20px;width:40px;height:40px;background:blue;z-index:1'></div></div>",
        );
        assert_eq!(pixel(&f, 30, 30), RED);
        assert_eq!(pixel(&f, 50, 50), BLUE);
    }

    #[test]
    fn negative_z_index_paints_behind_the_parents_content() {
        let f = page(
            "<div style='position:relative;width:60px;height:60px;background:blue'>\
             <div style='position:absolute;left:0;top:0;width:30px;height:30px;background:red;z-index:-1'></div></div>",
        );
        // Without a stacking context the child goes behind the parent's background.
        assert_eq!(pixel(&f, 10, 10), BLUE);
        let f = page(
            "<div style='position:relative;z-index:0;width:60px;height:60px;background:blue'>\
             <div style='position:absolute;left:0;top:0;width:30px;height:30px;background:red;z-index:-1'></div></div>",
        );
        // With one, it stays above the parent's own background.
        assert_eq!(pixel(&f, 10, 10), RED);
    }

    #[test]
    fn relative_offsets_move_the_box_but_not_the_flow() {
        let f = page(
            "<div style='position:relative;left:20px;top:5px;width:10px;height:10px;background:red'></div>\
             <div style='width:10px;height:10px;background:blue'></div>",
        );
        assert_eq!(pixel(&f, 25, 8), RED);
        assert_eq!(pixel(&f, 5, 5), WHITE);
        assert_eq!(pixel(&f, 5, 15), BLUE);
    }

    #[test]
    fn stretching_between_opposite_offsets_sizes_the_box() {
        let f = page(
            "<div style='position:absolute;left:10px;right:10px;top:10px;bottom:10px;background:green'></div>",
        );
        assert_eq!(pixel(&f, 10, 10), GREEN);
        assert_eq!(pixel(&f, 189, 189), GREEN);
        assert_eq!(pixel(&f, 9, 100), WHITE);
        assert_eq!(pixel(&f, 190, 100), WHITE);
    }

    #[test]
    fn fixed_boxes_stay_in_the_viewport_while_the_page_scrolls() {
        let html = "<body style='margin:0'><div style='height:900px'></div>\
                    <div style='position:fixed;right:0;bottom:0;width:20px;height:20px;background:red'></div>";
        let document = crate::render::RenderDocument::new(html.as_bytes(), false).unwrap();
        for scroll in [0.0, 300.0] {
            let frame = document.paint_at(200, 200, 1.0, scroll).unwrap();
            assert_eq!(pixel(&frame, 190, 190), RED, "scroll {scroll}");
            assert_eq!(pixel(&frame, 100, 100), WHITE);
        }
    }
}
