use std::ops::Range;

use super::boxes::Decor;
use super::css::{
    Align, Display, FlexDirection, Justify, Length, Position, Style, TextAlign, TextStyle,
};
use super::forms::{input_kind, is_submitter, InputKind};
use super::{html, svg, text_runs, video, Flow, Inline, Kind, Layout, Link, Paint, Paragraph, Run};

#[derive(Clone, Copy)]
pub(super) struct SizeLimits {
    pub(super) min: f64,
    pub(super) max: f64,
}

impl SizeLimits {
    pub(super) fn clamp(self, value: f64) -> f64 {
        value.clamp(self.min, self.max)
    }

    /// Converts border-box limits to content-box limits.
    pub(super) fn shrink(self, extra: f64) -> Self {
        Self {
            min: (self.min - extra).max(0.0),
            max: self.max - extra,
        }
    }
}

pub(super) struct BoxArea {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: Option<f64>,
    pub padding: [f64; 4],
    pub height_limits: SizeLimits,
    /// Margins of the first and last in-flow children may collapse through
    /// this box's edges.
    pub collapse: bool,
}

struct Item {
    index: usize,
    padding: [f64; 4],
    margin: [Option<f64>; 4],
    main: f64,
    base: f64,
    main_limits: SizeLimits,
    cross: Option<f64>,
    cross_limits: SizeLimits,
    align: Align,
    grow: f64,
    shrink: f64,
    frozen: bool,
    violation: f64,
    natural: Option<Fragment>,
}

pub(super) struct Fragment {
    pub(super) paint: Vec<Paint>,
    pub(super) links: Vec<Link>,
}

struct RowItem {
    paint: Range<usize>,
    links: Range<usize>,
    content_height: f64,
    outer_height: f64,
}

impl Layout<'_> {
    pub(super) fn preferred_media_size(
        &self,
        index: usize,
        width: Option<f64>,
        height: Option<f64>,
        available_width: f64,
    ) -> (Option<f64>, Option<f64>) {
        if let Some(kind) = input_kind(&self.nodes[index]) {
            let style = self.styles[index];
            let columns = self.nodes[index]
                .attribute("size")
                .and_then(|size| size.parse::<u32>().ok());
            let intrinsic = match kind {
                InputKind::Checkable => style.text.size,
                InputKind::Submit => {
                    let label = self.nodes[index].attribute("value").unwrap_or("Submit");
                    let mut inline = Inline::default();
                    inline.append(label, style.text, None, None);
                    measure_width(&inline).unwrap_or(style.text.size * 5.0)
                }
                _ => f64::from(columns.unwrap_or(20).clamp(1, 1000)) * style.text.size * 0.55,
            };
            return (
                Some(width.unwrap_or(intrinsic.min(available_width))),
                Some(
                    height.unwrap_or(
                        style
                            .text
                            .line_height
                            .resolve(style.text.size)
                            .unwrap_or(style.text.size * 1.2),
                    ),
                ),
            );
        }
        if self.nodes[index].name() == "textarea" {
            let style = self.styles[index];
            let rows = self.nodes[index]
                .attribute("rows")
                .and_then(|n| n.parse::<u32>().ok())
                .unwrap_or(2)
                .clamp(1, 200);
            let line = style
                .text
                .line_height
                .resolve(style.text.size)
                .unwrap_or(style.text.size * 1.25);
            return (width, Some(height.unwrap_or(f64::from(rows) * line)));
        }
        if self.nodes[index].name() == "select" {
            let labels = self.select_labels(index);
            let style = self.styles[index];
            let widest = labels
                .iter()
                .filter_map(|label| {
                    let mut inline = Inline::default();
                    inline.append(label, style.text, None, None);
                    measure_width(&inline).ok()
                })
                .fold(0.0_f64, f64::max);
            return (Some(width.unwrap_or(widest.max(20.0))), height);
        }
        if matches!(self.nodes[index].name(), "canvas" | "video") {
            let node = &self.nodes[index];
            let intrinsic = |name: &str, default: f64| {
                node.attribute_ignore_ascii_case(name)
                    .and_then(|v| v.parse::<u32>().ok())
                    .map_or(default, f64::from)
            };
            return (
                Some(width.unwrap_or_else(|| intrinsic("width", 300.0))),
                Some(height.unwrap_or_else(|| intrinsic("height", 150.0))),
            );
        }
        if self.nodes[index].name() == "svg" {
            let size = svg::size(&self.nodes[index], width, height, available_width);
            (Some(size.width), Some(size.height))
        } else {
            (width, height)
        }
    }

    pub(super) fn limits(
        &self,
        min: Length,
        max: Length,
        basis: Option<f64>,
        style: Style,
    ) -> SizeLimits {
        let min = self.definite(min, basis, style).unwrap_or(0.0).max(0.0);
        let max = self
            .definite(max, basis, style)
            .unwrap_or(f64::INFINITY)
            .max(min);
        SizeLimits { min, max }
    }

    pub(super) fn definite(&self, value: Length, basis: Option<f64>, style: Style) -> Option<f64> {
        if matches!(value, Length::Percent(_)) && basis.is_none() {
            return None;
        }
        self.length(value, basis.unwrap_or(0.0), style)
    }

    pub(super) fn box_contents(
        &mut self,
        index: usize,
        area: BoxArea,
        inherited_link: Option<usize>,
    ) -> Result<f64, String> {
        let style = self.styles[index];
        let [top, right, bottom, left] = area.padding;
        let node = &self.nodes[index];
        let box_start = self.paint.len();
        let input = input_kind(node);
        if (input.is_some() || node.name() == "button")
            && self.paint.len() > super::MAX_PAINT_ITEMS.saturating_sub(7)
        {
            return Err("Document contains too many painted items".into());
        }
        let hit = (self.document.is_editable_input(index)
            || is_submitter(node)
            || (self.track_hits && (input.is_some() || node.name() == "button")))
            .then(|| {
                let position = self.paint.len();
                self.paint.push(Paint::Hit {
                    x: area.x,
                    y: area.y,
                    width: area.width + left + right,
                    height: 0.0,
                    element: index,
                });
                position
            });
        if self.paint.len() >= super::MAX_PAINT_ITEMS.saturating_sub(4) {
            return Err("Document contains too many painted items".into());
        }
        // SVG roots apply their own opacity while building the graphic.
        let alpha = (style.opacity < 1.0 && node.name() != "svg").then_some(style.opacity.max(0.0));
        if let Some(alpha) = alpha {
            self.paint.push(Paint::OpacityPush(alpha));
        }
        let decor = Decor::new(
            &style,
            area.x,
            area.y,
            area.width + left + right,
            self.viewport,
        );
        let decor = decor.visible().then(|| {
            let index = self.paint.len();
            self.paint.push(Paint::Box(Box::new(decor)));
            index
        });
        let clip = style.clip.then(|| {
            let index = self.paint.len();
            let [bt, br, bb, bl] = style.border_widths();
            self.paint.push(Paint::ClipPush {
                x: area.x + bl,
                y: area.y + bt,
                width: (area.width + left + right - bl - br).max(0.0),
                height: 0.0,
                radii: [0.0; 4],
            });
            (index, bt + bb)
        });

        let framed = style.position != Position::Static || node.parent.is_none();
        let content_start = self.paint.len();
        if framed {
            self.frames.push(Vec::new());
        }
        let link = self.href_for(index, inherited_link);
        let x = area.x + left;
        let y = area.y + top;
        let height = area.height.map(|height| area.height_limits.clamp(height));
        let mut escaped = None;
        let content_height = if let Some(kind) = input {
            let height = height.unwrap_or(style.text.size * 1.2);
            self.paint_input(index, kind, x, y, area.width, height)?;
            height
        } else if node.name() == "textarea"
            && node.attribute("placeholder").is_some()
            && node.children.iter().all(
                |&c| matches!(&self.nodes[c].kind, Kind::Text(t) if t.chars().all(html::html_space)),
            )
        {
            let line = style
                .text
                .line_height
                .resolve(style.text.size)
                .unwrap_or(style.text.size * 1.25);
            let height = height.unwrap_or(line * 2.0);
            let mut text_style = style.text;
            text_style.color = style.placeholder.unwrap_or(0x757580ff);
            let placeholder = node.attribute("placeholder").unwrap_or_default().to_owned();
            self.paint_wrapped(&placeholder, text_style, x, y, area.width, line, height)?;
            height
        } else if node.name() == "select" {
            let height = height.unwrap_or(style.text.size * 1.2);
            self.paint_select(index, x, y, area.width, height, [top, right, bottom, left])?;
            height
        } else if self.nodes[index].name() == "canvas" {
            let height = height.unwrap_or(150.0);
            self.paint.push(Paint::Canvas {
                x,
                y,
                width: area.width,
                height,
                element: index,
            });
            height
        } else if node.name() == "video" {
            let height = height.unwrap_or(150.0);
            self.paint_video(index, x, y, area.width, height)?;
            height
        } else if self.nodes[index].name() == "svg" {
            let height = height.unwrap_or(0.0);
            let size = svg::Size {
                width: area.width,
                height,
            };
            if let Some(graphic) = svg::Graphic::build(self.nodes, self.styles, index, size) {
                self.paint.push(Paint::Vector { x, y, graphic });
            }
            if let Some(link) = link {
                self.link(x, x + area.width, y, height, link);
            }
            height
        } else if matches!(style.display, Display::Table | Display::InlineTable) {
            self.table(index, x, y, area.width, height, link)?
        } else if matches!(style.display, Display::Grid | Display::InlineGrid) {
            self.grid(index, x, y, area.width, height, link)?
        } else if matches!(style.display, Display::Flex | Display::InlineFlex) {
            self.flex(index, x, y, area.width, height, link)?
        } else {
            let mut flow = Flow {
                x,
                y,
                width: area.width,
                containing_height: height,
                trailing_margin: None,
                first_top_included: false,
                inline: Inline::default(),
                text: style.text,
            };
            let collapse_top =
                area.collapse && top == 0.0 && self.first_block_child(index).is_some();
            flow.first_top_included = collapse_top;
            if matches!(self.nodes[index].kind, Kind::Text(_)) {
                self.flow(index, &mut flow, link)?;
            } else {
                for &child in &self.nodes[index].children {
                    self.flow(child, &mut flow, link)?;
                }
            }
            self.flush(&mut flow)?;
            if area.collapse
                && bottom == 0.0
                && area.height.is_none()
                && area.height_limits.min <= 0.0
            {
                escaped = flow.trailing_margin.take();
            } else {
                flow.advance_margin();
            }
            flow.y - y
        };
        self.escaped_bottom = escaped;
        let end = y + height.unwrap_or_else(|| area.height_limits.clamp(content_height)) + bottom;
        if let Some(Paint::Hit { height, .. }) = hit.map(|index| &mut self.paint[index]) {
            *height = (end - area.y).max(0.0);
        }
        let mut radii = [0.0; 4];
        if let Some(Paint::Box(decor)) = decor.map(|index| &mut self.paint[index]) {
            decor.set_height(end - area.y);
            radii = decor.radii;
        }
        if let Some((index, borders)) = clip {
            if let Paint::ClipPush {
                height,
                radii: clip_radii,
                ..
            } = &mut self.paint[index]
            {
                *height = (end - area.y - borders).max(0.0);
                *clip_radii = radii;
            }
        }
        // Splicing below shifts indices, so every height is final by now.
        if framed {
            let pending = self.frames.pop().unwrap_or_default();
            let [bt, br, bb, bl] = style.border_widths();
            let block = if node.parent.is_none() {
                (0.0, 0.0, self.viewport.0, self.viewport.1)
            } else {
                (
                    area.x + bl,
                    area.y + bt,
                    (area.width + left + right - bl - br).max(0.0),
                    (end - area.y - bt - bb).max(0.0),
                )
            };
            // Without its own stacking context, negative layers go behind this
            // box's background as well.
            let context = style.z_index.is_some() || style.opacity < 1.0 || node.parent.is_none();
            self.finish_frame(
                pending,
                block,
                if context { content_start } else { box_start },
            )?;
        }
        if clip.is_some() {
            self.paint.push(Paint::ClipPop);
        }
        if alpha.is_some() {
            self.paint.push(Paint::OpacityPop);
        }
        Ok(end)
    }

    fn paint_video(
        &mut self,
        index: usize,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<(), String> {
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        if self.paint.len() > super::MAX_PAINT_ITEMS.saturating_sub(3) {
            return Err("Document contains too many painted items".into());
        }
        self.paint.push(Paint::Fill {
            x,
            y,
            width,
            height,
            color: 0x191919ff,
        });
        if video::direct_source(self.document, index).is_none()
            && !self.nodes[index]
                .attribute("src")
                .is_some_and(|src| src.starts_with("blob:null/"))
        {
            return Ok(());
        }
        self.paint.push(Paint::Video {
            x,
            y,
            width,
            height,
            element: index,
        });

        if width.min(height) >= 24.0 {
            let run = Run {
                atom: None,
                text: "▶".into(),
                style: TextStyle {
                    size: 20.0,
                    color: 0xffffffff,
                    align: TextAlign::Center,
                    ..TextStyle::default()
                },
                link: None,
                element: None,
            };
            let (runs, _, _, length) = text_runs(std::slice::from_ref(&run));
            let text = Paragraph::new(&runs)?;
            let (line, metrics) = text.break_line(0, length, width)?;
            self.paint.push(Paint::Line {
                x: x + (width - metrics.width) / 2.0,
                baseline: y + (height + metrics.ascent - metrics.descent) / 2.0,
                line,
                targets: Vec::new(),
            });
        }
        Ok(())
    }

    fn paint_input(
        &mut self,
        index: usize,
        kind: InputKind,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<(), String> {
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        let node = &self.nodes[index];
        let value = self.document.input_value(index).unwrap_or_default();
        let mut style = self.styles[index].text;
        if kind == InputKind::Checkable {
            if node.attribute("checked").is_some() {
                self.paint_check_mark(index, x, y, width, height)?;
            }
            return Ok(());
        }
        let text: String = if kind == InputKind::Password && !value.is_empty() {
            value.chars().take(1024).map(|_| '•').collect()
        } else if kind == InputKind::Submit && node.attribute("value").is_none() {
            "Submit".into()
        } else if value.is_empty() {
            style.color = self.styles[index].placeholder.unwrap_or(0x757580ff);
            node.attribute("placeholder")
                .unwrap_or_default()
                .chars()
                .take(1024)
                .collect()
        } else {
            value.chars().take(1024).collect()
        };
        let focused = node.attribute("autofocus").is_some()
            && node.attribute("disabled").is_none()
            && matches!(kind, InputKind::Text | InputKind::Password);
        if text.is_empty() {
            if focused {
                self.paint_caret(x, y, height, style.size, self.styles[index].text.color, 0.0);
            }
            return Ok(());
        }
        let run = Run {
            atom: None,
            text,
            style,
            link: None,
            element: None,
        };
        let (runs, _, _, length) = text_runs(std::slice::from_ref(&run));
        let text = Paragraph::new(&runs)?;
        let (line, metrics) = text.break_line(0, length, width)?;
        let baseline = y + (height + metrics.ascent - metrics.descent) / 2.0;
        let shift = match style.align {
            TextAlign::Start => 0.0,
            TextAlign::Center => ((width - metrics.width) / 2.0).max(0.0),
            TextAlign::End => (width - metrics.width).max(0.0),
        };
        let text_width = metrics.width;
        self.paint.push(Paint::Line {
            x: x + shift,
            baseline,
            line,
            targets: Vec::new(),
        });
        if focused && !value.is_empty() {
            let caret = self.styles[index].text.color;
            self.paint_caret(
                x + shift,
                y,
                height,
                style.size,
                caret,
                text_width.min(width),
            );
        }
        Ok(())
    }

    /// A one pixel text caret after `offset` pixels of text.
    fn paint_caret(&mut self, x: f64, y: f64, height: f64, size: f64, color: u32, offset: f64) {
        let caret = (size * 1.2).min(height);
        self.paint.push(Paint::Fill {
            x: x + offset,
            y: y + (height - caret) / 2.0,
            width: 1.0,
            height: caret,
            color,
        });
    }

    /// The tick of a checked checkbox, or the dot of a checked radio button.
    fn paint_check_mark(
        &mut self,
        index: usize,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<(), String> {
        let node = &self.nodes[index];
        let white = 0xffffffff;
        if node
            .attribute("type")
            .is_some_and(|t| t.eq_ignore_ascii_case("radio"))
        {
            let mut dot = self.styles[index];
            dot.background = Some(white);
            for border in &mut dot.border {
                border.style = super::css::BorderStyle::None;
            }
            dot.shadow = [None; 2];
            dot.gradient = None;
            dot.radius = [Length::Percent(50.0); 4];
            let size = width.min(height) * 0.4;
            let mut decor = Decor::new(
                &dot,
                x + (width - size) / 2.0,
                y + (height - size) / 2.0,
                size,
                self.viewport,
            );
            decor.set_height(size);
            self.paint.push(Paint::Box(Box::new(decor)));
            return Ok(());
        }
        let mut style = self.styles[index].text;
        style.color = white;
        style.size = (height * 0.85).max(6.0);
        style.flags |= 1;
        let run = Run {
            atom: None,
            text: "✓".into(),
            style,
            link: None,
            element: None,
        };
        let (runs, _, _, length) = text_runs(std::slice::from_ref(&run));
        let text = Paragraph::new(&runs)?;
        let (line, metrics) = text.break_line(0, length, width.max(style.size))?;
        self.paint.push(Paint::Line {
            x: x + (width - metrics.width) / 2.0,
            baseline: y + (height + metrics.ascent - metrics.descent) / 2.0,
            line,
            targets: Vec::new(),
        });
        Ok(())
    }

    /// Visible labels of a `<select>`'s options.
    pub(super) fn select_labels(&self, select: usize) -> Vec<String> {
        html::preorder(self.nodes, select)
            .filter(|&id| self.nodes[id].name() == "option")
            .take(256)
            .map(|id| self.option_label(id))
            .collect()
    }

    fn option_label(&self, option: usize) -> String {
        let node = &self.nodes[option];
        if let Some(label) = node.attribute("label") {
            return label.trim().chars().take(256).collect();
        }
        let mut text = String::new();
        for id in html::preorder(self.nodes, option) {
            if let Kind::Text(content) = &self.nodes[id].kind {
                text.push_str(content);
            }
        }
        text.split(html::html_space)
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(256)
            .collect()
    }

    /// The selected option's label with a chevron at the right edge.
    fn paint_select(
        &mut self,
        index: usize,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        padding: [f64; 4],
    ) -> Result<(), String> {
        let options: Vec<usize> = html::preorder(self.nodes, index)
            .filter(|&id| self.nodes[id].name() == "option")
            .take(256)
            .collect();
        let chosen = options
            .iter()
            .copied()
            .find(|&id| self.nodes[id].attribute("selected").is_some())
            .or_else(|| options.first().copied());
        let style = self.styles[index].text;
        if let Some(option) = chosen {
            let label = self.option_label(option);
            if !label.is_empty() {
                self.paint_label(&label, style, x, y, width.max(1.0), height)?;
            }
        }
        // Chevron in the right padding.
        let mut chevron = style;
        chevron.size = (style.size * 0.8).max(8.0);
        chevron.color = (style.color & !255) | 0x99;
        let [_, right, _, _] = padding;
        let slot = right.max(14.0);
        self.paint_label(
            "▾",
            chevron,
            x + width + (right - slot) / 2.0 + 2.0,
            y,
            slot,
            height,
        )
    }

    /// Wraps `text` into lines of `line_height` inside a `height` tall area.
    #[allow(clippy::too_many_arguments)]
    fn paint_wrapped(
        &mut self,
        text: &str,
        style: TextStyle,
        x: f64,
        y: f64,
        width: f64,
        line_height: f64,
        height: f64,
    ) -> Result<(), String> {
        let run = Run {
            atom: None,
            text: text.chars().take(2048).collect(),
            style,
            link: None,
            element: None,
        };
        let (runs, _, _, length) = text_runs(std::slice::from_ref(&run));
        let paragraph = Paragraph::new(&runs)?;
        let mut start = 0;
        let mut top = y;
        while start < length && top < y + height && width > 0.0 {
            let (line, metrics) = paragraph.break_line(start, length, width)?;
            self.paint.push(Paint::Line {
                x,
                baseline: top + (line_height + metrics.ascent - metrics.descent) / 2.0,
                line,
                targets: Vec::new(),
            });
            start = metrics.next;
            top += line_height;
        }
        Ok(())
    }

    fn paint_label(
        &mut self,
        text: &str,
        style: TextStyle,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<(), String> {
        let run = Run {
            atom: None,
            text: text.to_owned(),
            style,
            link: None,
            element: None,
        };
        let (runs, _, _, length) = text_runs(std::slice::from_ref(&run));
        let paragraph = Paragraph::new(&runs)?;
        let (line, metrics) = paragraph.break_line(0, length, width)?;
        self.paint.push(Paint::Line {
            x,
            baseline: y + (height + metrics.ascent - metrics.descent) / 2.0,
            line,
            targets: Vec::new(),
        });
        Ok(())
    }

    pub(super) fn href_for(&mut self, index: usize, inherited: Option<usize>) -> Option<usize> {
        let node = &self.nodes[index];
        if node.name() != "a" {
            return inherited;
        }
        node.attribute("href")
            .filter(|href| !href.is_empty())
            .map(|href| {
                let id = self.hrefs.len();
                self.hrefs.push(href);
                id
            })
            .or(inherited)
    }

    fn flex(
        &mut self,
        index: usize,
        x: f64,
        y: f64,
        width: f64,
        height: Option<f64>,
        link: Option<usize>,
    ) -> Result<f64, String> {
        let style = self.styles[index];
        let row = matches!(
            style.flex.direction,
            FlexDirection::Row | FlexDirection::RowReverse
        );
        let reverse = matches!(
            style.flex.direction,
            FlexDirection::RowReverse | FlexDirection::ColumnReverse
        );
        let main_size = if row { Some(width) } else { height };
        let main_gap = self
            .definite(style.flex.gap[usize::from(row)], main_size, style)
            .unwrap_or(0.0)
            .max(0.0);
        let main_sides = match (row, reverse) {
            (true, false) => [3, 1],
            (true, true) => [1, 3],
            (false, false) => [0, 2],
            (false, true) => [2, 0],
        };
        let cross_sides = if row { [0, 2] } else { [3, 1] };
        let mut items = Vec::new();

        for &child in &self.nodes[index].children {
            let child_style = self.styles[child];
            if child_style.display == Display::None
                || matches!(&self.nodes[child].kind, Kind::Text(text) if text.chars().all(html::html_space))
            {
                continue;
            }
            if super::position::is_out_of_flow(&child_style) {
                self.defer_absolute(child, x, y, link);
                continue;
            }
            let padding = self.insets(child, width);
            let margin = child_style
                .margin
                .map(|value| self.length(value, width, child_style));
            let width_limits = self.limits(
                child_style.min_width,
                child_style.max_width,
                Some(width),
                child_style,
            );
            let height_limits = self.limits(
                child_style.min_height,
                child_style.max_height,
                height,
                child_style,
            );
            let preferred_width = self.length(child_style.width, width, child_style);
            let preferred_height = self.definite(child_style.height, height, child_style);
            let (preferred_width, preferred_height) =
                self.preferred_media_size(child, preferred_width, preferred_height, width);
            let align = child_style
                .flex
                .align_self
                .unwrap_or(style.flex.align_items);
            let main_property = if row {
                preferred_width
            } else {
                preferred_height
            };
            let mut base = self
                .definite(child_style.flex.basis, main_size, child_style)
                .or(main_property);

            let (main_limits, cross_limits, cross) = if row {
                (
                    width_limits,
                    height_limits,
                    preferred_height.map(|n| height_limits.clamp(n)),
                )
            } else {
                let available = (width - side_total(&padding, &margin, cross_sides)).max(0.0);
                let cross = if let Some(preferred) = preferred_width {
                    preferred
                } else if align == Align::Stretch
                    && cross_sides.iter().all(|&side| margin[side].is_some())
                {
                    available
                } else {
                    self.intrinsic_width(child)?.min(available)
                };
                (height_limits, width_limits, Some(width_limits.clamp(cross)))
            };
            let mut natural = None;
            if base.is_none() {
                base = if row {
                    Some(self.intrinsic_width(child)?)
                } else {
                    let paint_start = self.paint.len();
                    let links_start = self.links.len();
                    let end = self.box_contents(
                        child,
                        BoxArea {
                            x: 0.0,
                            y: 0.0,
                            width: cross.unwrap_or(0.0),
                            height: None,
                            padding,
                            height_limits,
                            collapse: false,
                        },
                        link,
                    )?;
                    natural = Some(Fragment {
                        paint: self.paint.split_off(paint_start),
                        links: self.links.split_off(links_start),
                    });
                    Some((end - padding[0] - padding[2]).max(0.0))
                };
            }
            let base = base.unwrap_or(0.0).max(0.0);
            items.push(Item {
                index: child,
                padding,
                margin,
                main: base,
                base,
                main_limits,
                cross,
                cross_limits,
                align,
                grow: child_style.flex.grow,
                shrink: child_style.flex.shrink,
                frozen: false,
                violation: 0.0,
                natural,
            });
        }

        let gap_total = main_gap * items.len().saturating_sub(1) as f64;
        let outside = gap_total
            + items
                .iter()
                .map(|item| side_total(&item.padding, &item.margin, main_sides))
                .sum::<f64>();
        let main_size = main_size.unwrap_or_else(|| {
            outside
                + items
                    .iter()
                    .map(|item| item.main_limits.clamp(item.base))
                    .sum::<f64>()
        });
        resolve_lengths(&mut items, main_size - outside);
        let auto_margins = items
            .iter()
            .flat_map(|item| main_sides.map(|side| item.margin[side]))
            .filter(Option::is_none)
            .count();
        let remaining = main_size - outside - items.iter().map(|item| item.main).sum::<f64>();
        let auto_space = if auto_margins == 0 {
            0.0
        } else {
            remaining.max(0.0) / auto_margins as f64
        };
        let (mut position, extra_gap) = spacing(
            style.flex.justify,
            remaining - auto_space * auto_margins as f64,
            items.len(),
        );
        let mut row_items = Vec::new();
        let mut row_height: f64 = 0.0;

        for item in &mut items {
            let [before, after] = main_sides.map(|side| item.margin[side].unwrap_or(auto_space));
            let [padding_before, padding_after] = main_sides.map(|side| item.padding[side]);
            position += before;
            let outer = item.main + padding_before + padding_after;
            let main_pos = if reverse {
                main_size - position - outer
            } else {
                position
            };

            if row {
                let default_top = item.margin[0].unwrap_or(0.0);
                let cross_padding = item.padding[0] + item.padding[2];
                let row_top = y + default_top;
                let cross_outside = side_total(&item.padding, &item.margin, cross_sides);
                let stretched = item.cross.is_none()
                    && item.align == Align::Stretch
                    && cross_sides.iter().all(|&side| item.margin[side].is_some());
                let item_height = item.cross.or_else(|| {
                    height
                        .filter(|_| stretched)
                        .map(|height| (height - cross_outside).max(0.0))
                });
                let paint_start = self.paint.len();
                let links_start = self.links.len();
                let end = self.box_contents(
                    item.index,
                    BoxArea {
                        x: x + main_pos,
                        y: row_top,
                        width: item.main,
                        height: item_height,
                        padding: item.padding,
                        height_limits: item.cross_limits,
                        collapse: false,
                    },
                    link,
                )?;
                let content_height = (end - row_top - cross_padding).max(0.0);
                let outer_height = content_height + cross_outside;
                row_items.push(RowItem {
                    paint: paint_start..self.paint.len(),
                    links: links_start..self.links.len(),
                    content_height,
                    outer_height,
                });
                row_height = row_height.max(outer_height);
            } else {
                let item_width = item.cross.unwrap_or(0.0);
                let extra =
                    width - item_width - side_total(&item.padding, &item.margin, cross_sides);
                let item_x = x
                    + item.margin[3].unwrap_or(0.0)
                    + cross_offset(item.align, extra, item.margin[3], item.margin[1]);
                let item_y = y + main_pos;
                if let Some(mut fragment) = item.natural.take() {
                    resize_background(self.styles[item.index], &mut fragment.paint, outer);
                    move_items(&mut fragment.paint, &mut fragment.links, item_x, item_y);
                    self.paint.extend(fragment.paint);
                    self.links.extend(fragment.links);
                } else {
                    self.box_contents(
                        item.index,
                        BoxArea {
                            x: item_x,
                            y: item_y,
                            width: item_width,
                            height: Some(item.main),
                            padding: item.padding,
                            height_limits: item.main_limits,
                            collapse: false,
                        },
                        link,
                    )?;
                }
            }
            position += outer + after + main_gap + extra_gap;
        }

        if !row {
            return Ok(main_size);
        }

        let row_height = height.unwrap_or(row_height);
        for (item, row) in items.iter().zip(row_items) {
            let extra = row_height - row.outer_height;
            let offset = cross_offset(item.align, extra, item.margin[0], item.margin[2]);
            let paints = &mut self.paint[row.paint];
            if item.cross.is_none()
                && item.align == Align::Stretch
                && item.margin[0].is_some()
                && item.margin[2].is_some()
                && extra > 0.0
            {
                let stretched = item.cross_limits.clamp(row.content_height + extra);
                resize_background(
                    self.styles[item.index],
                    paints,
                    item.padding[0] + stretched + item.padding[2],
                );
            }
            move_items(paints, &mut self.links[row.links], 0.0, offset);
        }
        Ok(row_height)
    }

    pub(super) fn intrinsic_width(&self, index: usize) -> Result<f64, String> {
        if matches!(
            self.styles[index].display,
            Display::Table | Display::InlineTable
        ) {
            return self.table_intrinsic_width(index);
        }
        // Text contributes its measured width without wrapping. Separate block
        // descendants contribute separate lines; sibling inline runs share a line.
        let mut inline = Inline::default();
        let mut widest: f64 = 0.0;
        self.width_runs(index, &mut inline, &mut widest)?;
        Ok(widest.max(measure_width(&inline)?))
    }

    fn width_runs(
        &self,
        index: usize,
        inline: &mut Inline,
        widest: &mut f64,
    ) -> Result<(), String> {
        let style = self.styles[index];
        if style.display == Display::None {
            return Ok(());
        }
        let node = &self.nodes[index];
        if let Kind::Text(text) = &node.kind {
            inline.append(text, style.text, None, None);
            return Ok(());
        }
        if !style.width.is_percent() && index != 0 {
            if let Some(width) = self.length(style.width, 0.0, style) {
                // A box with a definite width contributes exactly that width.
                let insets = self.insets(index, 0.0);
                let pad = if style.border_box {
                    0.0
                } else {
                    insets[1] + insets[3]
                };
                *widest = widest.max(measure_width(inline)?).max(width.max(0.0) + pad);
                *inline = Inline::default();
                return Ok(());
            }
        }
        let boundary =
            matches!(style.display, Display::Block | Display::Flex) || node.name() == "br";
        if boundary {
            *widest = widest.max(measure_width(inline)?);
            *inline = Inline::default();
        }
        for &child in &node.children {
            self.width_runs(child, inline, widest)?;
        }
        if boundary {
            *widest = widest.max(measure_width(inline)?);
            *inline = Inline::default();
        }
        Ok(())
    }
}

pub(super) fn measure_width(inline: &Inline) -> Result<f64, String> {
    if inline.runs.is_empty() {
        return Ok(0.0);
    }
    let (runs, _, _, length) = text_runs(&inline.runs);
    let paragraph = Paragraph::new(&runs)?;
    let (_, metrics) = paragraph.break_line(0, length, 1_000_000.0)?;
    Ok(metrics.width)
}

fn side_total(padding: &[f64; 4], margin: &[Option<f64>; 4], sides: [usize; 2]) -> f64 {
    sides
        .into_iter()
        .map(|side| padding[side] + margin[side].unwrap_or(0.0))
        .sum()
}

fn resolve_lengths(items: &mut [Item], available: f64) {
    let hypothetical_total = items
        .iter()
        .map(|item| item.main_limits.clamp(item.base))
        .sum::<f64>();
    let grow = available > hypothetical_total;
    let factor = |item: &Item| if grow { item.grow } else { item.shrink };
    let weight = |item: &Item| {
        if grow {
            item.grow
        } else {
            item.shrink * item.base
        }
    };
    let mut initial_free = available;
    for item in items.iter_mut() {
        let hypothetical = item.main_limits.clamp(item.base);
        item.frozen = factor(item) == 0.0
            || if grow {
                item.base > hypothetical
            } else {
                item.base < hypothetical
            };
        item.main = if item.frozen { hypothetical } else { item.base };
        initial_free -= item.main;
    }
    // Constrained items freeze by the sign of the total min/max violation.
    // Cap the number of passes for unusually large lines with many constraints.
    for _ in 0..32 {
        let mut remaining = available;
        let mut factors = 0.0;
        let mut weights = 0.0;
        for item in items.iter() {
            if item.frozen {
                remaining -= item.main;
            } else {
                remaining -= item.base;
                factors += factor(item);
                weights += weight(item);
            }
        }
        let scaled = initial_free * factors;
        if factors < 1.0 && scaled.abs() < remaining.abs() {
            remaining = scaled;
        }
        if !grow {
            remaining = -remaining.abs();
        }
        let mut violation: f64 = 0.0;
        for item in items.iter_mut().filter(|item| !item.frozen) {
            let share = if weights > 0.0 {
                remaining * (weight(item) / weights)
            } else {
                0.0
            };
            let proposed = item.base + share;
            item.main = item.main_limits.clamp(proposed);
            item.violation = item.main - proposed;
            violation += item.violation;
        }
        if violation.abs() < 0.00001 {
            break;
        }
        for item in items.iter_mut().filter(|item| !item.frozen) {
            item.frozen = item.violation != 0.0
                && item.violation.is_sign_positive() == violation.is_sign_positive();
        }
    }
}

fn spacing(justify: Justify, free: f64, count: usize) -> (f64, f64) {
    let slots = count.max(1) as f64;
    match justify {
        Justify::Start => (0.0, 0.0),
        Justify::End => (free, 0.0),
        Justify::Center => (free / 2.0, 0.0),
        Justify::Between if count > 1 && free > 0.0 => (0.0, free / (slots - 1.0)),
        Justify::Between => (0.0, 0.0),
        Justify::Around if free > 0.0 => (free / slots / 2.0, free / slots),
        Justify::Evenly if free > 0.0 => (free / (slots + 1.0), free / (slots + 1.0)),
        Justify::Around | Justify::Evenly => (0.0, 0.0),
    }
}

fn cross_offset(align: Align, free: f64, before: Option<f64>, after: Option<f64>) -> f64 {
    match (before, after) {
        (None, None) => free.max(0.0) / 2.0,
        (None, Some(_)) => free.max(0.0),
        (Some(_), None) => 0.0,
        (Some(_), Some(_)) => match align {
            Align::Center => free / 2.0,
            Align::End => free,
            Align::Start | Align::Stretch => 0.0,
        },
    }
}

fn resize_background(style: Style, paint: &mut [Paint], new_height: f64) {
    let start = if let Some(Paint::Hit { height, .. }) = paint.first_mut() {
        *height = new_height;
        1
    } else {
        0
    };
    for item in paint.iter_mut().skip(start).take(2) {
        if let Paint::Box(decor) = item {
            decor.set_height(new_height);
        }
    }
    let _ = style;
}

pub(super) fn move_items(paint: &mut [Paint], links: &mut [Link], dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    for item in paint {
        match item {
            Paint::Fill { x, y, .. }
            | Paint::ClipPush { x, y, .. }
            | Paint::Vector { x, y, .. }
            | Paint::Canvas { x, y, .. }
            | Paint::Video { x, y, .. }
            | Paint::Hit { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Paint::Box(decor) => {
                decor.x += dx;
                decor.y += dy;
            }
            Paint::Line { x, baseline, .. } => {
                *x += dx;
                *baseline += dy;
            }
            Paint::ClipPop
            | Paint::OpacityPush(_)
            | Paint::OpacityPop
            | Paint::FixedStart
            | Paint::FixedEnd => {}
        }
    }
    for link in links {
        link.x += dx;
        link.y += dy;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{render, Frame};

    const RED: [u8; 4] = [0, 0, 255, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    fn pixel(frame: &Frame, width: usize, x: usize, y: usize) -> &[u8] {
        let offset = (y * width + x) * 4;
        &frame.pixels[offset..offset + 4]
    }

    #[test]
    fn row_grows_items_and_keeps_the_gap_and_cross_alignment() {
        let page = br#"
            <style>
              body { margin: 0; } video { display: block; }
              main { display: flex; width: 210px; height: 60px; gap: 10px; align-items: center; }
              div { height: 20px; }
              .one { flex: 1 1 40px; background: red; }
              .two { flex: 2 1 40px; background: blue; }
            </style>
            <body><main><div class="one"></div><div class="two"></div></main></body>
        "#;
        let frame = render(page, 240, 80, 1.0).unwrap();
        assert_eq!(pixel(&frame, 240, 78, 25), RED);
        assert_eq!(pixel(&frame, 240, 85, 25), WHITE);
        assert_eq!(pixel(&frame, 240, 95, 25), BLUE);
        assert_eq!(pixel(&frame, 240, 205, 25), BLUE);
        assert_eq!(pixel(&frame, 240, 205, 10), WHITE);
    }

    #[test]
    fn video_regions_follow_flow_and_flex_alignment() {
        let page = br#"
            <style>
              body { margin: 0; } video { display: block; }
              main { display: flex; width: 400px; height: 100px;
                     justify-content: end; align-items: center; }
            </style>
            <body>
              <video src="/default.mp4"></video>
              <main><video src="/aligned.mp4" width="120" height="60"></video></main>
            </body>
        "#;
        let frame = render(page, 400, 250, 1.0).unwrap();
        let [flow, flex] = &frame.videos[..] else {
            panic!("expected two visible video regions");
        };
        let flow = &flow.rect;
        assert_eq!(
            (flow.x, flow.y, flow.width, flow.height),
            (0.0, 0.0, 300.0, 150.0)
        );
        let flex = &flex.rect;
        assert_eq!(
            (flex.x, flex.y, flex.width, flex.height),
            (280.0, 170.0, 120.0, 60.0)
        );
        assert_eq!(pixel(&frame, 400, 281, 171), &[25, 25, 25, 255]);
        assert_eq!(pixel(&frame, 400, 279, 171), WHITE);
    }

    #[test]
    fn shrinking_uses_scaled_factors_and_redistributes_after_a_minimum() {
        let page = br#"
            <style>
              body { margin: 0; } video { display: block; }
              main { display: flex; width: 130px; gap: 10px; }
              div { height: 20px; }
              .one { flex: 0 1 100px; min-width: 90px; background: red; }
              .two { flex: 0 2 50px; background: blue; }
            </style>
            <body><main><div class="one"></div><div class="two"></div></main></body>
        "#;
        let frame = render(page, 160, 40, 1.0).unwrap();
        assert_eq!(pixel(&frame, 160, 89, 10), RED);
        assert_eq!(pixel(&frame, 160, 90, 10), WHITE);
        assert_eq!(pixel(&frame, 160, 100, 10), BLUE);
        assert_eq!(pixel(&frame, 160, 129, 10), BLUE);
        assert_eq!(pixel(&frame, 160, 130, 10), WHITE);
    }

    #[test]
    fn grows_from_the_base_until_the_target_reaches_its_minimum() {
        let page = br#"
            <style>
              body { margin: 0; } video { display: block; }
              main { display: flex; width: 200px; }
              div { height: 20px; flex: 1 1 20px; }
              .one { min-width: 50px; background: red; }
              .two { background: blue; }
            </style>
            <body><main><div class="one"></div><div class="two"></div></main></body>
        "#;
        let frame = render(page, 210, 30, 1.0).unwrap();
        assert_eq!(pixel(&frame, 210, 99, 10), RED);
        assert_eq!(pixel(&frame, 210, 100, 10), BLUE);
    }

    #[test]
    fn column_reverse_uses_justify_content_and_align_self() {
        let page = br#"
            <style>
              body { margin: 0; } video { display: block; }
              main { display: flex; flex-direction: column-reverse; width: 60px;
                     height: 100px; justify-content: space-between; align-items: center; }
              div { width: 20px; height: 20px; }
              .one { align-self: end; background: red; }
              .two { background: blue; }
            </style>
            <body><main><div class="one"></div><div class="two"></div></main></body>
        "#;
        let frame = render(page, 80, 110, 1.0).unwrap();
        assert_eq!(pixel(&frame, 80, 25, 10), BLUE);
        assert_eq!(pixel(&frame, 80, 25, 50), WHITE);
        assert_eq!(pixel(&frame, 80, 25, 90), WHITE);
        assert_eq!(pixel(&frame, 80, 50, 90), RED);
    }

    #[test]
    fn column_auto_items_keep_their_links_when_moved() {
        let page = br#"
            <style>
              body { margin: 0; } video { display: block; }
              main { display: flex; flex-direction: column; width: 100px; gap: 15px; padding: 10px; }
            </style>
            <body><main><a href="/first">One</a><a href="/second">Two</a></main></body>
        "#;
        let frame = render(page, 140, 130, 1.0).unwrap();
        let [first, second] = &frame.links[..] else {
            panic!("expected two visible flex links");
        };
        assert_eq!(first.href, "/first");
        assert_eq!(second.href, "/second");
        assert_eq!(first.x, 10.0);
        assert!((second.y - first.y - first.height - 15.0).abs() < 0.01);
    }
}
