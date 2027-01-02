use super::polygon::Polygons;
use crate::{
    Point3,
    number::{max, min},
};

const MAX_CELLS: usize = 1 << 16;
const MAX_ENTRIES: usize = 1 << 21;

pub(super) type Span = [u16; 4];

#[derive(Default)]
pub(super) struct Table {
    pub origin: [f32; 2],
    pub cell: f32,
    inverse: f32,
    pub columns: usize,
    pub rows: usize,
}

#[derive(Default)]
pub(super) struct Entries {
    pub first: Vec<u32>,
    pub items: Vec<u16>,
}

#[inline(always)]
fn place(value: f32, count: usize) -> usize {
    if value >= (count - 1) as f32 {
        count - 1
    } else if value >= 1.0 {
        value as usize
    } else {
        0
    }
}

fn places(values: &[f32], margin: f32, origin: f32, inverse: f32, count: usize) -> [Vec<u16>; 2] {
    let mut places = [vec![0; values.len()], vec![0; values.len()]];
    let last = (count - 1) as f32;
    let place = |value: f32| ((value - origin) * inverse).clamp(0.0, last) as i32 as u16;
    let [lows, highs] = &mut places;
    for ((low, high), (a, b)) in lows.iter_mut().zip(highs).zip(values.iter().zip(&values[1..])) {
        *low = place(if b < a { *b } else { *a } - margin);
        *high = place(if b < a { *a } else { *b } + margin);
    }
    places
}

impl Table {
    pub fn new(polygons: &Polygons, weld: f32) -> Self {
        let (mut low, mut high, mut extent) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2], 0.0);
        for bounds in &polygons.bounds {
            for axis in 0..2 {
                low[axis] = low[axis].min(bounds.low[axis]);
                high[axis] = high[axis].max(bounds.high[axis]);
            }
            extent += max(bounds.high[0] - bounds.low[0], bounds.high[1] - bounds.low[1]);
        }
        let mut table = Self { cell: 1.0, inverse: 1.0, columns: 1, rows: 1, ..Self::default() };
        if polygons.len() == 0 {
            return table;
        }
        let margin = weld + 1e-3;
        (low, high) = (low.map(|side| side - margin), high.map(|side| side + margin));
        table.origin = low;
        let size = [high[0] - low[0], high[1] - low[1]];
        let average = extent / polygons.len() as f32;
        table.divide(max(max(average, max(size[0], size[1]) / 1024.0), 1e-3), size);
        while table.columns * table.rows > 1 && table.entries(polygons, weld) > MAX_ENTRIES {
            table.divide(table.cell * 2.0, size);
        }
        table
    }

    fn divide(&mut self, mut cell: f32, size: [f32; 2]) {
        loop {
            let [columns, rows] = size.map(|side| ((side / cell).ceil().min(1e6) as usize).max(1));
            if columns * rows <= MAX_CELLS {
                (self.columns, self.rows, self.cell, self.inverse) = (columns, rows, cell, 1.0 / cell);
                return;
            }
            cell *= 1.5;
        }
    }

    fn entries(&self, polygons: &Polygons, margin: f32) -> usize {
        let count = |polygon: usize| {
            let bounds = polygons.bounds[polygon];
            let [left, top, right, bottom] = self.span(bounds.low, bounds.high, margin).map(usize::from);
            (right - left + 1) * (bottom - top + 1) * (polygons.shapes[polygon].count as usize + 1)
        };
        (0..polygons.len()).map(count).sum()
    }

    #[inline(always)]
    pub fn column(&self, x: f32) -> usize {
        place((x - self.origin[0]) * self.inverse, self.columns)
    }

    #[inline(always)]
    pub fn row(&self, z: f32) -> usize {
        place((z - self.origin[1]) * self.inverse, self.rows)
    }

    pub fn is_past(&self, point: Point3, [column, row]: [usize; 2], radius: usize, distance: f32) -> bool {
        let sides = [(point[0], self.origin[0], column, self.columns), (point[2], self.origin[1], row, self.rows)];
        let mut bound = f32::INFINITY;
        for (value, origin, center, count) in sides {
            if center > radius {
                bound = min(bound, max(0.0, value - (origin + (center - radius) as f32 * self.cell)));
            }
            if center + radius + 1 < count {
                bound = min(bound, max(0.0, origin + (center + radius + 1) as f32 * self.cell - value));
            }
        }
        bound == f32::INFINITY || bound * bound > distance
    }

    #[inline(always)]
    pub fn span(&self, low: [f32; 2], high: [f32; 2], margin: f32) -> Span {
        [
            self.column(low[0] - margin) as u16,
            self.row(low[1] - margin) as u16,
            self.column(high[0] + margin) as u16,
            self.row(high[1] + margin) as u16,
        ]
    }

    pub fn columns_of(&self, xs: &[f32], margin: f32) -> [Vec<u16>; 2] {
        places(xs, margin, self.origin[0], self.inverse, self.columns)
    }

    pub fn rows_of(&self, zs: &[f32], margin: f32) -> [Vec<u16>; 2] {
        places(zs, margin, self.origin[1], self.inverse, self.rows)
    }

    pub fn sort(&self, spans: impl Iterator<Item = Span> + Clone) -> Entries {
        let columns = self.columns;
        let rows = self.rows;
        let cells = columns * rows;
        if cells == 0 {
            return Entries { first: vec![0], items: Vec::new() };
        }
        let (hint, upper) = spans.size_hint();
        let mut cached = Vec::with_capacity(upper.unwrap_or(hint));
        let mut first = vec![0u32; cells + 1];
        for span in spans {
            cached.push(span);
            let [left, top, right, bottom] = span.map(usize::from);
            if left > right || top > bottom {
                continue;
            }
            let r0 = top * columns;
            let left_cell = r0 + left;
            first[left_cell] = first[left_cell].wrapping_add(1);
            let has_right = right + 1 < columns;
            if has_right {
                let right_cell = r0 + right + 1;
                first[right_cell] = first[right_cell].wrapping_sub(1);
            }
            if bottom + 1 < rows {
                let r1 = (bottom + 1) * columns;
                let down_left = r1 + left;
                first[down_left] = first[down_left].wrapping_sub(1);
                if has_right {
                    let down_right = r1 + right + 1;
                    first[down_right] = first[down_right].wrapping_add(1);
                }
            }
        }
        let mut row_acc = vec![0u32; columns];
        let mut total = 0u32;
        for row in first[..cells].chunks_exact_mut(columns) {
            let mut run = 0u32;
            for (cell, acc) in row.iter_mut().zip(&mut row_acc) {
                let next_acc = acc.wrapping_add(*cell);
                *acc = next_acc;
                run = run.wrapping_add(next_acc);
                *cell = total;
                total += run;
            }
        }
        first[cells] = total;
        let mut items = vec![0u16; total as usize];
        for (item, span) in cached.iter().enumerate() {
            let [left, top, right, bottom] = span.map(usize::from);
            if left > right || top > bottom {
                continue;
            }
            let item = item as u16;
            if top == bottom && left == right {
                let next = &mut first[top * columns + left];
                items[*next as usize] = item;
                *next += 1;
            } else {
                let mut row_start = top * columns;
                for _ in top..=bottom {
                    for next in &mut first[row_start + left..=row_start + right] {
                        items[*next as usize] = item;
                        *next += 1;
                    }
                    row_start += columns;
                }
            }
        }
        first.rotate_right(1);
        first[0] = 0;
        Entries { first, items }
    }
}

#[cfg(test)]
mod tests {
    use super::{Entries, Span, Table};

    fn reference_sort(table: &Table, spans: impl Iterator<Item = Span> + Clone) -> Entries {
        let columns = table.columns;
        let mut first = vec![0u32; columns * table.rows + 1];
        for [left, top, right, bottom] in spans.clone().map(|span| span.map(usize::from)) {
            for row in top..=bottom {
                for column in left..=right {
                    first[row * columns + column] += 1;
                }
            }
        }
        let mut total = 0;
        for count in &mut first {
            total += std::mem::replace(count, total);
        }
        let mut items = vec![0; total as usize];
        for (item, [left, top, right, bottom]) in spans.map(|span| span.map(usize::from)).enumerate() {
            for row in top..=bottom {
                for column in left..=right {
                    let next = &mut first[row * columns + column];
                    items[*next as usize] = item as u16;
                    *next += 1;
                }
            }
        }
        first.rotate_right(1);
        first[0] = 0;
        Entries { first, items }
    }

    fn check(columns: usize, rows: usize, spans: &[Span]) {
        let table = Table { origin: [0.0; 2], cell: 1.0, inverse: 1.0, columns, rows };
        let expected = reference_sort(&table, spans.iter().copied());
        let actual = table.sort(spans.iter().copied());
        assert_eq!(actual.first, expected.first, "first mismatch for {columns}x{rows}");
        assert_eq!(actual.items, expected.items, "items mismatch for {columns}x{rows}");
    }

    #[test]
    fn sort_matches_reference_on_edges_and_empty_spans() {
        check(1, 1, &[]);
        check(1, 1, &[[0, 0, 0, 0], [0, 0, 0, 0]]);
        check(1, 5, &[[0, 0, 0, 4], [0, 2, 0, 2], [0, 4, 0, 4], [0, 3, 0, 1]]);
        check(5, 1, &[[0, 0, 4, 0], [2, 0, 2, 0], [4, 0, 4, 0], [3, 0, 1, 0]]);
        check(
            6,
            4,
            &[
                [0, 0, 0, 0],
                [5, 0, 5, 0],
                [0, 3, 0, 3],
                [5, 3, 5, 3],
                [0, 0, 5, 3],
                [2, 1, 4, 2],
                [4, 1, 2, 2],
                [1, 3, 3, 0],
                [1, 1, 3, 1],
                [2, 0, 2, 3],
            ],
        );
    }

    #[test]
    fn sort_matches_reference_on_random_grids() {
        let mut seed = 0x5eed_cafe_u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        for (columns, rows, count) in [(8, 7, 120), (31, 19, 600), (64, 64, 1500)] {
            let mut spans = Vec::with_capacity(count);
            for _ in 0..count {
                let x0 = next() % columns;
                let y0 = next() % rows;
                let x1 = (x0 + next() % 12).min(columns - 1);
                let y1 = (y0 + next() % 12).min(rows - 1);
                spans.push([x0 as u16, y0 as u16, x1 as u16, y1 as u16]);
            }
            check(columns, rows, &spans);
        }
    }
}
