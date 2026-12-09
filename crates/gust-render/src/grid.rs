//! Basic CSS grid: explicit column and row tracks (`px`, `%`, `fr`, `auto`,
//! `repeat()`, auto-fill columns), row-major auto placement with spans, gaps
//! and stretch/start/center/end alignment of items inside their cells.

use super::css::{Align, Display, GridLine};
use super::flex::{move_items, BoxArea, Fragment};
use super::values::Length;
use super::values::{Track, Tracks};
use super::{html, Kind, Layout};

const MAX_ITEMS: usize = 1024;
const MAX_ROWS: usize = 512;
const MAX_COLUMNS: usize = 64;

struct Item {
    index: usize,
    column: usize,
    row: usize,
    column_span: usize,
    row_span: usize,
    margin: [f64; 4],
    insets: [f64; 4],
    width: Option<f64>,
    height: Option<f64>,
    /// Border-box height plus vertical margins from the measuring pass.
    natural: f64,
    fragment: Option<Fragment>,
}

fn span_of(line: GridLine) -> usize {
    let span = if line.span > 0 {
        line.span as usize
    } else if line.start > 0 && line.end > line.start {
        (line.end - line.start) as usize
    } else {
        1
    };
    span.clamp(1, MAX_COLUMNS)
}

impl Layout<'_> {
    pub(super) fn grid(
        &mut self,
        index: usize,
        x: f64,
        y: f64,
        width: f64,
        height: Option<f64>,
        link: Option<usize>,
    ) -> Result<f64, String> {
        let style = self.styles[index];
        let row_gap = self
            .definite(style.flex.gap[0], height, style)
            .unwrap_or(0.0)
            .max(0.0);
        let column_gap = self
            .definite(style.flex.gap[1], Some(width), style)
            .unwrap_or(0.0)
            .max(0.0);

        // Column track definitions.
        let mut definitions = self.expand_tracks(style.grid.columns, width, column_gap);
        let explicit_columns = definitions.len().max(1);
        if definitions.is_empty() {
            definitions.push(Track::Auto);
        }

        // Collect in-flow children.
        let mut items: Vec<Item> = Vec::new();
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
            if items.len() >= MAX_ITEMS {
                break;
            }
            let margin = child_style
                .margin
                .map(|m| self.length(m, width, child_style).unwrap_or(0.0));
            let insets = self.insets(child, width);
            items.push(Item {
                index: child,
                column: 0,
                row: 0,
                column_span: span_of(child_style.grid.column),
                row_span: span_of(child_style.grid.row),
                margin,
                insets,
                width: None,
                height: None,
                natural: 0.0,
                fragment: None,
            });
        }

        // Auto placement, row-major, honouring explicit starts.
        let mut occupied: Vec<Vec<bool>> = Vec::new();
        let (mut cursor_row, mut cursor_column) = (0usize, 0usize);
        for item in &mut items {
            let child_style = self.styles[item.index];
            let span = item.column_span.min(explicit_columns.max(1));
            item.column_span = span;
            let explicit_column = match child_style.grid.column.start {
                n if n > 0 => Some(n as usize - 1),
                n if n < 0 => explicit_columns.checked_sub((-n) as usize - 1 + span - 1),
                _ => None,
            };
            let explicit_row =
                (child_style.grid.row.start > 0).then(|| child_style.grid.row.start as usize - 1);
            let fits = |occupied: &Vec<Vec<bool>>, row: usize, column: usize| {
                (row..row + item.row_span).all(|r| {
                    (column..column + span).all(|c| {
                        occupied
                            .get(r)
                            .and_then(|cells| cells.get(c))
                            .is_none_or(|used| !used)
                    })
                })
            };
            let (row, column) = match (explicit_row, explicit_column) {
                (Some(r), Some(c)) => (r, c),
                (None, Some(c)) => {
                    let mut r = cursor_row;
                    while !fits(&occupied, r, c) && r < MAX_ROWS {
                        r += 1;
                    }
                    (r, c)
                }
                (Some(r), None) => {
                    let mut c = 0;
                    while c + span <= explicit_columns && !fits(&occupied, r, c) {
                        c += 1;
                    }
                    (r, c.min(explicit_columns.saturating_sub(span)))
                }
                (None, None) => {
                    let (mut r, mut c) = (cursor_row, cursor_column);
                    loop {
                        if c + span > explicit_columns {
                            r += 1;
                            c = 0;
                        }
                        if r >= MAX_ROWS || fits(&occupied, r, c) {
                            break;
                        }
                        c += 1;
                    }
                    (r, c)
                }
            };
            let row = row.min(MAX_ROWS - 1);
            let column = column.min(MAX_COLUMNS - 1);
            item.row = row;
            item.column = column;
            while occupied.len() < row + item.row_span {
                occupied.push(Vec::new());
            }
            for occupied_row in &mut occupied[row..row + item.row_span] {
                if occupied_row.len() < column + span {
                    occupied_row.resize(column + span, false);
                }
                occupied_row[column..column + span].fill(true);
            }
            cursor_row = row;
            cursor_column = column + span;
        }

        let column_count = items
            .iter()
            .map(|i| i.column + i.column_span)
            .max()
            .unwrap_or(0)
            .max(explicit_columns)
            .min(MAX_COLUMNS);
        let row_count = items
            .iter()
            .map(|i| i.row + i.row_span)
            .max()
            .unwrap_or(0)
            .min(MAX_ROWS);
        while definitions.len() < column_count {
            definitions.push(style.grid.auto_row.map_or(Track::Auto, |_| Track::Auto));
        }

        // Column widths.
        let mut maxima = vec![0.0f64; column_count];
        if definitions.iter().any(|t| matches!(t, Track::Auto)) {
            for item in &items {
                if item.column_span == 1 {
                    let child_style = self.styles[item.index];
                    let pad = item.insets[1] + item.insets[3] + item.margin[1] + item.margin[3];
                    let natural = match self.length(child_style.width, width, child_style) {
                        Some(w) => w + pad,
                        None => self.intrinsic_width(item.index)? + pad,
                    };
                    maxima[item.column] = maxima[item.column].max(natural);
                }
            }
        }
        let columns = resolve_tracks(&definitions[..column_count], width, column_gap, &maxima);

        let column_offset = |column: usize| -> f64 {
            columns[..column].iter().sum::<f64>() + column_gap * column as f64
        };
        let span_width = |column: usize, span: usize| -> f64 {
            let end = (column + span).min(columns.len());
            columns[column..end].iter().sum::<f64>() + column_gap * (end - column - 1) as f64
        };

        // Measuring pass: lay every item out at the origin to learn its height.
        for item in &mut items {
            let child_style = self.styles[item.index];
            let cell = span_width(item.column, item.column_span);
            let (extra_w, extra_h) = if child_style.border_box {
                (
                    item.insets[1] + item.insets[3],
                    item.insets[0] + item.insets[2],
                )
            } else {
                (0.0, 0.0)
            };
            let spec_w = self
                .length(child_style.width, cell, child_style)
                .map(|w| (w - extra_w).max(0.0));
            let spec_h = self
                .definite(child_style.height, height, child_style)
                .map(|h| (h - extra_h).max(0.0));
            let (spec_w, spec_h) = self.preferred_media_size(item.index, spec_w, spec_h, cell);
            let stretch = matches!(child_style.grid.justify_items, Align::Stretch);
            let content_w = match spec_w {
                Some(w) => w,
                None if stretch => {
                    (cell - item.margin[1] - item.margin[3] - item.insets[1] - item.insets[3])
                        .max(0.0)
                }
                None => self.intrinsic_width(item.index)?.min(
                    (cell - item.margin[1] - item.margin[3] - item.insets[1] - item.insets[3])
                        .max(0.0),
                ),
            };
            let content_w = self
                .limits(
                    child_style.min_width,
                    child_style.max_width,
                    Some(cell),
                    child_style,
                )
                .shrink(extra_w)
                .clamp(content_w);
            item.width = Some(content_w);
            item.height = spec_h;
            let paint_start = self.paint.len();
            let links_start = self.links.len();
            let limits = self
                .limits(
                    child_style.min_height,
                    child_style.max_height,
                    height,
                    child_style,
                )
                .shrink(extra_h);
            let end = self.box_contents(
                item.index,
                BoxArea {
                    x: 0.0,
                    y: 0.0,
                    width: content_w,
                    height: spec_h,
                    padding: item.insets,
                    height_limits: limits,
                    collapse: false,
                },
                link,
            )?;
            item.natural = end + item.margin[0] + item.margin[2];
            item.fragment = Some(Fragment {
                paint: self.paint.split_off(paint_start),
                links: self.links.split_off(links_start),
            });
        }

        // Row heights: explicit tracks first, then content.
        let mut row_sizes: Vec<f64> = vec![0.0; row_count];
        let row_definitions = self.expand_tracks(style.grid.rows, height.unwrap_or(0.0), row_gap);
        let mut fixed_rows = vec![false; row_count];
        for (row, size) in row_sizes.iter_mut().enumerate() {
            let definition = row_definitions
                .get(row)
                .copied()
                .or(style.grid.auto_row)
                .unwrap_or(Track::Auto);
            match definition {
                Track::Px(px) => {
                    *size = px.max(0.0);
                    fixed_rows[row] = true;
                }
                Track::Percent(p) => {
                    if let Some(h) = height {
                        *size = (h * p / 100.0).max(0.0);
                        fixed_rows[row] = true;
                    }
                }
                _ => {}
            }
        }
        for item in items.iter().filter(|i| i.row_span == 1) {
            if !fixed_rows[item.row] {
                row_sizes[item.row] = row_sizes[item.row].max(item.natural);
            }
        }
        for item in items.iter().filter(|i| i.row_span > 1) {
            let end = (item.row + item.row_span).min(row_count);
            let have: f64 = row_sizes[item.row..end].iter().sum::<f64>()
                + row_gap * (end - item.row - 1) as f64;
            if item.natural > have && !fixed_rows[end - 1] {
                row_sizes[end - 1] += item.natural - have;
            }
        }
        // `fr` rows share the leftover height of a definite-height grid.
        if let Some(h) = height {
            let fr_total: f64 = (0..row_count)
                .filter_map(|r| match row_definitions.get(r) {
                    Some(Track::Fr(f)) => Some(*f),
                    _ => None,
                })
                .sum();
            if fr_total > 0.0 {
                let used: f64 = (0..row_count)
                    .filter(|r| !matches!(row_definitions.get(*r), Some(Track::Fr(_))))
                    .map(|r| row_sizes[r])
                    .sum::<f64>()
                    + row_gap * row_count.saturating_sub(1) as f64;
                let free = (h - used).max(0.0);
                for (size, definition) in row_sizes.iter_mut().zip(&row_definitions).take(row_count)
                {
                    if let Track::Fr(f) = definition {
                        *size = size.max(free * f / fr_total);
                    }
                }
            }
        }
        let row_offsets: Vec<f64> = {
            let mut offsets = Vec::with_capacity(row_count);
            let mut at = 0.0;
            for size in &row_sizes {
                offsets.push(at);
                at += size + row_gap;
            }
            offsets
        };
        let total = if row_count == 0 {
            0.0
        } else {
            row_sizes.iter().sum::<f64>() + row_gap * (row_count - 1) as f64
        };

        // Placement pass.
        for item in &mut items {
            let child_style = self.styles[item.index];
            let cell_x = x + column_offset(item.column);
            let cell_y = y + row_offsets[item.row];
            let end_row = (item.row + item.row_span).min(row_count);
            let cell_h = row_offsets[end_row - 1] + row_sizes[end_row - 1] - row_offsets[item.row];
            let cell_w = span_width(item.column, item.column_span);
            let align = child_style
                .flex
                .align_self
                .unwrap_or(style.flex.align_items);
            let (extra_h, content_w) = (
                if child_style.border_box {
                    item.insets[0] + item.insets[2]
                } else {
                    0.0
                },
                item.width.unwrap_or(0.0),
            );
            let outer_w =
                content_w + item.insets[1] + item.insets[3] + item.margin[1] + item.margin[3];
            let dx = match child_style.grid.justify_items {
                Align::Center => ((cell_w - outer_w) / 2.0).max(0.0),
                Align::End => (cell_w - outer_w).max(0.0),
                _ => 0.0,
            };
            let stretch_h = align == Align::Stretch
                && item.height.is_none()
                && matches!(child_style.height, Length::Auto)
                && cell_h > item.natural;
            let mut fragment = if stretch_h {
                // Lay out again with the stretched height.
                let limits = self
                    .limits(
                        child_style.min_height,
                        child_style.max_height,
                        height,
                        child_style,
                    )
                    .shrink(extra_h);
                let target =
                    (cell_h - item.margin[0] - item.margin[2] - item.insets[0] - item.insets[2])
                        .max(0.0);
                let paint_start = self.paint.len();
                let links_start = self.links.len();
                self.box_contents(
                    item.index,
                    BoxArea {
                        x: 0.0,
                        y: 0.0,
                        width: content_w,
                        height: Some(target),
                        padding: item.insets,
                        height_limits: limits,
                        collapse: false,
                    },
                    link,
                )?;
                Fragment {
                    paint: self.paint.split_off(paint_start),
                    links: self.links.split_off(links_start),
                }
            } else {
                item.fragment.take().unwrap_or(Fragment {
                    paint: Vec::new(),
                    links: Vec::new(),
                })
            };
            let outer_h = if stretch_h { cell_h } else { item.natural };
            let dy = match align {
                Align::Center => ((cell_h - outer_h) / 2.0).max(0.0),
                Align::End => (cell_h - outer_h).max(0.0),
                _ => 0.0,
            };
            move_items(
                &mut fragment.paint,
                &mut fragment.links,
                cell_x + item.margin[3] + dx,
                cell_y + item.margin[0] + dy,
            );
            if self.paint.len() + fragment.paint.len() > super::MAX_PAINT_ITEMS {
                return Err("Document contains too many painted items".into());
            }
            self.paint.append(&mut fragment.paint);
            self.links.append(&mut fragment.links);
        }
        Ok(total)
    }

    /// Expands `repeat()`/auto-fill into a flat list.
    fn expand_tracks(&self, tracks: Tracks, available: f64, gap: f64) -> Vec<Track> {
        if let Some(min) = tracks.auto_repeat {
            let min = min.max(1.0);
            let count = (((available + gap) / (min + gap)).floor() as usize).clamp(1, MAX_COLUMNS);
            return vec![Track::Fr(1.0); count];
        }
        tracks.tracks[..tracks.count.min(tracks.tracks.len())].to_vec()
    }
}

/// Sizes tracks: fixed first, then `auto` from content, then `fr` from what is left.
fn resolve_tracks(definitions: &[Track], available: f64, gap: f64, content: &[f64]) -> Vec<f64> {
    let count = definitions.len();
    let mut sizes = vec![0.0; count];
    let mut free = available - gap * count.saturating_sub(1) as f64;
    let mut fr_total = 0.0;
    let mut auto_total = 0usize;
    for (i, definition) in definitions.iter().enumerate() {
        match *definition {
            Track::Px(px) => sizes[i] = px.max(0.0),
            Track::Percent(p) => sizes[i] = (available * p / 100.0).max(0.0),
            Track::Auto => {
                sizes[i] = content.get(i).copied().unwrap_or(0.0);
                auto_total += 1;
            }
            Track::Fr(f) => fr_total += f.max(0.0),
        }
        if !matches!(definition, Track::Fr(_)) {
            free -= sizes[i];
        }
    }
    let free = free.max(0.0);
    if fr_total > 0.0 {
        let unit = free / fr_total.max(1.0);
        for (i, definition) in definitions.iter().enumerate() {
            if let Track::Fr(f) = *definition {
                // Flexible tracks below one `fr` in total only take their share.
                sizes[i] = unit * f.max(0.0);
            }
        }
    } else if auto_total > 0 {
        // Without flexible tracks `auto` tracks stretch to fill the container.
        let share = free / auto_total as f64;
        for (i, definition) in definitions.iter().enumerate() {
            if matches!(definition, Track::Auto) {
                sizes[i] += share;
            }
        }
    }
    sizes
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

    fn row_of(frame: &Frame, x: usize, color: [u8; 4]) -> Option<usize> {
        (0..120).find(|&y| pixel(frame, x, y) == color)
    }

    fn column_of(frame: &Frame, y: usize, color: [u8; 4]) -> Option<usize> {
        (0..200).find(|&x| pixel(frame, x, y) == color)
    }

    #[test]
    fn fr_tracks_split_the_free_space_after_fixed_tracks_and_gaps() {
        let f = page(
            "<div style='display:grid;grid-template-columns:50px 1fr 2fr;gap:10px'>\
             <div style='height:10px;background:red'></div>\
             <div style='height:10px;background:blue'></div>\
             <div style='height:10px;background:red'></div></div>",
        );
        // 200 - 50 - 20 gap = 130: one third is 43.33, two thirds 86.67.
        assert_eq!(column_of(&f, 5, BLUE), Some(60));
        assert_eq!(pixel(&f, 60 + 42, 5), BLUE);
        assert_eq!(pixel(&f, 60 + 44, 5), WHITE);
        assert_eq!(column_of(&f, 5, RED), Some(0));
    }

    #[test]
    fn items_wrap_to_new_rows_and_stretch_to_the_row_height() {
        let f = page(
            "<div style='display:grid;grid-template-columns:1fr 1fr;row-gap:6px'>\
             <div style='background:red'><div style='height:20px'></div></div>\
             <div style='background:blue;height:10px'></div>\
             <div style='background:red;height:5px'></div></div>",
        );
        // The blue item sits beside the first one; the second row starts after 20px + gap.
        assert_eq!(row_of(&f, 150, BLUE), Some(0));
        assert_eq!(row_of(&f, 5, RED), Some(0));
        let second = (22..120).find(|&y| pixel(&f, 5, y) == RED).unwrap();
        assert_eq!(second, 26);
        // The red first cell stretches to 20px even though its content is its own.
        assert_eq!(pixel(&f, 5, 19), RED);
        assert_eq!(pixel(&f, 150, 15), WHITE);
    }

    #[test]
    fn spans_and_repeat_place_items_across_tracks() {
        let f = page(
            "<div style='display:grid;grid-template-columns:repeat(4,50px)'>\
             <div style='grid-column:span 3;height:10px;background:red'></div>\
             <div style='height:10px;background:blue'></div></div>",
        );
        assert_eq!(pixel(&f, 149, 5), RED);
        assert_eq!(column_of(&f, 5, BLUE), Some(150));
    }

    #[test]
    fn auto_columns_follow_their_content() {
        let f = page(
            "<div style='display:grid;grid-template-columns:auto 1fr'>\
             <div style='width:40px;height:10px;background:red'></div>\
             <div style='height:10px;background:blue'></div></div>",
        );
        assert_eq!(column_of(&f, 5, BLUE), Some(40));
    }

    #[test]
    fn grids_survive_hostile_definitions() {
        let f = page(
            "<div style='display:grid;grid-template-columns:repeat(9999,1fr);gap:-5px'>\
             <div style='grid-column:99999;grid-row:-7 / span 100000;height:3px;background:red'></div></div>",
        );
        let _ = f;
    }
}
