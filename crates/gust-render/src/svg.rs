use std::collections::HashMap;
use std::ffi::c_void;

use super::css::{self, Display, Style};
use super::html::{self, Node};

const MAX_VISITS: usize = 8_192;
const MAX_SEGMENTS: usize = 16_384;
const MAX_REFERENCE_DEPTH: usize = 24;
const MAX_COORDINATE: f64 = 1_000_000.0;

#[derive(Clone, Copy)]
pub(super) struct Size {
    pub width: f64,
    pub height: f64,
}

pub(super) fn size(
    node: &Node,
    width: Option<f64>,
    height: Option<f64>,
    available_width: f64,
) -> Size {
    let width = width.or_else(|| dimension(node.attribute("width")?, Some(available_width)));
    let height = height.or_else(|| dimension(node.attribute("height")?, None));
    let aspect = view_box(node).map(|[_, _, width, height]| width / height);
    let w = width.or_else(|| Some(height? * aspect?)).unwrap_or(300.0);
    let h = height.or_else(|| Some(width? / aspect?)).unwrap_or(150.0);
    Size {
        width: w.clamp(0.0, MAX_COORDINATE),
        height: h.clamp(0.0, MAX_COORDINATE),
    }
}

fn dimension(input: &str, basis: Option<f64>) -> Option<f64> {
    let input = input.trim();
    if let Some(percent) = input.strip_suffix('%') {
        let value = scalar(percent)?;
        return Some(value * basis? / 100.0);
    }
    scalar(input.strip_suffix("px").unwrap_or(input))
}

fn view_box(node: &Node) -> Option<[f64; 4]> {
    let mut numbers = Numbers::new(node.attribute_ignore_ascii_case("viewBox")?);
    let values = numbers.array::<4>()?;
    (numbers.at_end() && values[2] > 0.0 && values[3] > 0.0).then_some(values)
}

pub(super) struct Graphic {
    size: Size,
    opacity: f64,
    paths: Vec<Path>,
}

struct Path {
    matrix: Matrix,
    segments: Vec<Segment>,
    style: NativeStyle,
}

#[derive(Clone, Copy)]
struct Matrix([f64; 6]);

impl Matrix {
    const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    fn translate(x: f64, y: f64) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, x, y])
    }

    fn scale(x: f64, y: f64) -> Self {
        Self([x, 0.0, 0.0, y, 0.0, 0.0])
    }

    fn rotate(degrees: f64) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self([cos, sin, -sin, cos, 0.0, 0.0])
    }

    fn multiply(self, other: Self) -> Self {
        let [a, b, c, d, e, f] = self.0;
        let [g, h, i, j, k, l] = other.0;
        Self([
            a * g + c * h,
            b * g + d * h,
            a * i + c * j,
            b * i + d * j,
            a * k + c * l + e,
            b * k + d * l + f,
        ])
    }

    fn valid(self) -> bool {
        self.0
            .iter()
            .all(|value| value.abs() <= 100.0 * MAX_COORDINATE)
    }
}

fn viewport_matrix(node: &Node, size: Size) -> Matrix {
    let Some([x, y, width, height]) = view_box(node) else {
        return Matrix::IDENTITY;
    };
    let sx = size.width / width;
    let sy = size.height / height;
    let mut settings = node
        .attribute_ignore_ascii_case("preserveAspectRatio")
        .unwrap_or("")
        .split_ascii_whitespace();
    let align = settings.next().unwrap_or("xMidYMid");
    if align == "none" {
        return Matrix::scale(sx, sy).multiply(Matrix::translate(-x, -y));
    }
    let scale = if settings.next() == Some("slice") {
        sx.max(sy)
    } else {
        sx.min(sy)
    };
    let horizontal = if align.starts_with("xMin") {
        0.0
    } else if align.starts_with("xMax") {
        1.0
    } else {
        0.5
    };
    let vertical = if align.ends_with("YMin") {
        0.0
    } else if align.ends_with("YMax") {
        1.0
    } else {
        0.5
    };
    let left = (size.width - width * scale) * horizontal - x * scale;
    let top = (size.height - height * scale) * vertical - y * scale;
    Matrix::translate(left, top).multiply(Matrix::scale(scale, scale))
}

fn transform(mut input: &str) -> Option<Matrix> {
    let mut matrix = Matrix::IDENTITY;
    loop {
        input = input.trim_start_matches(separator);
        if input.is_empty() {
            return Some(matrix);
        }
        let (operation, tail) = input.split_once('(')?;
        let (args, rest) = tail.split_once(')')?;
        input = rest;
        let mut numbers = Numbers::new(args);
        let mut values = [0.0; 6];
        let mut length = 0;
        while length < values.len() && !numbers.at_end() {
            values[length] = numbers.next()?;
            length += 1;
        }
        if !numbers.at_end() {
            return None;
        }
        let component = match (operation.trim_end(), &values[..length]) {
            ("matrix", &[a, b, c, d, e, f]) => Matrix([a, b, c, d, e, f]),
            ("translate", &[x]) => Matrix::translate(x, 0.0),
            ("translate", &[x, y]) => Matrix::translate(x, y),
            ("scale", &[x]) => Matrix::scale(x, x),
            ("scale", &[x, y]) => Matrix::scale(x, y),
            ("rotate", &[angle]) => Matrix::rotate(angle),
            ("rotate", &[angle, x, y]) => Matrix::translate(x, y)
                .multiply(Matrix::rotate(angle))
                .multiply(Matrix::translate(-x, -y)),
            ("skewX", &[degrees]) => Matrix([1.0, 0.0, degrees.to_radians().tan(), 1.0, 0.0, 0.0]),
            ("skewY", &[degrees]) => Matrix([1.0, degrees.to_radians().tan(), 0.0, 1.0, 0.0, 0.0]),
            _ => return None,
        };
        matrix = matrix.multiply(component);
        if !matrix.valid() {
            return None;
        }
    }
}

fn separator(character: char) -> bool {
    html::html_space(character) || character == ','
}

struct Numbers<'a> {
    input: &'a str,
}

impl<'a> Numbers<'a> {
    fn new(input: &'a str) -> Self {
        Self { input }
    }

    fn trim(&mut self) {
        self.input = self.input.trim_start_matches(separator);
    }

    fn at_end(&mut self) -> bool {
        self.trim();
        self.input.is_empty()
    }

    fn next(&mut self) -> Option<f64> {
        self.trim();
        let bytes = self.input.as_bytes();
        let mut end = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
        let start = end;
        while bytes.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
        let integer_digits = end - start;
        if bytes.get(end) == Some(&b'.') {
            end += 1;
            let fractional_start = end;
            while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
            if end == fractional_start && integer_digits == 0 {
                return None;
            }
        } else if integer_digits == 0 {
            return None;
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            end += 1;
            end += usize::from(matches!(bytes.get(end), Some(b'+' | b'-')));
            let exponent_start = end;
            while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
            if end == exponent_start {
                return None;
            }
        }
        let number = self.input[..end].parse::<f64>().ok()?;
        self.input = &self.input[end..];
        (number.abs() <= MAX_COORDINATE).then_some(number)
    }

    fn array<const N: usize>(&mut self) -> Option<[f64; N]> {
        let mut values = [0.0; N];
        for value in &mut values {
            *value = self.next()?;
        }
        Some(values)
    }
}

fn scalar(input: &str) -> Option<f64> {
    let mut numbers = Numbers::new(input);
    let value = numbers.next()?;
    numbers.at_end().then_some(value)
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum SegmentKind {
    Move = 0,
    Line = 1,
    Quad = 2,
    Cubic = 3,
    Close = 4,
    Rect = 5,
    Ellipse = 6,
    RoundedRect = 7,
}

#[repr(C)]
struct Segment {
    kind: SegmentKind,
    points: [f64; 6],
}

fn segment<const N: usize>(kind: SegmentKind, input: [f64; N]) -> Segment {
    let mut points = [0.0; 6];
    points[..N].copy_from_slice(&input);
    Segment { kind, points }
}

type Point = [f64; 2];

fn point(numbers: &mut Numbers<'_>, offset: Point) -> Option<Point> {
    let [x, y] = numbers.array()?;
    Some([x + offset[0], y + offset[1]])
}

fn reflected(previous: Option<Point>, current: Point) -> Point {
    previous.map_or(current, |control| {
        [2.0 * current[0] - control[0], 2.0 * current[1] - control[1]]
    })
}

fn path_data(input: &str, limit: usize) -> Vec<Segment> {
    let mut numbers = Numbers::new(input);
    let mut segments = Vec::new();
    let mut current = [0.0, 0.0];
    let mut start = current;
    let mut command = b' ';
    let (mut quadratic, mut cubic) = (None, None);
    while segments.len() < limit && !numbers.at_end() {
        if let Some(&next) = numbers
            .input
            .as_bytes()
            .first()
            .filter(|byte| byte.is_ascii_alphabetic())
        {
            command = next;
            numbers.input = &numbers.input[1..];
        }
        let operation = command.to_ascii_uppercase();
        if segments.is_empty() && operation != b'M' {
            break;
        }
        let offset = if operation == command {
            [0.0, 0.0]
        } else {
            current
        };
        let Some(drawn) = path_segment(
            &mut numbers,
            operation,
            offset,
            &mut current,
            start,
            quadratic,
            cubic,
        ) else {
            break;
        };
        quadratic = (drawn.kind == SegmentKind::Quad).then_some([drawn.points[0], drawn.points[1]]);
        cubic = (drawn.kind == SegmentKind::Cubic).then_some([drawn.points[2], drawn.points[3]]);
        if operation == b'M' {
            start = current;
            command = if command == b'M' { b'L' } else { b'l' };
        } else if operation == b'Z' {
            command = b' ';
        }
        segments.push(drawn);
    }
    segments
}

fn path_segment(
    numbers: &mut Numbers<'_>,
    operation: u8,
    offset: Point,
    current: &mut Point,
    start: Point,
    quadratic: Option<Point>,
    cubic: Option<Point>,
) -> Option<Segment> {
    match operation {
        b'M' | b'L' => {
            *current = point(numbers, offset)?;
            Some(segment(
                if operation == b'M' {
                    SegmentKind::Move
                } else {
                    SegmentKind::Line
                },
                *current,
            ))
        }
        b'H' | b'V' => {
            let axis = usize::from(operation == b'V');
            current[axis] = numbers.next()? + offset[axis];
            Some(segment(SegmentKind::Line, *current))
        }
        b'Q' | b'T' => {
            let [x, y] = if operation == b'Q' {
                point(numbers, offset)?
            } else {
                reflected(quadratic, *current)
            };
            *current = point(numbers, offset)?;
            Some(segment(SegmentKind::Quad, [x, y, current[0], current[1]]))
        }
        b'C' | b'S' => {
            let [x1, y1] = if operation == b'C' {
                point(numbers, offset)?
            } else {
                reflected(cubic, *current)
            };
            let [x2, y2] = point(numbers, offset)?;
            *current = point(numbers, offset)?;
            Some(segment(
                SegmentKind::Cubic,
                [x1, y1, x2, y2, current[0], current[1]],
            ))
        }
        b'Z' => {
            *current = start;
            Some(segment(SegmentKind::Close, []))
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum PaintColor {
    Rgba(u32),
    CurrentColor,
}

impl PaintColor {
    fn parse(value: &str) -> Option<Self> {
        let value = value.trim().to_ascii_lowercase();
        match value.as_str() {
            "none" => Some(Self::Rgba(0)),
            "currentcolor" => Some(Self::CurrentColor),
            value if value.starts_with("url(") => Some(Self::Rgba(0)),
            value => css::color(value).map(Self::Rgba),
        }
    }

    fn resolve(self, current_color: u32, opacity: f64) -> u32 {
        let color = match self {
            Self::Rgba(color) => color,
            Self::CurrentColor => current_color,
        };
        (color & !255) | (f64::from(color & 255) * opacity).round() as u32
    }
}

#[derive(Clone, Copy)]
struct PathStyle {
    fill: PaintColor,
    stroke: PaintColor,
    fill_opacity: f64,
    stroke_opacity: f64,
    width: f64,
    join: u32,
    cap: u32,
    even_odd: bool,
}

impl Default for PathStyle {
    fn default() -> Self {
        Self {
            fill: PaintColor::Rgba(0x000000ff),
            stroke: PaintColor::Rgba(0),
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
            width: 1.0,
            join: 0,
            cap: 0,
            even_odd: false,
        }
    }
}

impl PathStyle {
    fn on_node(mut self, node: &Node) -> Self {
        let mut apply = |name: &str, value: &str| match name {
            "fill" => self.fill = PaintColor::parse(value).unwrap_or(self.fill),
            "stroke" => self.stroke = PaintColor::parse(value).unwrap_or(self.stroke),
            "stroke-width" => {
                self.width = dimension(value, None)
                    .filter(|&width| width >= 0.0)
                    .unwrap_or(self.width);
            }
            "fill-opacity" => self.fill_opacity = css::opacity(value).unwrap_or(self.fill_opacity),
            "stroke-opacity" => {
                self.stroke_opacity = css::opacity(value).unwrap_or(self.stroke_opacity);
            }
            "stroke-linejoin" => {
                self.join = match value {
                    "miter" => 0,
                    "round" => 1,
                    "bevel" => 2,
                    _ => self.join,
                };
            }
            "stroke-linecap" => {
                self.cap = match value {
                    "butt" => 0,
                    "round" => 1,
                    "square" => 2,
                    _ => self.cap,
                };
            }
            "fill-rule" => {
                self.even_odd = match value {
                    "nonzero" => false,
                    "evenodd" => true,
                    _ => self.even_odd,
                };
            }
            _ => {}
        };
        if let html::Kind::Element { attributes, .. } = &node.kind {
            for (name, value) in attributes {
                apply(name, value.trim());
            }
        }
        if let Some(inline) = node.attribute("style") {
            for (name, value) in inline
                .split(';')
                .filter_map(|declaration| declaration.split_once(':'))
            {
                apply(name.trim(), value.trim());
            }
        }
        self
    }

    fn native(self, current_color: u32, opacity: f64) -> NativeStyle {
        NativeStyle {
            fill: self
                .fill
                .resolve(current_color, self.fill_opacity * opacity),
            stroke: self
                .stroke
                .resolve(current_color, self.stroke_opacity * opacity),
            join: self.join,
            cap: self.cap,
            even_odd: u32::from(self.even_odd),
            stroke_width: self.width,
        }
    }
}

#[repr(C)]
struct NativeStyle {
    fill: u32,
    stroke: u32,
    join: u32,
    cap: u32,
    even_odd: u32,
    stroke_width: f64,
}

fn shape(node: &Node, limit: usize) -> Vec<Segment> {
    let property = |name| {
        node.attribute(name)
            .and_then(|value| dimension(value, None))
    };
    let number = |name| property(name).unwrap_or(0.0);
    match node.name() {
        "path" => path_data(node.attribute("d").unwrap_or(""), limit),
        "rect" => {
            let [x, y, width, height] = ["x", "y", "width", "height"].map(number);
            if width <= 0.0 || height <= 0.0 {
                return Vec::new();
            }
            let rx = property("rx")
                .or_else(|| property("ry"))
                .unwrap_or(0.0)
                .clamp(0.0, width / 2.0);
            let ry = property("ry")
                .or_else(|| property("rx"))
                .unwrap_or(0.0)
                .clamp(0.0, height / 2.0);
            if rx == 0.0 || ry == 0.0 {
                vec![segment(SegmentKind::Rect, [x, y, width, height])]
            } else {
                vec![segment(
                    SegmentKind::RoundedRect,
                    [x, y, width, height, rx, ry],
                )]
            }
        }
        "circle" | "ellipse" => {
            let (rx, ry) = if node.name() == "circle" {
                let radius = number("r");
                (radius, radius)
            } else {
                let rx = property("rx");
                let ry = property("ry");
                (rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0))
            };
            if rx <= 0.0 || ry <= 0.0 {
                return Vec::new();
            }
            let [x, y] = ["cx", "cy"].map(number);
            vec![segment(
                SegmentKind::Ellipse,
                [x - rx, y - ry, 2.0 * rx, 2.0 * ry],
            )]
        }
        "line" if limit >= 2 => vec![
            segment(SegmentKind::Move, ["x1", "y1"].map(number)),
            segment(SegmentKind::Line, ["x2", "y2"].map(number)),
        ],
        "polyline" | "polygon" => {
            let mut numbers = Numbers::new(node.attribute("points").unwrap_or(""));
            let close = usize::from(node.name() == "polygon");
            let mut points = Vec::new();
            while points.len() < limit.saturating_sub(close) {
                let Some(point) = numbers.array::<2>() else {
                    break;
                };
                points.push(segment(
                    if points.is_empty() {
                        SegmentKind::Move
                    } else {
                        SegmentKind::Line
                    },
                    point,
                ));
            }
            if close > 0 && !points.is_empty() {
                points.push(segment(SegmentKind::Close, []));
            }
            points
        }
        _ => Vec::new(),
    }
}

struct Collector<'a> {
    nodes: &'a [Node],
    styles: &'a [Style],
    ids: HashMap<&'a str, usize>,
    references: Vec<usize>,
    indexed_document: bool,
    paths: Vec<Path>,
    visits_left: usize,
    segments_left: usize,
}

impl Collector<'_> {
    fn resolve_reference(&mut self, id: &str) -> Option<usize> {
        if !self.ids.contains_key(id) && !self.indexed_document {
            self.indexed_document = true;
            for index in html::preorder(self.nodes, 0).take(MAX_VISITS) {
                if let Some(name) = self.nodes[index].attribute("id") {
                    let mut parent = self.nodes[index].parent;
                    while let Some(ancestor) = parent {
                        if self.nodes[ancestor].name() == "svg" {
                            self.ids.entry(name).or_insert(index);
                            break;
                        }
                        parent = self.nodes[ancestor].parent;
                    }
                }
            }
        }
        self.ids.get(id).copied()
    }

    fn visit(
        &mut self,
        index: usize,
        matrix: Matrix,
        inherited: PathStyle,
        opacity: f64,
        current_color: u32,
    ) {
        if self.visits_left == 0 || self.segments_left == 0 {
            return;
        }
        self.visits_left -= 1;
        let node = &self.nodes[index];
        let computed = self.styles[index];
        let current_color = element_color(node, computed, current_color);
        let opacity = opacity * computed.opacity;
        if computed.display == Display::None || opacity == 0.0 {
            return;
        }
        let matrix = matrix.multiply(
            node.attribute("transform")
                .and_then(transform)
                .unwrap_or(Matrix::IDENTITY),
        );
        if !matrix.valid() {
            return;
        }
        let style = inherited.on_node(node);
        match node.name() {
            "g" | "a" => {
                for &child in &node.children {
                    self.visit(child, matrix, style, opacity, current_color);
                }
            }
            "use" => {
                let href = node
                    .attribute("href")
                    .or_else(|| node.attribute("xlink:href"));
                let Some(id) = href.and_then(|href| href.strip_prefix('#')) else {
                    return;
                };
                let Some(reference) = self.resolve_reference(id) else {
                    return;
                };
                if self.references.len() == MAX_REFERENCE_DEPTH
                    || self.references.contains(&reference)
                {
                    return;
                }
                let position = |name| {
                    node.attribute(name)
                        .and_then(|value| dimension(value, None))
                        .unwrap_or(0.0)
                };
                let matrix = matrix.multiply(Matrix::translate(position("x"), position("y")));
                self.references.push(reference);
                self.visit(reference, matrix, style, opacity, current_color);
                self.references.pop();
            }
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
                let segments = shape(node, self.segments_left);
                if !segments.is_empty() {
                    self.segments_left -= segments.len();
                    self.paths.push(Path {
                        matrix,
                        segments,
                        style: style.native(current_color, opacity),
                    });
                }
            }
            _ => {}
        }
    }
}

fn element_color(node: &Node, style: Style, inherited: u32) -> u32 {
    style
        .own_color
        .or_else(|| css::color(&node.attribute("color")?.trim().to_ascii_lowercase()))
        .unwrap_or(inherited)
}

impl Graphic {
    pub(super) fn build(
        nodes: &[Node],
        styles: &[Style],
        index: usize,
        size: Size,
    ) -> Option<Self> {
        let node = &nodes[index];
        let opacity = styles[index].opacity;
        if size.width <= 0.0 || size.height <= 0.0 || opacity == 0.0 {
            return None;
        }
        let matrix = viewport_matrix(node, size);
        if !matrix.valid() {
            return None;
        }
        let mut ids = HashMap::new();
        for id in html::preorder(nodes, index).take(MAX_VISITS) {
            if let Some(name) = nodes[id].attribute("id").filter(|name| !name.is_empty()) {
                ids.entry(name).or_insert(id);
            }
        }
        let mut collector = Collector {
            nodes,
            styles,
            ids,
            references: Vec::new(),
            indexed_document: false,
            paths: Vec::new(),
            visits_left: MAX_VISITS,
            segments_left: MAX_SEGMENTS,
        };
        let inherited = PathStyle::default().on_node(node);
        let color = element_color(node, styles[index], styles[index].text.color);
        for &child in &node.children {
            collector.visit(child, matrix, inherited, 1.0, color);
        }
        (!collector.paths.is_empty()).then_some(Self {
            size,
            opacity,
            paths: collector.paths,
        })
    }

    pub(super) fn height(&self) -> f64 {
        self.size.height
    }

    pub(super) fn paint(&self, canvas: std::ptr::NonNull<c_void>, x: f64, y: f64) {
        // Canvas owns the Core Graphics context. The native code borrows all
        // slices only while it adds the paths to that context.
        unsafe {
            gust_vector_begin(
                canvas.as_ptr(),
                x,
                y,
                self.size.width,
                self.size.height,
                self.opacity,
            );
            for path in &self.paths {
                gust_vector_draw(
                    canvas.as_ptr(),
                    path.segments.as_ptr(),
                    path.segments.len(),
                    path.matrix.0.as_ptr(),
                    &path.style,
                );
            }
            gust_vector_end(canvas.as_ptr(), self.opacity);
        }
    }
}

unsafe extern "C" {
    fn gust_vector_begin(
        canvas: *mut c_void,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        opacity: f64,
    );
    fn gust_vector_end(canvas: *mut c_void, opacity: f64);
    fn gust_vector_draw(
        canvas: *mut c_void,
        segments: *const Segment,
        count: usize,
        matrix: *const f64,
        style: *const NativeStyle,
    );
}

#[cfg(test)]
mod tests {
    use super::super::{render, Frame, RenderDocument};

    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [0, 0, 255, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];

    fn pixel(frame: &Frame, width: usize, x: usize, y: usize) -> &[u8] {
        let offset = (y * width + x) * 4;
        &frame.pixels[offset..offset + 4]
    }

    #[test]
    fn paints_self_closing_paths_and_shapes_in_an_aspect_fitted_viewbox() {
        let page = br#"
            <body style="margin:0;color:red">
            <svg width="80" height="40" viewBox="0,0,20,20" fill="currentColor">
              <path d="M0 0h10v10H0z"/>
              <circle cx="15" cy="15" r="4" fill="blue"/>
            </svg>
        "#;
        let frame = render(page, 90, 50, 1.0).unwrap();
        assert_eq!(pixel(&frame, 90, 10, 10), WHITE);
        assert_eq!(pixel(&frame, 90, 30, 10), RED);
        assert_eq!(pixel(&frame, 90, 50, 30), BLUE);
        assert_eq!(pixel(&frame, 90, 70, 30), WHITE);
    }

    #[test]
    fn uses_document_fragments_with_local_color_and_bounds_reference_cycles() {
        let page = br##"
            <body style="margin:0">
            <svg width="0" height="0">
              <defs>
                <rect id="chip" x="0" y="0" width="5" height="5" fill="currentColor"/>
                <g id="cycle"><use href="#cycle"/></g>
              </defs>
            </svg>
            <svg width="40" height="40" viewBox="0 0 40 40">
              <g transform="translate(20,10) rotate(90) scale(2)" style="color:blue">
                <use href="#chip"/>
              </g>
              <use href="https://invalid.example/art.svg#chip"/>
              <use href="#cycle"/>
            </svg>
        "##;
        let frame = render(page, 45, 45, 1.0).unwrap();
        assert_eq!(pixel(&frame, 45, 15, 15), BLUE);
        assert_eq!(pixel(&frame, 45, 5, 5), WHITE);
        assert_eq!(pixel(&frame, 45, 25, 15), WHITE);
    }

    #[test]
    fn clips_vectors_applies_root_opacity_and_paints_below_the_fold() {
        let page = br#"
            <style>svg {display:block; opacity:.5; margin:auto}</style>
            <body style="margin:0">
            <div style="height:90px"></div>
            <svg width="30" height="20" viewBox="0 0 30 20">
              <path d="M-20 4 L50 4 V30 H-20 Z" fill="red"/>
              <path d="M2 9Q7 0 12 9 C15 20 20 1 24 9" fill="none"
                    stroke="blue" stroke-width="2" stroke-linejoin="round"/>
            </svg>
            <div style="height:90px"></div>
        "#;
        let document = RenderDocument::new(page, false).unwrap();
        let first = document.paint(70, 55, 1.0).unwrap();
        assert_eq!(pixel(&first, 70, 30, 17), WHITE);
        let after_scroll = document.paint_at(70, 55, 1.0, 80.0).unwrap();
        assert_eq!(pixel(&after_scroll, 70, 15, 25), WHITE);
        let rose = pixel(&after_scroll, 70, 24, 25);
        assert_eq!(rose[2..], [255, 255]);
        assert!((126..=129).contains(&rose[0]));
        assert_eq!(rose[0], rose[1]);
        assert!(after_scroll
            .pixels
            .chunks_exact(4)
            .any(|color| color[0] > color[2]));
    }

    #[test]
    fn valid_path_prefix_survives_malformed_tail() {
        let page = br#"
            <body style="margin:0"><svg width="20" height="20">
              <path d="M2,2 10,2 l0,8 -8,0 z Q" fill="red"/>
            </svg>
        "#;
        let frame = render(page, 25, 25, 1.0).unwrap();
        assert_eq!(pixel(&frame, 25, 5, 5), RED);
        assert_eq!(pixel(&frame, 25, 12, 12), WHITE);
    }
}
