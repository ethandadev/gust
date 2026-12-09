//! Tables: automatic column sizing from cell contents, `colspan`/`rowspan`,
//! `border-spacing`, row and row-group backgrounds, and vertical alignment of
//! cell content. `border-collapse: collapse` is handled by the style pass,
//! which leaves only one shared border between neighbouring cells.

use super::boxes::Decor;
use super::css::{Display, Length, VerticalAlign};
use super::flex::{move_items, BoxArea, Fragment};
use super::{html, Kind, Layout, Paint, MAX_PAINT_ITEMS};

const MAX_COLUMNS: usize = 64;
const MAX_ROWS: usize = 2048;

struct Cell {
    index: usize,
    row: usize,
    column: usize,
    column_span: usize,
    row_span: usize,
    insets: [f64; 4],
    min: f64,
    max: f64,
}

struct Row {
    /// The `<tr>` node and the row group it sits in.
    node: usize,
    group: Option<usize>,
}

struct Structure {
    captions: Vec<usize>,
    rows: Vec<Row>,
    cells: Vec<Cell>,
    columns: usize,
}

fn attribute_count(value: Option<&str>, limit: usize) -> usize {
    value
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, limit)
}

impl Layout<'_> {
    fn table_structure(&self, table: usize, width: f64) -> Result<Structure, String> {
        let mut captions = Vec::new();
        let mut rows: Vec<Row> = Vec::new();
        let mut row_nodes: Vec<(usize, Option<usize>)> = Vec::new();
        for &child in &self.nodes[table].children {
            let style = self.styles[child];
            match style.display {
                Display::TableRow => row_nodes.push((child, None)),
                Display::TableRowGroup => {
                    for &row in &self.nodes[child].children {
                        if self.styles[row].display == Display::TableRow {
                            row_nodes.push((row, Some(child)));
                        }
                    }
                }
                Display::None => {}
                _ => {
                    if self.nodes[child].name() == "caption" {
                        captions.push(child);
                    }
                }
            }
        }
        row_nodes.truncate(MAX_ROWS);
        let mut occupied: Vec<Vec<bool>> = Vec::new();
        let mut cells = Vec::new();
        let mut columns = 0;
        for (row_index, &(node, group)) in row_nodes.iter().enumerate() {
            rows.push(Row { node, group });
            while occupied.len() <= row_index {
                occupied.push(Vec::new());
            }
            let mut column = 0;
            for &cell in &self.nodes[node].children {
                if self.styles[cell].display != Display::TableCell {
                    continue;
                }
                while occupied[row_index].get(column).copied().unwrap_or(false) {
                    column += 1;
                }
                if column >= MAX_COLUMNS {
                    break;
                }
                let element = &self.nodes[cell];
                let column_span =
                    attribute_count(element.attribute("colspan"), MAX_COLUMNS - column);
                let row_span = attribute_count(element.attribute("rowspan"), 64)
                    .min(row_nodes.len() - row_index);
                for r in row_index..row_index + row_span {
                    while occupied.len() <= r {
                        occupied.push(Vec::new());
                    }
                    if occupied[r].len() < column + column_span {
                        occupied[r].resize(column + column_span, false);
                    }
                    for c in column..column + column_span {
                        occupied[r][c] = true;
                    }
                }
                let style = self.styles[cell];
                let insets = self.insets(cell, width).total;
                let pad = insets[1] + insets[3];
                let specified = self.length(style.width, width, style);
                let max = match specified {
                    Some(w) => w.max(0.0) + if style.border_box { 0.0 } else { pad },
                    None => self.intrinsic_width(cell)? + pad,
                };
                let min = match specified {
                    Some(w) => (w.max(0.0) + if style.border_box { 0.0 } else { pad }).min(max),
                    None => self.intrinsic_min_width(cell)? + pad,
                }
                .min(max);
                cells.push(Cell {
                    index: cell,
                    row: row_index,
                    column,
                    column_span,
                    row_span,
                    insets,
                    min,
                    max,
                });
                columns = columns.max(column + column_span);
                column += column_span;
            }
        }
        Ok(Structure {
            captions,
            rows,
            cells,
            columns,
        })
    }

    /// Column widths for a table whose content box is `width` wide.
    fn column_widths(&self, structure: &Structure, usable: f64, stretch: bool) -> Vec<f64> {
        let count = structure.columns;
        let mut min = vec![0.0f64; count];
        let mut max = vec![0.0f64; count];
        for cell in structure.cells.iter().filter(|c| c.column_span == 1) {
            min[cell.column] = min[cell.column].max(cell.min);
            max[cell.column] = max[cell.column].max(cell.max);
        }
        for cell in structure.cells.iter().filter(|c| c.column_span > 1) {
            let end = cell.column + cell.column_span;
            for (own, target) in [(cell.min, &mut min), (cell.max, &mut max)] {
                let have: f64 = target[cell.column..end].iter().sum();
                if own > have {
                    let share = (own - have) / cell.column_span as f64;
                    for width in &mut target[cell.column..end] {
                        *width += share;
                    }
                }
            }
        }
        let sum_min: f64 = min.iter().sum();
        let sum_max: f64 = max.iter().sum();
        let usable = usable.max(0.0);
        if sum_max <= usable {
            if stretch && sum_max > 0.0 {
                let extra = usable - sum_max;
                max.iter().map(|w| w + extra * w / sum_max).collect()
            } else if stretch && count > 0 {
                vec![usable / count as f64; count]
            } else {
                max
            }
        } else if sum_min >= usable || sum_max <= sum_min {
            min
        } else {
            let t = (usable - sum_min) / (sum_max - sum_min);
            min.iter()
                .zip(&max)
                .map(|(lo, hi)| lo + (hi - lo) * t)
                .collect()
        }
    }

    /// Width a table with automatic width wants: the sum of its columns' max-content widths.
    pub(super) fn table_intrinsic_width(&self, table: usize) -> Result<f64, String> {
        let style = self.styles[table];
        let structure = self.table_structure(table, 0.0)?;
        let widths = self.column_widths(&structure, f64::INFINITY, false);
        let spacing = if style.border_collapse {
            0.0
        } else {
            style.border_spacing.0
        };
        Ok(widths.iter().sum::<f64>() + spacing * (structure.columns + 1) as f64)
    }

    pub(super) fn table(
        &mut self,
        index: usize,
        x: f64,
        y: f64,
        width: f64,
        height: Option<f64>,
        link: Option<usize>,
    ) -> Result<f64, String> {
        let style = self.styles[index];
        let structure = self.table_structure(index, width)?;
        let (spacing_x, spacing_y) = if style.border_collapse {
            (0.0, 0.0)
        } else {
            style.border_spacing
        };
        let mut top = y;
        // Captions stack above the grid.
        for &caption in &structure.captions {
            top = self.block_with_link(caption, x, top, width, None, link)?;
        }
        let columns = structure.columns;
        if columns == 0 || structure.rows.is_empty() {
            return Ok(top - y);
        }
        let usable = width - spacing_x * (columns + 1) as f64;
        let stretch = !matches!(style.width, Length::Auto);
        let widths = self.column_widths(&structure, usable, stretch);
        let column_x = |column: usize| -> f64 {
            spacing_x * (column + 1) as f64 + widths[..column].iter().sum::<f64>()
        };
        let span_width = |column: usize, span: usize| -> f64 {
            let end = (column + span).min(columns);
            widths[column..end].iter().sum::<f64>() + spacing_x * (end - column - 1) as f64
        };

        // Measure every cell at its final width.
        let row_count = structure.rows.len();
        let mut natural = vec![0.0f64; row_count];
        let mut fragments: Vec<Option<(Fragment, f64)>> = Vec::new();
        for cell in &structure.cells {
            let cell_width = span_width(cell.column, cell.column_span);
            let content = (cell_width - cell.insets[1] - cell.insets[3]).max(0.0);
            let cell_style = self.styles[cell.index];
            let spec_h = self
                .definite(cell_style.height, height, cell_style)
                .map(|h| {
                    if cell_style.border_box {
                        (h - cell.insets[0] - cell.insets[2]).max(0.0)
                    } else {
                        h
                    }
                });
            let paint_start = self.paint.len();
            let links_start = self.links.len();
            let end = self.box_contents(
                cell.index,
                BoxArea {
                    x: 0.0,
                    y: 0.0,
                    width: content,
                    height: spec_h,
                    padding: cell.insets,
                    height_limits: self.limits(
                        cell_style.min_height,
                        cell_style.max_height,
                        height,
                        cell_style,
                    ),
                    collapse: false,
                },
                link,
            )?;
            fragments.push(Some((
                Fragment {
                    paint: self.paint.split_off(paint_start),
                    links: self.links.split_off(links_start),
                },
                end,
            )));
            if cell.row_span == 1 {
                natural[cell.row] = natural[cell.row].max(end);
            }
        }
        for row in 0..row_count {
            let row_style = self.styles[structure.rows[row].node];
            if let Some(h) = self.definite(row_style.height, height, row_style) {
                natural[row] = natural[row].max(h);
            }
        }
        for (cell, measured) in structure.cells.iter().zip(&fragments) {
            if cell.row_span > 1 {
                let end = cell.row + cell.row_span;
                let have: f64 = natural[cell.row..end].iter().sum::<f64>()
                    + spacing_y * (cell.row_span - 1) as f64;
                let need = measured.as_ref().map_or(0.0, |m| m.1);
                if need > have {
                    natural[end - 1] += need - have;
                }
            }
        }
        let mut row_y = Vec::with_capacity(row_count);
        let mut cursor = top + spacing_y;
        for size in &natural {
            row_y.push(cursor);
            cursor += size + spacing_y;
        }
        let bottom = cursor;

        // Row-group and row backgrounds go behind the cells.
        let mut groups: Vec<(usize, usize, usize)> = Vec::new();
        for (r, row) in structure.rows.iter().enumerate() {
            if let Some(group) = row.group {
                match groups.last_mut() {
                    Some(last) if last.0 == group => last.2 = r,
                    _ => groups.push((group, r, r)),
                }
            }
        }
        let mut backdrops: Vec<Decor> = Vec::new();
        for &(group, first, last) in &groups {
            let mut decor = Decor::new(&self.styles[group], x, row_y[first], width, self.viewport);
            decor.set_height(row_y[last] + natural[last] - row_y[first]);
            backdrops.push(decor);
        }
        for (r, row) in structure.rows.iter().enumerate() {
            let mut decor = Decor::new(&self.styles[row.node], x, row_y[r], width, self.viewport);
            decor.set_height(natural[r]);
            backdrops.push(decor);
        }
        for decor in backdrops {
            if decor.visible() && self.paint.len() < MAX_PAINT_ITEMS {
                self.paint.push(Paint::Box(decor));
            }
        }

        // Place the cells, re-laying out the ones that must fill their row.
        for (cell, measured) in structure.cells.iter().zip(fragments) {
            let (fragment, end) = measured.unwrap_or((
                Fragment {
                    paint: Vec::new(),
                    links: Vec::new(),
                },
                0.0,
            ));
            let last_row = cell.row + cell.row_span - 1;
            let row_height = row_y[last_row] + natural[last_row] - row_y[cell.row];
            let cell_style = self.styles[cell.index];
            let cell_x = x + column_x(cell.column);
            let cell_y = row_y[cell.row];
            let mut fragment = fragment;
            if row_height > end + 0.01 {
                let extra = row_height - end;
                let align = match cell_style.vertical_align {
                    VerticalAlign::Top | VerticalAlign::Baseline => 0.0,
                    VerticalAlign::Bottom => 1.0,
                    _ => 0.5,
                };
                let mut padding = cell.insets;
                padding[0] += extra * align;
                padding[2] += extra * (1.0 - align);
                let cell_width = span_width(cell.column, cell.column_span);
                let paint_start = self.paint.len();
                let links_start = self.links.len();
                self.box_contents(
                    cell.index,
                    BoxArea {
                        x: 0.0,
                        y: 0.0,
                        width: (cell_width - cell.insets[1] - cell.insets[3]).max(0.0),
                        height: None,
                        padding,
                        height_limits: super::flex::SizeLimits {
                            min: 0.0,
                            max: f64::INFINITY,
                        },
                        collapse: false,
                    },
                    link,
                )?;
                fragment = Fragment {
                    paint: self.paint.split_off(paint_start),
                    links: self.links.split_off(links_start),
                };
            }
            let mut fragment = fragment;
            move_items(&mut fragment.paint, &mut fragment.links, cell_x, cell_y);
            if self.paint.len() + fragment.paint.len() > MAX_PAINT_ITEMS {
                return Err("Document contains too many painted items".into());
            }
            self.paint.append(&mut fragment.paint);
            self.links.append(&mut fragment.links);
        }
        Ok(bottom - y)
    }

    /// Width of the longest unbreakable word under `index`.
    pub(super) fn intrinsic_min_width(&self, index: usize) -> Result<f64, String> {
        let mut inline = super::Inline::default();
        let mut words = Vec::new();
        self.collect_words(index, &mut inline, &mut words, 0);
        let mut widest: f64 = 0.0;
        for (word, style) in words.into_iter().take(512) {
            let mut single = super::Inline::default();
            single.append(&word, style, None, None);
            widest = widest.max(super::flex::measure_width(&single)?);
        }
        Ok(widest)
    }

    fn collect_words(
        &self,
        index: usize,
        inline: &mut super::Inline,
        words: &mut Vec<(String, super::css::TextStyle)>,
        depth: usize,
    ) {
        let style = self.styles[index];
        if style.display == Display::None || depth > 64 || words.len() >= 512 {
            return;
        }
        let node = &self.nodes[index];
        if let Kind::Text(text) = &node.kind {
            for word in text.split(html::html_space).filter(|w| !w.is_empty()) {
                words.push((word.chars().take(256).collect(), style.text));
            }
            return;
        }
        for &child in &node.children {
            self.collect_words(child, inline, words, depth + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{render, Frame};

    // Frame pixels are BGRA.
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [0, 0, 255, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];

    fn page(body: &str) -> Frame {
        let html = format!("<body style='margin:0'>{body}");
        render(html.as_bytes(), 200, 120, 1.0).unwrap()
    }

    fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
        frame.pixels[(y * 200 + x) * 4..][..4].try_into().unwrap()
    }

    #[test]
    fn cells_share_a_row_and_size_to_their_content() {
        let f = page(
            "<table style='border-spacing:0'><tr>\
             <td style='padding:0'><div style='width:40px;height:10px;background:red'></div></td>\
             <td style='padding:0'><div style='width:30px;height:10px;background:blue'></div></td></tr></table>",
        );
        assert_eq!(pixel(&f, 39, 5), RED);
        assert_eq!(pixel(&f, 40, 5), BLUE);
        assert_eq!(pixel(&f, 69, 5), BLUE);
        assert_eq!(pixel(&f, 71, 5), WHITE);
    }

    #[test]
    fn border_spacing_separates_cells_and_the_table_edge() {
        let f = page(
            "<table style='border-spacing:6px 4px'><tr>\
             <td style='padding:0;background:red'><div style='width:10px;height:10px'></div></td>\
             <td style='padding:0;background:blue'><div style='width:10px;height:10px'></div></td></tr></table>",
        );
        assert_eq!(pixel(&f, 5, 6), WHITE);
        assert_eq!(pixel(&f, 6, 4), RED);
        assert_eq!(pixel(&f, 16, 6), WHITE);
        assert_eq!(pixel(&f, 22, 6), BLUE);
    }

    #[test]
    fn explicit_table_width_stretches_columns_and_rows_fill_their_height() {
        let f = page(
            "<table style='border-spacing:0;width:100px'>\
             <tr><td style='padding:0;background:red'><div style='height:10px'></div></td>\
             <td style='padding:0;background:blue'><div style='height:30px'></div></td></tr></table>",
        );
        // Two empty columns share the width and the red cell stretches to 30px.
        assert_eq!(pixel(&f, 49, 25), RED);
        assert_eq!(pixel(&f, 51, 25), BLUE);
        assert_eq!(pixel(&f, 101, 5), WHITE);
    }

    #[test]
    fn colspan_cells_cover_several_columns() {
        let f = page(
            "<table style='border-spacing:0;width:100px'>\
             <tr><td style='padding:0;height:10px;background:red'></td><td style='padding:0;background:blue'></td></tr>\
             <tr><td colspan=2 style='padding:0;height:10px;background:red'></td></tr></table>",
        );
        assert_eq!(pixel(&f, 5, 15), RED);
        assert_eq!(pixel(&f, 95, 15), RED);
        assert_eq!(pixel(&f, 75, 5), BLUE);
    }

    #[test]
    fn collapsed_borders_draw_one_line_between_cells() {
        let f = page(
            "<style>td{border:2px solid red;padding:0;height:10px;width:20px}</style>\
             <table style='border-collapse:collapse'><tr><td></td><td></td></tr></table>",
        );
        // Two 2px borders share edges: the table is 20 + 20 wide plus one 2px line.
        let reds = (0..80).filter(|&x| pixel(&f, x, 5) == RED).count();
        assert_eq!(reds, 6);
    }

    #[test]
    fn tables_survive_empty_and_ragged_structures() {
        let _ = page("<table></table><table><tr></tr></table><table><tr><td rowspan=99999 colspan=0></td><td></td></tr><tr><td></td></tr></table>");
    }
}
