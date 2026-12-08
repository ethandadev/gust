mod css;
mod dom;
mod flex;
mod html;
mod script;
mod selectors;
mod svg;

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::time::{Duration, Instant};

use css::{Display, Length, Style, TextAlign, TextStyle};
use html::{Kind, Node};

const MAX_FRAME_PIXELS: usize = 16 * 1024 * 1024;
const MAX_PAINT_ITEMS: usize = 100_000;

pub struct Frame {
    pub pixels: Vec<u8>,
    pub links: Vec<Link>,
    pub hits: Vec<HitRegion>,
    pub title: Option<String>,
    pub scroll_y: f64,
    pub content_height: f64,
    pub timings: Timings,
}

pub struct Link {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub href: String,
}

pub struct HitRegion {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub element: usize,
}

pub struct Timings {
    pub parse: Duration,
    pub script: Duration,
    pub style: Duration,
    pub layout: Duration,
    pub raster: Duration,
}

pub struct RenderDocument {
    document: dom::Document,
    parse: Duration,
    script: Duration,
    script_errors: Vec<String>,
    script_state: Option<script::ScriptState>,
    pending_scripts: Vec<dom::PageScript>,
    display_list: RefCell<Option<DisplayList>>,
}

struct DisplayList {
    viewport: (f64, f64),
    background: u32,
    content_height: f64,
    paint: Vec<Paint>,
    links: Vec<Link>,
}

impl RenderDocument {
    pub fn new(body: &[u8], scripts_allowed: bool) -> Result<Self, String> {
        let mut document = Self::prepare(body, scripts_allowed)?;
        document.run_scripts();
        Ok(document)
    }

    pub fn prepare(body: &[u8], scripts_allowed: bool) -> Result<Self, String> {
        let started = Instant::now();
        let document = dom::Document::parse(body)?;
        let pending_scripts = if scripts_allowed && !document.has_meta_csp() {
            document.scripts()
        } else {
            Vec::new()
        };
        Ok(Self {
            document,
            parse: started.elapsed(),
            script: Duration::ZERO,
            script_errors: Vec::new(),
            script_state: None,
            pending_scripts,
            display_list: RefCell::new(None),
        })
    }

    pub fn external_scripts(&self) -> impl Iterator<Item = (usize, &str)> {
        self.pending_scripts
            .iter()
            .enumerate()
            .filter_map(|(slot, script)| {
                if let dom::PageScript::External { src, .. } = script {
                    Some((slot, src.as_str()))
                } else {
                    None
                }
            })
    }

    pub fn provide_script(&mut self, slot: usize, fetched: &str) {
        if fetched.len() <= 256 * 1024 {
            if let Some(dom::PageScript::External { source, .. }) =
                self.pending_scripts.get_mut(slot)
            {
                *source = Some(fetched.to_owned());
            }
        }
    }

    pub fn run_scripts(&mut self) {
        if !self.pending_scripts.is_empty() {
            let started = Instant::now();
            let (state, errors) = script::run(
                &mut self.document,
                std::mem::take(&mut self.pending_scripts),
            );
            self.script_state = Some(state);
            self.script_errors = errors;
            self.script = started.elapsed();
            self.display_list.get_mut().take();
        }
    }

    pub fn click(&mut self, node: dom::NodeId, trusted: bool) -> bool {
        let Some(state) = &mut self.script_state else {
            return false;
        };
        let (prevented, errors) = state.dispatch_click(&mut self.document, node, trusted);
        for error in errors {
            eprintln!("page event: {error}");
        }
        self.display_list.get_mut().take();
        prevented
    }

    pub fn script_errors(&self) -> &[String] {
        &self.script_errors
    }

    pub fn run_due_timers(&mut self) {
        if self
            .script_state
            .as_mut()
            .is_some_and(|state| state.run_due_timers(&mut self.document))
        {
            self.display_list.get_mut().take();
        }
    }

    pub fn next_timer_delay(&self) -> Option<Duration> {
        self.script_state
            .as_ref()
            .and_then(script::ScriptState::next_timer_delay)
    }

    pub fn paint(&self, width: u32, height: u32, scale: f64) -> Result<Frame, String> {
        self.paint_at(width, height, scale, 0.0)
    }

    pub fn paint_at(
        &self,
        width: u32,
        height: u32,
        scale: f64,
        requested_scroll: f64,
    ) -> Result<Frame, String> {
        let pixels = (width as usize).checked_mul(height as usize);
        let count = pixels
            .filter(|&n| n > 0 && n <= MAX_FRAME_PIXELS)
            .ok_or("Frame exceeds the renderer size limit")?;
        if !scale.is_finite() || !(0.25..=8.0).contains(&scale) {
            return Err("Invalid display scale".into());
        }

        let nodes = &self.document.nodes;
        let title = document_title(nodes);

        let viewport = (f64::from(width) / scale, f64::from(height) / scale);
        let mut cache = self.display_list.borrow_mut();
        let (style, layout_time) = if cache.as_ref().is_none_or(|list| list.viewport != viewport) {
            let started = Instant::now();
            let styles = css::compute(nodes, viewport);
            let style = started.elapsed();

            let started = Instant::now();
            let mut layout = Layout::new(nodes, &styles, viewport);
            layout.track_hits = self
                .script_state
                .as_ref()
                .is_some_and(script::ScriptState::has_click_handlers);
            let content_height = layout.block(0, 0.0, 0.0, viewport.0)?.max(viewport.1);
            *cache = Some(DisplayList {
                viewport,
                background: page_background(nodes, &styles),
                content_height,
                paint: layout.paint,
                links: layout.links,
            });
            (style, started.elapsed())
        } else {
            (Duration::ZERO, Duration::ZERO)
        };
        let list = cache.as_ref().expect("layout was just set");
        let scroll_y = if requested_scroll.is_finite() {
            requested_scroll.clamp(0.0, list.content_height - viewport.1)
        } else {
            0.0
        };
        let viewport_bottom = scroll_y + viewport.1;

        let started = Instant::now();
        let mut pixels = vec![0; count * 4];
        let mut hits = Vec::new();
        {
            let canvas = Canvas::new(&mut pixels, width, height, scale)?;
            canvas.fill(0.0, 0.0, viewport.0, viewport.1, list.background);
            for item in &list.paint {
                match item {
                    Paint::Hit {
                        x,
                        y,
                        width,
                        height,
                        element,
                    } => {
                        let left = x.max(0.0);
                        let right = (x + width).min(viewport.0);
                        let top = y.max(scroll_y);
                        let bottom = (y + height).min(viewport_bottom);
                        if right > left && bottom > top && hits.len() < 4096 {
                            hits.push(HitRegion {
                                x: left,
                                y: top - scroll_y,
                                width: right - left,
                                height: bottom - top,
                                element: *element,
                            });
                        }
                    }
                    Paint::Fill {
                        x,
                        y,
                        width,
                        height,
                        color,
                    } if y + height > scroll_y && *y < viewport_bottom => {
                        canvas.fill(*x, *y - scroll_y, *width, *height, *color)
                    }
                    Paint::Line {
                        x,
                        baseline,
                        line,
                        targets,
                    } if *baseline >= scroll_y - 512.0 && *baseline <= viewport_bottom + 512.0 => {
                        canvas.line(*x, *baseline - scroll_y, line);
                        for target in targets {
                            let left = (x + target.left).max(0.0);
                            let right = (x + target.right).min(viewport.0);
                            let top = (baseline + target.top).max(scroll_y);
                            let bottom =
                                (baseline + target.top + target.height).min(viewport_bottom);
                            if right > left && bottom > top && hits.len() < 4096 {
                                hits.push(HitRegion {
                                    x: left,
                                    y: top - scroll_y,
                                    width: right - left,
                                    height: bottom - top,
                                    element: target.element,
                                });
                            }
                        }
                    }
                    Paint::Canvas {
                        x,
                        y,
                        width,
                        height,
                        element,
                    } if y + height > scroll_y && *y < viewport_bottom => {
                        if let Some((w, h, pixels)) = self
                            .script_state
                            .as_ref()
                            .and_then(|s| s.canvas_pixels(*element))
                        {
                            canvas.image((*x, *y - scroll_y, *width, *height), (w, h), &pixels);
                        }
                    }
                    Paint::Vector { x, y, graphic }
                        if y + graphic.height() > scroll_y && *y < viewport_bottom =>
                    {
                        canvas.vector(*x, *y - scroll_y, graphic)
                    }
                    _ => {}
                }
            }
        }
        let links = list
            .links
            .iter()
            .filter_map(|link| {
                let top = link.y.max(scroll_y);
                let bottom = (link.y + link.height).min(viewport_bottom);
                (bottom > top).then(|| Link {
                    x: link.x,
                    y: top - scroll_y,
                    width: link.width,
                    height: bottom - top,
                    href: link.href.clone(),
                })
            })
            .collect();
        let raster = started.elapsed();
        Ok(Frame {
            pixels,
            links,
            hits,
            title,
            scroll_y,
            content_height: list.content_height,
            timings: Timings {
                parse: self.parse,
                script: self.script,
                style,
                layout: layout_time,
                raster,
            },
        })
    }
}

#[cfg(test)]
fn render(body: &[u8], width: u32, height: u32, scale: f64) -> Result<Frame, String> {
    RenderDocument::new(body, false)?.paint(width, height, scale)
}

fn document_title(nodes: &[Node]) -> Option<String> {
    const MAX_TITLE_CHARS: usize = 256;
    let title = html::preorder(nodes, 0)
        .map(|id| &nodes[id])
        .find(|node| node.name() == "title")?;
    let text = title
        .children
        .iter()
        .find_map(|&id| match &nodes[id].kind {
            Kind::Text(text) => Some(text),
            _ => None,
        })?;
    let mut result = String::new();
    let mut count = 0;
    for word in text.split(html::html_space).filter(|word| !word.is_empty()) {
        if count >= MAX_TITLE_CHARS - 1 {
            break;
        }
        if !result.is_empty() {
            result.push(' ');
            count += 1;
        }
        for character in word.chars().take(MAX_TITLE_CHARS - count) {
            result.push(character);
            count += 1;
        }
    }
    (!result.is_empty()).then_some(result)
}

fn page_background(nodes: &[Node], styles: &[Style]) -> u32 {
    ["html", "body"]
        .iter()
        .find_map(|&tag| {
            nodes
                .iter()
                .position(|node| node.name() == tag)
                .and_then(|index| styles[index].background)
                .filter(|color| color & 255 != 0)
        })
        .unwrap_or(0xffffffff)
}

enum Paint {
    Hit {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        element: usize,
    },
    Canvas {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        element: usize,
    },
    Fill {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        color: u32,
    },
    Line {
        x: f64,
        baseline: f64,
        line: Line,
        targets: Vec<InlineHit>,
    },
    Vector {
        x: f64,
        y: f64,
        graphic: svg::Graphic,
    },
}

struct InlineHit {
    left: f64,
    right: f64,
    top: f64,
    height: f64,
    element: usize,
}

struct Layout<'a> {
    nodes: &'a [Node],
    styles: &'a [Style],
    viewport: (f64, f64),
    paint: Vec<Paint>,
    hrefs: Vec<&'a str>,
    links: Vec<Link>,
    track_hits: bool,
}

struct Flow {
    x: f64,
    y: f64,
    width: f64,
    trailing_margin: Option<f64>,
    inline: Inline,
    text: TextStyle,
}

impl Flow {
    fn advance_margin(&mut self) {
        self.y += self.trailing_margin.take().unwrap_or(0.0);
    }
}

#[derive(Default)]
struct Inline {
    runs: Vec<Run>,
    space: Option<(TextStyle, Option<usize>, Option<usize>)>,
}

struct Run {
    text: String,
    style: TextStyle,
    link: Option<usize>,
    element: Option<usize>,
}

impl Inline {
    fn push(&mut self, text: &str, style: TextStyle, link: Option<usize>, element: Option<usize>) {
        if let Some(last) = self
            .runs
            .last_mut()
            .filter(|last| last.style == style && last.link == link && last.element == element)
        {
            last.text.push_str(text);
        } else {
            self.runs.push(Run {
                text: text.to_owned(),
                style,
                link,
                element,
            });
        }
    }

    fn append(
        &mut self,
        text: &str,
        style: TextStyle,
        link: Option<usize>,
        element: Option<usize>,
    ) {
        let mut start = None;
        for (index, character) in text.char_indices() {
            if html::html_space(character) {
                if let Some(start) = start.take() {
                    self.push(&text[start..index], style, link, element);
                }
                if !self.runs.is_empty() {
                    self.space.get_or_insert((style, link, element));
                }
            } else if start.is_none() {
                if let Some((style, link, element)) = self.space.take() {
                    self.push(" ", style, link, element);
                }
                start = Some(index);
            }
        }
        if let Some(start) = start {
            self.push(&text[start..], style, link, element);
        }
    }
}

impl<'a> Layout<'a> {
    fn new(nodes: &'a [Node], styles: &'a [Style], viewport: (f64, f64)) -> Self {
        Self {
            nodes,
            styles,
            viewport,
            paint: Vec::new(),
            hrefs: Vec::new(),
            links: Vec::new(),
            track_hits: false,
        }
    }

    fn length(&self, value: Length, box_width: f64, style: Style) -> Option<f64> {
        value.resolve(box_width, style.text.size, self.viewport)
    }

    fn block(&mut self, index: usize, x: f64, y: f64, available: f64) -> Result<f64, String> {
        self.block_with_link(index, x, y, available, None)
    }

    fn block_with_link(
        &mut self,
        index: usize,
        x: f64,
        y: f64,
        available: f64,
        inherited_link: Option<usize>,
    ) -> Result<f64, String> {
        let style = self.styles[index];
        let resolve = |value| self.length(value, available, style).unwrap_or(0.0);
        let padding = style.padding.map(|v| resolve(v).max(0.0));
        let [_, right, _, left] = padding;
        let [_, mr, _, ml] = style
            .margin
            .map(|value| self.length(value, available, style));
        let auto_width = available - ml.unwrap_or(0.0) - mr.unwrap_or(0.0) - left - right;
        let mut preferred_width = self.length(style.width, available, style);
        if preferred_width.is_none() && self.nodes[index].name() == "button" {
            preferred_width = Some(self.intrinsic_width(index)?.min(auto_width.max(0.0)));
        }
        let preferred_height = self.definite(style.height, None, style);
        let (preferred_width, preferred_height) =
            self.preferred_media_size(index, preferred_width, preferred_height, available);
        let width = self
            .limits(style.min_width, style.max_width, Some(available), style)
            .clamp(preferred_width.unwrap_or(auto_width));
        let unused = available - (width + left + right + ml.unwrap_or(0.0) + mr.unwrap_or(0.0));
        let x = x + ml.unwrap_or_else(|| {
            if mr.is_none() {
                unused.max(0.0) / 2.0
            } else {
                unused.max(0.0)
            }
        });
        let area = flex::BoxArea {
            x,
            y,
            width,
            height: preferred_height,
            padding,
            height_limits: self.limits(style.min_height, style.max_height, None, style),
        };
        self.box_contents(index, area, inherited_link)
    }

    fn flow(&mut self, index: usize, flow: &mut Flow, link: Option<usize>) -> Result<(), String> {
        let style = self.styles[index];
        if style.display == Display::None {
            return Ok(());
        }
        if matches!(style.display, Display::Block | Display::Flex)
            || matches!(self.nodes[index].name(), "svg" | "canvas" | "button")
        {
            self.flush(flow)?;
            let top = self
                .length(style.margin[0], flow.width, style)
                .unwrap_or(0.0);
            flow.y += flow
                .trailing_margin
                .take()
                .map_or(top, |bottom| collapse(bottom, top));
            flow.y = self.block_with_link(index, flow.x, flow.y, flow.width, link)?;
            flow.trailing_margin = self.length(style.margin[2], flow.width, style);
            return Ok(());
        }
        let node = &self.nodes[index];
        if let Kind::Text(text) = &node.kind {
            let element = if self.track_hits { node.parent } else { None };
            flow.inline.append(text, style.text, link, element);
            return Ok(());
        }
        if node.name() == "br" {
            if flow.inline.runs.is_empty() {
                flow.advance_margin();
                flow.y += style.text.line_height.unwrap_or(style.text.size * 1.2);
            } else {
                self.flush(flow)?;
            }
            return Ok(());
        }
        let link = self.href_for(index, link);
        for &child in &node.children {
            self.flow(child, flow, link)?;
        }
        Ok(())
    }

    fn flush(&mut self, flow: &mut Flow) -> Result<(), String> {
        flow.inline.space = None;
        if flow.inline.runs.is_empty() {
            return Ok(());
        }
        flow.advance_margin();
        let runs = std::mem::take(&mut flow.inline.runs);
        if flow.width <= 0.0 {
            return Ok(());
        }
        let (native_runs, spans, elements, length) = text_runs(&runs);
        let text = Paragraph::new(&native_runs)?;
        let mut start = 0;
        let mut link_index = 0;
        let mut element_index = 0;
        while start < length {
            if self.paint.len() >= MAX_PAINT_ITEMS {
                return Err("Document contains too many painted items".into());
            }
            let (line, metrics) = text.break_line(start, length, flow.width)?;
            let glyph_height = metrics.ascent + metrics.descent;
            let line_height = flow
                .text
                .line_height
                .unwrap_or(glyph_height + metrics.leading.max(0.0))
                .max(1.0);
            let baseline = flow.y + metrics.ascent + (line_height - glyph_height) / 2.0;
            let extra_width = (flow.width - metrics.width).max(0.0);
            let x = flow.x
                + match flow.text.align {
                    TextAlign::Start => 0.0,
                    TextAlign::Center => extra_width / 2.0,
                    TextAlign::End => extra_width,
                };
            for &(left, right, id) in &spans[link_index..] {
                if left >= metrics.next {
                    break;
                }
                if right > start {
                    let x1 = line.offset(left.max(start));
                    let x2 = line.offset(right.min(metrics.next));
                    self.link(x + x1.min(x2), x + x1.max(x2), flow.y, line_height, id);
                }
                if right <= metrics.next {
                    link_index += 1;
                }
            }
            let mut targets = Vec::new();
            for &(left, right, element) in &elements[element_index..] {
                if left >= metrics.next {
                    break;
                }
                if right > start {
                    let x1 = line.offset(left.max(start));
                    let x2 = line.offset(right.min(metrics.next));
                    targets.push(InlineHit {
                        left: x1.min(x2),
                        right: x1.max(x2),
                        top: flow.y - baseline,
                        height: line_height,
                        element,
                    });
                }
                if right <= metrics.next {
                    element_index += 1;
                }
            }
            start = metrics.next;
            self.paint.push(Paint::Line {
                x,
                baseline,
                line,
                targets,
            });
            flow.y += line_height;
        }
        Ok(())
    }

    fn link(&mut self, left: f64, right: f64, top: f64, height: f64, id: usize) {
        let x = left.max(0.0);
        let y = top.max(0.0);
        let width = right.min(self.viewport.0) - x;
        let height = top + height - y;
        if width > 0.0 && height > 0.0 {
            self.links.push(Link {
                x,
                y,
                width,
                height,
                href: self.hrefs[id].to_owned(),
            });
        }
    }
}

fn collapse(a: f64, b: f64) -> f64 {
    a.max(b).max(0.0) + a.min(b).min(0.0)
}

type Span = (usize, usize, usize);

fn add_span(spans: &mut Vec<Span>, id: Option<usize>, start: usize, end: usize) {
    if let Some(id) = id {
        if let Some(last) = spans
            .last_mut()
            .filter(|last| last.1 == start && last.2 == id)
        {
            last.1 = end;
        } else {
            spans.push((start, end, id));
        }
    }
}

fn text_runs(runs: &[Run]) -> (Vec<NativeRun>, Vec<Span>, Vec<Span>, usize) {
    let mut native = Vec::with_capacity(runs.len());
    let mut spans = Vec::new();
    let mut elements = Vec::new();
    let mut start = 0;
    for run in runs {
        native.push(NativeRun {
            text: run.text.as_ptr(),
            length: run.text.len(),
            size: run.style.size,
            color: run.style.color,
            flags: run.style.flags,
        });
        let length = if run.text.is_ascii() {
            run.text.len()
        } else {
            run.text.encode_utf16().count()
        };
        let end = start + length;
        add_span(&mut spans, run.link, start, end);
        add_span(&mut elements, run.element, start, end);
        start = end;
    }
    (native, spans, elements, start)
}

#[repr(C)]
struct NativeRun {
    text: *const u8,
    length: usize,
    size: f64,
    color: u32,
    flags: u32,
}

#[repr(C)]
#[derive(Default)]
struct LineMetrics {
    ascent: f64,
    descent: f64,
    leading: f64,
    width: f64,
    next: usize,
}

unsafe extern "C" {
    fn gust_canvas_new(pixels: *mut u8, width: usize, height: usize, scale: f64) -> *mut c_void;
    fn gust_canvas_drop(canvas: *mut c_void);
    fn gust_canvas_fill(canvas: *mut c_void, x: f64, y: f64, w: f64, h: f64, color: u32);
    fn gust_canvas_image(
        canvas: *mut c_void,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        pixel_width: u32,
        pixel_height: u32,
        pixels: *const u8,
    );
    fn gust_canvas_line(canvas: *mut c_void, line: *mut c_void, x: f64, baseline: f64);
    fn gust_text_new(runs: *const NativeRun, count: usize) -> *mut c_void;
    fn gust_text_line(
        text: *mut c_void,
        start: usize,
        end: usize,
        width: f64,
        metrics: *mut LineMetrics,
    ) -> *mut c_void;
    fn gust_line_offset(line: *mut c_void, offset: usize) -> f64;
    fn gust_text_drop(text: *mut c_void);
    fn gust_line_drop(line: *mut c_void);
}

struct Canvas<'a> {
    handle: NonNull<c_void>,
    _pixels: &'a mut [u8],
}

impl<'a> Canvas<'a> {
    fn new(pixels: &'a mut [u8], width: u32, height: u32, scale: f64) -> Result<Self, String> {
        // The canvas borrows the whole pixel allocation until the native context is released.
        let handle =
            unsafe { gust_canvas_new(pixels.as_mut_ptr(), width as usize, height as usize, scale) };
        Ok(Self {
            handle: NonNull::new(handle).ok_or("Core Graphics could not create a frame")?,
            _pixels: pixels,
        })
    }

    fn fill(&self, x: f64, y: f64, width: f64, height: f64, color: u32) {
        unsafe { gust_canvas_fill(self.handle.as_ptr(), x, y, width, height, color) };
    }

    fn image(&self, rect: (f64, f64, f64, f64), size: (u32, u32), pixels: &[u8]) {
        let (x, y, width, height) = rect;
        let (w, h) = size;
        unsafe {
            gust_canvas_image(
                self.handle.as_ptr(),
                x,
                y,
                width,
                height,
                w,
                h,
                pixels.as_ptr(),
            )
        };
    }

    fn line(&self, x: f64, baseline: f64, line: &Line) {
        unsafe { gust_canvas_line(self.handle.as_ptr(), line.0.as_ptr(), x, baseline) };
    }

    fn vector(&self, x: f64, y: f64, graphic: &svg::Graphic) {
        graphic.paint(self.handle, x, y);
    }
}

impl Drop for Canvas<'_> {
    fn drop(&mut self) {
        unsafe { gust_canvas_drop(self.handle.as_ptr()) };
    }
}

struct Paragraph(NonNull<c_void>);

impl Paragraph {
    fn new(runs: &[NativeRun]) -> Result<Self, String> {
        // Core Text copies each UTF-8 run before returning the typesetter.
        let pointer = unsafe { gust_text_new(runs.as_ptr(), runs.len()) };
        Ok(Self(
            NonNull::new(pointer).ok_or("Core Text could not shape the text")?,
        ))
    }

    fn break_line(
        &self,
        start: usize,
        end: usize,
        width: f64,
    ) -> Result<(Line, LineMetrics), String> {
        let mut metrics = LineMetrics::default();
        let pointer = unsafe { gust_text_line(self.0.as_ptr(), start, end, width, &mut metrics) };
        let line = Line(NonNull::new(pointer).ok_or("Core Text could not break the line")?);
        if metrics.next <= start || metrics.next > end {
            return Err("Core Text returned an invalid line range".into());
        }
        Ok((line, metrics))
    }
}

impl Drop for Paragraph {
    fn drop(&mut self) {
        unsafe { gust_text_drop(self.0.as_ptr()) };
    }
}

struct Line(NonNull<c_void>);

impl Line {
    fn offset(&self, offset: usize) -> f64 {
        unsafe { gust_line_offset(self.0.as_ptr(), offset) }
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        unsafe { gust_line_drop(self.0.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_box_paints_and_receives_clicks_outside_text_in_flex() {
        let page = br#"<body style='margin:0'><div style='display:flex;justify-content:end;width:200px'>
        <button id='b' style='width:100px;height:60px;background:red'>OK</button></div><script>
        document.body.addEventListener('click', () => { document.getElementById('b').style.background = 'blue'; });
        </script></body>"#;
        let mut doc = RenderDocument::new(page, true).unwrap();
        assert!(doc.script_errors().is_empty(), "{:?}", doc.script_errors());
        let frame = doc.paint(200, 100, 1.0).unwrap();
        assert_eq!(
            &frame.pixels[(50 * 200 + 190) * 4..][..4],
            &[0, 0, 255, 255]
        );
        let hit = frame
            .hits
            .iter()
            .rev()
            .find(|hit| {
                190.0 >= hit.x
                    && 190.0 < hit.x + hit.width
                    && 50.0 >= hit.y
                    && 50.0 < hit.y + hit.height
            })
            .unwrap();
        doc.click(hit.element, true);
        let updated = doc.paint(200, 100, 1.0).unwrap();
        assert_eq!(
            &updated.pixels[(50 * 200 + 190) * 4..][..4],
            &[255, 0, 0, 255]
        );
    }

    #[test]
    fn webgl_canvas_clear_composites_and_keeps_context_across_scripts() {
        let page = br#"<body style='margin:0;background:#ffffff'><canvas id='c' width='4' height='3' style='width:8px;height:6px'></canvas><script>
        let c = document.getElementById('c');
        let gl = c.getContext('webgl');
        gl.clearColor(1, 0, 0, 0.5);
        gl.clear(gl.COLOR_BUFFER_BIT);
        </script></body>"#;
        let document = RenderDocument::new(page, true).unwrap();
        assert!(
            document.script_errors().is_empty(),
            "{:?}",
            document.script_errors()
        );
        let frame = document.paint(16, 12, 1.0).unwrap();
        let pixel = &frame.pixels[(2 * 16 + 2) * 4..][..4];
        assert!(pixel[0] >= 125 && pixel[0] <= 128, "{pixel:?}");
        assert!(pixel[1] >= 125 && pixel[1] <= 128, "{pixel:?}");
        assert_eq!(pixel[2], 255);
        assert_eq!(pixel[3], 255);
        assert_eq!(
            &frame.pixels[(8 * 16 + 8) * 4..][..4],
            &[255, 255, 255, 255]
        );
    }

    #[test]
    fn paints_markup_in_viewport_and_preserves_word_wrapped_links() {
        let document = br#"
            <style>
                body { margin: 0; padding: 8px; background: #abc; font: 16px/1.5 system-ui; }
                p { margin: 0; text-align: center; }
                a:link { color: #123456; }
            </style>
            <body><p><a href="/field?a=1&amp;b=2">A winding riverside path</a></p>
        "#;
        let wide = render(document, 320, 160, 1.0).unwrap();
        let narrow = render(document, 140, 320, 2.0).unwrap();
        let background = [0xcc, 0xbb, 0xaa, 0xff];

        assert_eq!(wide.pixels.len(), 320 * 160 * 4);
        assert_eq!(&wide.pixels[..4], &background);
        assert!(wide
            .pixels
            .chunks_exact(4)
            .skip(8 * 320)
            .take(40 * 320)
            .any(|pixel| pixel != background));
        assert!(wide
            .pixels
            .chunks_exact(4)
            .skip(70 * 320)
            .all(|pixel| pixel == background));

        let [link] = &wide.links[..] else {
            panic!("expected a single link rectangle on the wide page");
        };
        assert_eq!(link.href, "/field?a=1&b=2");
        assert!(link.x > 8.0 && link.y < 40.0);
        assert!(narrow.links.len() > 1);
        assert!(narrow.links.iter().all(|link| link.x >= 0.0
            && link.x + link.width <= 70.0
            && link.href == "/field?a=1&b=2"));
    }

    #[test]
    fn hides_raw_script_and_head_content() {
        let document = br#"
            <head><title>  Example &amp;
            Domain  </title></head>
            <body style="margin:0"><script>let fake = "<a href='fake'>wrong</a>";</script>
            <p style="margin:0"><a href="real">One visible link</a></p></body>
        "#;
        let frame = render(document, 220, 70, 1.0).unwrap();
        assert_eq!(frame.title.as_deref(), Some("Example & Domain"));
        let [link] = &frame.links[..] else {
            panic!("only the body link should have a hit region");
        };
        assert_eq!(link.href, "real");
        assert_eq!(link.x, 0.0);
        assert_eq!(link.y, 0.0);
    }

    #[test]
    fn tiny_viewports_and_non_ascii_text_remain_renderable() {
        let document = r#"<body style="margin:0"><a href="page">🏔️ café 中文</a></body>"#;
        let frame = render(document.as_bytes(), 3, 220, 1.0).unwrap();
        assert_eq!(frame.pixels.len(), 3 * 220 * 4);
        assert!(frame.links.iter().all(|link| link.x + link.width <= 3.0));
        assert!(render(document.as_bytes(), 0, 220, 1.0).is_err());
        assert!(render(document.as_bytes(), 3, 220, f64::NAN).is_err());
    }

    #[test]
    fn scrolls_to_content_below_the_fold_without_laying_it_out_again() {
        let page = format!(
            "<body style='margin:0'>{}<p><a href='/end'>End</a></p></body>",
            "<p>Paragraph</p>".repeat(30)
        );
        let document = RenderDocument::new(page.as_bytes(), false).unwrap();
        let top = document.paint_at(300, 100, 1.0, 0.0).unwrap();
        assert!(top.links.is_empty());
        assert!(top.content_height > 500.0);
        let bottom = document.paint_at(300, 100, 1.0, f64::MAX).unwrap();
        let [link] = &bottom.links[..] else {
            panic!("end link not visible")
        };
        assert_eq!(link.href, "/end");
        assert_eq!(bottom.scroll_y, top.content_height - 100.0);
        assert!(link.y >= 0.0 && link.y + link.height <= 100.0);
        assert_eq!(bottom.timings.layout, Duration::ZERO);
        assert_eq!(bottom.timings.style, Duration::ZERO);
    }

    #[test]
    fn caps_the_title_without_splitting_unicode() {
        let document = format!("<title>{}</title>", "字".repeat(300));
        let frame = render(document.as_bytes(), 3, 3, 1.0).unwrap();
        assert_eq!(frame.title.unwrap(), "字".repeat(256));
    }
}
