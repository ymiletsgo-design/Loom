use super::box_model::Size;
use super::engine::{Band, INF, Layout, Measurer, Pass, is_zero, rect, size};
use super::rows::{Cells, DEFAULT_ROW, GridAnchor, NONE_ROW, is_measured, known, stored};
use super::stack::grid_columns;
use super::style::{LayoutStyle, flag, max, min, or};
use super::tree::{NIL, Point, WidthRange, bit};
use crate::model::Frame;

#[derive(Clone, Copy)]
struct Axis {
    horizontal: bool,
    width: f64,
    spacing: f64,
    proposal: Size,
    origin: Point,
}

impl Axis {
    fn split(&self, s: Size) -> (f64, f64) {
        if self.horizontal { (s.width, s.height) } else { (s.height, s.width) }
    }

    fn frame(&self, main: f64, length: f64, cross: f64) -> Frame {
        let cross = if self.width.is_finite() { self.width } else { cross };
        if self.horizontal {
            rect(self.origin.x + main, self.origin.y, length, cross)
        } else {
            rect(self.origin.x, self.origin.y + main, cross, length)
        }
    }

    fn answer(&self, main: f64, cross: f64) -> Size {
        let cross = if self.width.is_finite() { self.width } else { cross };
        if self.horizontal { size(main, cross) } else { size(cross, main) }
    }
}

struct Walk {
    y: f64,
    cross: f64,
    first: bool,
    single: bool,
    sections: bool,
    band: Option<Band>,
    row_band: Option<Band>,
}

impl Layout {
    fn is_outside(&mut self, row: u32, i: usize, c: u32, band: Band) -> bool {
        let rows = self.rows(c);
        if row == rows.pinned {
            return false;
        }
        let y = rows.offsets[i];
        if y + known(rows.heights[i], rows.resolved_estimate()) >= band.lo && y <= band.hi {
            return false;
        }
        if !self.visible_reflow_only {
            return true;
        }
        let top = self.host(c).map_or(0.0, |h| self.style(h).padding.top);
        let laid = self.laid(row);
        self.lists.slice(laid).iter().all(|&v| {
            let f = self.n(v).frame;
            !is_zero(f) && (f.y + f.height - top < band.lo || f.y - top > band.hi)
        })
    }

    fn defer_placement(&mut self, e: u32, c: u32) {
        if self.rows(c).place_from != NONE_ROW && !self.n(e).has(bit::NEEDS) {
            self.m(e).bits |= bit::NEEDS;
            self.flag_above(e);
        }
    }

    pub fn capture_grid_anchor(&mut self, c: u32, editing: bool) {
        let rows = self.rows(c);
        let count = rows.count();
        if !rows.valid
            || !rows.placed
            || count == 0
            || rows.offsets.len() != count
            || rows.heights.len() != count
        {
            return;
        }
        let Some(grid) = self.host(c) else { return };
        let Some((scroll, y, _)) = self.content_top(grid) else { return };
        if self.sticks_to_bottom(scroll) {
            return;
        }
        let offset = self.offset(scroll).y;
        if let Some(anchor) = &rows.anchor {
            if anchor.offset == offset
                || rows.reflow_from != NONE_ROW
                || rows.place_from != NONE_ROW
                || self.children(c).iter().any(|&r| self.n(r).has(bit::BELOW))
            {
                return;
            }
            self.rows_mut(c).anchor = None;
        }
        let rows = self.rows(c);
        let top = offset - y - self.style(grid).padding.top;
        if offset <= 0.5 || offset > self.max_offset(scroll) || top < 0.0 || top >= rows.total {
            return;
        }
        let end = top + self.n(scroll).frame.height;
        let mut candidates = Vec::new();
        let mut i = rows.row_start(rows.index_at(top).unwrap_or(0));
        while i < count && rows.offsets[i] < end {
            let height = known(rows.heights[i], rows.resolved_estimate());
            if height > 0.5 && rows.offsets[i] + height > top + 0.5 && !rows.section_start(i).1 {
                let row = rows.elements[i];
                if row != NIL || !editing {
                    candidates.push((row, i, rows.offsets[i] - top));
                    if !editing {
                        break;
                    }
                }
            }
            i += 1;
        }
        if !candidates.is_empty() {
            self.rows_mut(c).anchor = Some(GridAnchor { scroll, offset, candidates });
        }
    }

    fn restore_grid_anchor(&mut self, c: u32) {
        let Some(anchor) = self.rows_mut(c).anchor.take() else { return };
        let Some(grid) = self.host(c) else { return };
        let Some((scroll, y, _)) = self.content_top(grid) else { return };
        if scroll != anchor.scroll
            || self.offset(scroll).y != anchor.offset
            || self.sticks_to_bottom(scroll)
        {
            return;
        }
        let rows = self.rows(c);
        let Some(&(_, first, mut screen)) = anchor.candidates.first() else { return };
        let Some(last) = rows.offsets.len().checked_sub(1) else { return };
        let mut index = first.min(last);
        for &(row, at, shown) in &anchor.candidates {
            let i = if row == NIL { at } else { self.n(row).row as usize };
            if i <= last && (row == NIL || (self.is_live(row) && rows.elements.get(i) == Some(&row))) {
                index = i;
                screen = shown;
                break;
            }
        }
        let target = y + self.style(grid).padding.top + rows.offsets[index] - screen;
        if target != anchor.offset {
            self.own_scroll(scroll).offset.y = target;
            self.m(scroll).bits |= bit::TOUCHED;
        }
    }
}

impl<M: Measurer> Pass<'_, M> {
    pub fn list(&mut self, e: u32, s: &LayoutStyle, inner: Size, place: bool, origin: Point, horizontal: bool) -> Size {
        let kids = self.n(e).kids;
        let only = if kids.len() == 1 { self.id(kids, 0) } else { NIL };
        let lazy = only != NIL && self.is_lazy(only);
        let hidden = lazy && self.style(only).has(flag::HIDDEN);
        if !horizontal && s.has(flag::GRID) {
            return if lazy && !hidden {
                self.lazy_grid(e, s, only, inner, place, origin)
            } else {
                self.eager_grid(e, s, inner, place, origin)
            };
        }
        let width = if horizontal { inner.height } else { inner.width };
        let axis = Axis {
            horizontal,
            width,
            spacing: or(s.spacing, 0.0),
            proposal: if horizontal { size(INF, width) } else { size(width, INF) },
            origin,
        };
        let row_band = self.visible_band(e, horizontal, true);
        if lazy && !hidden {
            let rows = self.rows(only);
            if rows.valid
                && rows.offsets.len() == rows.count()
                && rows.base == 0.0
                && self.fast_lazy(only, &axis, place, row_band)
            {
                if !place {
                    self.defer_placement(e, only);
                }
                let cross = if width.is_finite() { width } else { self.realized_cross(only, &axis) };
                return axis.answer(self.rows(only).total, cross);
            }
        }
        let mut walk = Walk {
            y: 0.0,
            cross: 0.0,
            first: true,
            single: lazy,
            sections: !lazy && width.is_finite(),
            band: self.visible_band(e, horizontal, false),
            row_band,
        };
        for i in 0..kids.len() {
            self.visit(e, self.id(kids, i), &axis, place, &mut walk);
        }
        if lazy {
            self.list_walks += 1;
            let rows = self.rows_mut(only);
            rows.base = 0.0;
            rows.valid = true;
            rows.clear_reflow();
            rows.total = walk.y;
        }
        axis.answer(walk.y, walk.cross)
    }

    fn put(&mut self, c: u32, axis: &Axis, place: bool, walk: &mut Walk) {
        let answer = self.size(c, axis.proposal);
        let (main, cross) = axis.split(answer);
        if place {
            self.place(c, axis.frame(walk.y, main, cross));
        }
        walk.y += main;
        walk.cross = max(walk.cross, cross);
    }

    fn visit(&mut self, e: u32, c: u32, axis: &Axis, place: bool, walk: &mut Walk) {
        if self.style(c).has(flag::HIDDEN) {
            if self.is_lazy(c) {
                let sections = walk.sections;
                let rows = self.rows_mut(c);
                rows.offsets_placed = false;
                if sections {
                    rows.valid = false;
                }
            }
            return;
        }
        if self.is_lazy(c) {
            self.visit_rows(e, c, axis, place, walk);
        } else if self.n(c).kind.transparent() {
            let kids = self.n(c).kids;
            for i in 0..kids.len() {
                self.visit(e, self.id(kids, i), axis, place, walk);
            }
        } else {
            if !walk.first {
                walk.y += axis.spacing;
            }
            walk.first = false;
            let frame = self.n(c).frame;
            if let Some(b) = walk.band
                && !is_zero(frame)
            {
                let (length, cross) = axis.split(size(frame.width, frame.height));
                if walk.y + length < b.lo || walk.y > b.hi {
                    if place {
                        self.m(c).bits |= bit::PENDING;
                    }
                    self.mark_deferred(e);
                    walk.y += length;
                    walk.cross = max(walk.cross, cross);
                    return;
                }
            }
            self.put(c, axis, place, walk);
        }
    }

    fn visit_rows(&mut self, e: u32, c: u32, axis: &Axis, place: bool, walk: &mut Walk) {
        let rows = self.rows(c);
        let n = rows.count();
        let base = if walk.first { walk.y } else { walk.y + axis.spacing };
        if walk.sections && n > 0 && rows.valid && rows.offsets.len() == n && rows.heights.len() == n {
            if rows.base != base {
                let by = base - rows.base;
                self.rows_mut(c).shift(by);
            }
            if self.fast_lazy(c, axis, place, walk.row_band) {
                if !place {
                    self.defer_placement(e, c);
                }
                walk.first = false;
                walk.y = self.rows(c).total;
                return;
            }
        }
        let rows = self.rows_mut(c);
        let resized = rows.offsets.len() != n || rows.heights.len() != n;
        if rows.offsets.len() != n {
            rows.offsets.clear();
            rows.offsets.resize(n, 0.0);
        }
        if rows.heights.len() != n {
            rows.heights.clear();
            rows.heights.resize(n, 0.0);
        }
        rows.full_grid = false;
        let mut estimate = rows.estimate;
        for i in 0..n {
            if estimate != 0.0 {
                break;
            }
            let row = self.rows(c).elements[i];
            if row != NIL && !self.waits_for_rows(row) {
                let laid = self.laid(row);
                for k in 0..laid.len() {
                    let answer = self.size(self.id(laid, k), axis.proposal);
                    estimate += axis.split(answer).0;
                }
            }
        }
        for i in 0..n {
            if !walk.first {
                walk.y += axis.spacing;
            }
            walk.first = false;
            let start = walk.y;
            let row = self.rows(c).elements[i];
            self.rows_mut(c).offsets[i] = start;
            if row != NIL {
                let laid = self.laid(row);
                for k in 0..laid.len() {
                    self.put(self.id(laid, k), axis, place, walk);
                }
            }
            if row != NIL && !self.waits_for_rows(row) {
                self.rows_mut(c).heights[i] = stored(walk.y - start);
            } else {
                walk.y = start + known(self.rows(c).heights[i], if estimate > 0.0 { estimate } else { DEFAULT_ROW });
            }
        }
        if walk.sections {
            self.list_walks += 1;
        }
        let y = walk.y;
        let rows = self.rows_mut(c);
        rows.estimate = estimate;
        rows.offsets_placed = true;
        if n > 0 || resized {
            rows.placed = false;
        }
        if walk.sections {
            rows.base = base;
            rows.valid = true;
            rows.clear_reflow();
            rows.total = if n > 0 { y } else { base };
        } else if !walk.single {
            rows.invalidate_offsets();
        }
    }

    fn realized_cross(&mut self, c: u32, axis: &Axis) -> f64 {
        let mut cross = 0.0;
        let kids = self.n(c).kids;
        for r in 0..kids.len() {
            let row = self.id(kids, r);
            let laid = self.laid(row);
            for k in 0..laid.len() {
                let answer = self.size(self.id(laid, k), axis.proposal);
                cross = max(cross, axis.split(answer).1);
            }
        }
        cross
    }

    fn place_rows(&mut self, c: u32, axis: &Axis, placements: &[(u32, u32, f64, f64)]) {
        for &(view, i, y, length) in placements {
            let main = self.rows(c).offsets[i as usize] + y;
            let cross = axis.split(self.n(view).answer).1;
            self.place(view, axis.frame(main, length, cross));
        }
    }

    fn fast_lazy(&mut self, c: u32, axis: &Axis, place: bool, band: Option<Band>) -> bool {
        let extent = match self.host(c) {
            Some(host) if axis.horizontal && self.n(host).has(bit::RTL) => self.n(host).frame.width,
            _ => axis.width,
        };
        let rows = self.rows(c);
        let count = rows.count();
        if rows.heights.len() != count || rows.offsets.len() != count {
            return false;
        }
        let full = rows.estimate == 0.0
            || !rows.placed
            || rows.placed_proposal != axis.proposal
            || (place && (rows.placed_origin != axis.origin || rows.placed_width != extent));
        let band = band.filter(|_| rows.estimate > 0.0);
        let had_estimate = rows.estimate != 0.0;
        let estimate = rows.resolved_estimate();
        if !place && rows.placed_proposal != axis.proposal {
            self.rows_mut(c).placed = false;
        }
        let mut placements = std::mem::take(&mut self.placements);
        let mut changed = std::mem::take(&mut self.changed);
        let mut processed = std::mem::take(&mut self.processed);
        let done = self.fast_rows(
            c,
            axis,
            place,
            band,
            Fast { full, had_estimate, estimate, extent, count },
            &mut placements,
            &mut changed,
            &mut processed,
        );
        placements.clear();
        changed.clear();
        processed.clear();
        self.placements = placements;
        self.changed = changed;
        self.processed = processed;
        done
    }

    #[allow(clippy::too_many_arguments)]
    fn fast_rows(
        &mut self,
        c: u32,
        axis: &Axis,
        place: bool,
        band: Option<Band>,
        fast: Fast,
        placements: &mut Vec<(u32, u32, f64, f64)>,
        changed: &mut Vec<(u32, f64)>,
        processed: &mut Vec<u32>,
    ) -> bool {
        let Fast { full, had_estimate, estimate, extent, count } = fast;
        let mut first_row = (NONE_ROW, 0.0);
        let kids = self.n(c).kids;
        for n in 0..kids.len() {
            let row = self.id(kids, n);
            if !full && !self.n(row).has(bit::BELOW) {
                continue;
            }
            let i = self.n(row).row as usize;
            if i >= count {
                return false;
            }
            if let Some(b) = band
                && self.is_outside(row, i, c, b)
            {
                if place {
                    self.m(row).bits |= bit::PENDING;
                }
                self.mark_deferred(c);
                continue;
            }
            if place {
                processed.push(row);
            }
            let mut height = 0.0;
            let laid = self.laid(row);
            for k in 0..laid.len() {
                let view = self.id(laid, k);
                let answer = self.size(view, axis.proposal);
                let main = axis.split(answer).0;
                if place {
                    placements.push((view, i as u32, height, main));
                }
                height += main;
            }
            if self.waits_for_rows(row) {
                continue;
            }
            let old = self.rows(c).heights[i];
            if height == known(old, estimate) {
                self.rows_mut(c).heights[i] = stored(height);
            } else {
                changed.push((i as u32, stored(height)));
                if is_measured(old) {
                    self.rows_resized = true;
                }
            }
            if !had_estimate && height > 0.0 && i < first_row.0 {
                first_row = (i, height);
            }
        }
        if !had_estimate && first_row.1 > 0.0 {
            let rows = self.rows_mut(c);
            rows.estimate = first_row.1;
            if first_row.1 != estimate {
                for &(i, height) in changed.iter() {
                    rows.heights[i as usize] = height;
                }
                rows.clear_reflow();
                rows.refill(axis.spacing);
                if place {
                    self.place_rows(c, axis, placements);
                    self.finish_rows(c, processed, axis, extent);
                } else {
                    rows.placed = false;
                }
                self.rows_mut(c).sync_total();
                return true;
            }
        }
        let rows = self.rows_mut(c);
        let mut from = NONE_ROW;
        let mut through = 0;
        for &(i, height) in changed.iter() {
            rows.heights[i as usize] = height;
            from = from.min(i as usize);
            through = through.max(i as usize);
        }
        if rows.reflow_from != NONE_ROW {
            if let Some(end) = count.checked_sub(1) {
                from = from.min(rows.reflow_from.min(end));
                through = through.max(rows.reflow_through.unwrap_or(0).min(end));
            }
            rows.clear_reflow();
        }
        if from != NONE_ROW {
            let mut start = rows.base;
            if from > 0 {
                start = rows.offsets[from - 1] + known(rows.heights[from - 1], estimate) + axis.spacing;
            }
            let last = through.max(from);
            let shifted = rows.reflow(from, start, last, axis.spacing);
            rows.place_from = rows.place_from.min(from);
            rows.place_through = if shifted {
                Some(NONE_ROW)
            } else {
                Some(rows.place_through.map_or(last, |p| p.max(last)))
            };
        }
        if place {
            self.place_rows(c, axis, placements);
            let rows = self.rows(c);
            if !full && rows.place_from != NONE_ROW {
                let start = rows.place_from;
                let stop = rows.place_through;
                for n in 0..kids.len() {
                    let row = self.id(kids, n);
                    let i = self.n(row).row as usize;
                    if self.n(row).has(bit::BELOW) || i >= count || i < start || stop.is_none_or(|s| i > s) {
                        continue;
                    }
                    if let Some(b) = band
                        && self.is_outside(row, i, c, b)
                    {
                        self.m(row).bits |= bit::PENDING;
                        self.mark_deferred(c);
                        continue;
                    }
                    let mut y = self.rows(c).offsets[i];
                    let top = y;
                    let mut inside = 0.0;
                    let laid = self.laid(row);
                    for k in 0..laid.len() {
                        let view = self.id(laid, k);
                        let answer = self.size(view, axis.proposal);
                        let (main, _) = axis.split(answer);
                        let cross = axis.split(self.n(view).answer).1;
                        self.place(view, axis.frame(y, main, cross));
                        inside += main;
                        y = top + inside;
                    }
                }
            }
            self.finish_rows(c, processed, axis, extent);
        }
        self.rows_mut(c).sync_total();
        true
    }

    fn finish_rows(&mut self, c: u32, processed: &[u32], axis: &Axis, extent: f64) {
        for &row in processed {
            self.m(row).bits &= !bit::PENDING;
        }
        self.rows_mut(c).finish_placement(axis.origin, extent, axis.proposal);
    }

    fn cells(&self, s: &LayoutStyle, width: f64) -> Cells {
        let spacing = or(s.spacing, 8.0);
        let columns = s.columns as f64;
        let mut total = if width.is_finite() { width } else { columns * 80.0 + spacing * (columns - 1.0) };
        if s.width.is_finite() {
            total = min(total, max(0.0, s.width - s.padding.horizontal()));
        }
        let columns = grid_columns(s, total, spacing);
        Cells {
            columns,
            width: max(0.0, (total - spacing * (columns - 1) as f64) / columns as f64),
            spacing,
            row_spacing: or(s.row_spacing, spacing),
            total,
            height: s.cell_height,
        }
    }

    fn lazy_grid(&mut self, e: u32, s: &LayoutStyle, c: u32, inner: Size, place: bool, origin: Point) -> Size {
        let g = self.cells(s, inner.width);
        let count = self.rows(c).count();
        if self.rows(c).heights.len() != count {
            let rows = self.rows_mut(c);
            rows.heights.clear();
            rows.heights.resize(count, 0.0);
            rows.full_grid = false;
        }
        let previous = self.rows(c).cells;
        let geometry_changed = previous != Some(g);
        if geometry_changed {
            if previous.is_some() {
                self.capture_grid_anchor(c, false);
            }
            self.rows_mut(c).cells = Some(g);
        }
        let uniform = g.height > 0.0;
        if uniform && geometry_changed {
            self.rows_mut(c).estimate = g.height;
        }
        let rows = self.rows(c);
        let fixed_axis = uniform
            && previous.is_some_and(|p| {
                p.columns == g.columns && p.row_spacing == g.row_spacing && p.height == g.height
            });
        let has_sections = !rows.headers.is_empty();
        let sized = rows.offsets.len() == count;
        let refill_all = (geometry_changed && (!fixed_axis || has_sections)) || !rows.valid || !sized;
        let proposal = size(g.width, if uniform { g.height } else { INF });
        let header_proposal = size(g.total, INF);
        let cells_changed = geometry_changed
            || !rows.placed
            || rows.placed_width != g.total
            || rows.placed_proposal != proposal;
        let full = refill_all || cells_changed || (place && rows.placed_origin != origin);
        let measure_all = refill_all || !rows.placed;
        let same_columns = previous.is_none_or(|p| p.columns == g.columns);
        let measures_in_band = rows.valid && sized && same_columns;
        let (estimate0, header0) = (rows.estimate, rows.header_estimate);
        let estimate = if uniform { g.height } else { rows.resolved_estimate() };
        let header_estimate = if header0 > 0.0 { header0 } else { estimate };
        let mut band = self.visible_band(e, false, false);
        let measure_band = band.filter(|_| measures_in_band);
        let mut changed_from = NONE_ROW;
        let width_changed = !uniform && previous.is_some_and(|p| p.width != g.width);
        let mut first_cell = 0.0;
        let mut cell_height_changed = false;
        let mut unsettled = std::mem::take(&mut self.processed);
        unsettled.clear();
        for &row in self.children(c) {
            if measure_all || self.n(row).has(bit::BELOW) {
                unsettled.push(row);
            }
        }
        for &row in &unsettled {
            let i = self.n(row).row as usize;
            if i >= count {
                continue;
            }
            let header = has_sections && self.rows(c).section_start(i).1;
            let guess = if header { header_estimate } else { estimate };
            if let Some(b) = measure_band
                && row != self.rows(c).pinned
            {
                let y = self.rows(c).offsets[i];
                if y + known(self.rows(c).heights[i], guess) < b.lo || y > b.hi {
                    if place {
                        self.m(row).bits |= bit::PENDING;
                    }
                    self.mark_deferred(c);
                    continue;
                }
            }
            if place && !refill_all && !self.n(row).has(bit::BELOW) && is_measured(self.rows(c).heights[i]) {
                continue;
            }
            let mut height = 0.0;
            if uniform && !header {
                height = g.height;
            } else {
                let laid = self.laid(row);
                for k in 0..laid.len() {
                    let view = self.id(laid, k);
                    height += self.size(view, if header { header_proposal } else { proposal }).height;
                }
                if self.waits_for_rows(row) {
                    continue;
                }
            }
            let rows = self.rows_mut(c);
            if header {
                if rows.header_estimate == 0.0 && height > 0.0 {
                    rows.header_estimate = height;
                }
            } else {
                if first_cell == 0.0 && height > 0.0 {
                    first_cell = height;
                }
                if rows.estimate == 0.0 && height > 0.0 {
                    rows.estimate = height;
                }
            }
            let old = rows.heights[i];
            let measured = is_measured(old);
            if !measured || old != height {
                rows.heights[i] = stored(height);
                rows.full_grid = false;
                let hidden_by_sibling = measured
                    && !uniform
                    && !refill_all
                    && rows.has_taller_sibling(max(old, height), i, g.columns);
                if i < changed_from && (measured || height != guess) && !hidden_by_sibling {
                    changed_from = i;
                }
                if measured {
                    self.rows_resized = true;
                    cell_height_changed |= !header && width_changed;
                }
            }
        }
        let rows = self.rows_mut(c);
        if width_changed && first_cell > 0.0 && (cell_height_changed || rows.estimate != first_cell) {
            rows.estimate = first_cell;
            let elements = std::mem::take(&mut rows.elements);
            rows.each_cell(|i, old| if elements[i] == NIL { 0.0 } else { old });
            rows.elements = elements;
            changed_from = 0;
        }
        if uniform && previous.is_some_and(|p| p.height != g.height) {
            rows.each_cell(|_, old| if is_measured(old) { g.height } else { 0.0 });
        }
        if (estimate0 == 0.0 && rows.estimate != 0.0) || (header0 == 0.0 && rows.header_estimate != 0.0) {
            changed_from = 0;
        }
        if rows.reflow_from != NONE_ROW {
            changed_from = changed_from.min(rows.reflow_from);
            rows.clear_reflow();
        }
        let reuse = refill_all
            && fixed_axis
            && rows.full_grid
            && rows.valid
            && rows.offsets.len() == count
            && changed_from == NONE_ROW;
        if refill_all {
            changed_from = 0;
        }
        if changed_from != NONE_ROW {
            if !reuse {
                rows.fill_grid(changed_from, &g);
                rows.valid = true;
            }
            let start = rows.row_start(changed_from.min(count.saturating_sub(1)));
            rows.place_from = rows.place_from.min(start);
            if !reuse {
                self.list_walks += 1;
            }
            if !place && !self.n(e).has(bit::NEEDS) {
                self.m(e).bits |= bit::NEEDS;
                self.flag_above(e);
            }
        }
        if place {
            if self.rows(c).anchor.is_some() {
                self.restore_grid_anchor(c);
                band = self.visible_band(e, false, false);
            }
            let start = if full { 0 } else { self.rows(c).place_from };
            if full || start != NONE_ROW {
                unsettled.clear();
                unsettled.extend_from_slice(self.children(c));
            }
            for &row in &unsettled {
                self.place_cell(c, row, &g, start, count, band, origin, proposal, header_proposal, full);
            }
            let rows = self.rows_mut(c);
            rows.placed = true;
            rows.place_from = NONE_ROW;
            rows.placed_origin = origin;
            rows.placed_width = g.total;
            rows.placed_proposal = proposal;
        }
        unsettled.clear();
        self.processed = unsettled;
        size(g.total, self.rows(c).total)
    }

    #[allow(clippy::too_many_arguments)]
    fn place_cell(
        &mut self,
        c: u32,
        row: u32,
        g: &Cells,
        start: usize,
        count: usize,
        band: Option<Band>,
        origin: Point,
        proposal: Size,
        header_proposal: Size,
        full: bool,
    ) {
        let i = self.n(row).row as usize;
        if i >= count || !(full || i >= start || self.n(row).has(bit::BELOW)) {
            return;
        }
        let uniform = g.height > 0.0;
        let rows = self.rows(c);
        let column = rows.column(i, g.columns);
        let y = rows.offsets[i];
        if let Some(b) = band
            && row != rows.pinned
        {
            let estimate = if uniform { g.height } else { rows.resolved_estimate() };
            let guess = if column.is_none() && rows.header_estimate > 0.0 {
                rows.header_estimate
            } else {
                estimate
            };
            if y + known(rows.heights[i], guess) < b.lo || y > b.hi {
                self.m(row).bits |= bit::PENDING;
                self.mark_deferred(c);
                return;
            }
        }
        let x = origin.x + column.map_or(0.0, |at| g.x(at));
        let w = if column.is_none() { g.total } else { g.width };
        let mut y = origin.y + y;
        let laid = self.laid(row);
        for k in 0..laid.len() {
            let view = self.id(laid, k);
            let s = self.style(view);
            let fills = s.fills_column();
            let owns_height = !s.height.is_nan() || !s.height_share.is_nan() || s.max_height.is_finite();
            if column.is_some()
                && laid.len() == 1
                && uniform
                && fills
                && !owns_height
                && s.min_width.is_nan()
                && s.min_height.is_nan()
                && !s.boxed()
            {
                let frame = rect(x, y, w, g.height);
                if !self.settled(view, frame) {
                    self.place(view, frame);
                }
                if !self.n(view).has(bit::MEASURED) {
                    self.m(view).remembered(proposal, size(w, g.height), WidthRange::Exact);
                }
                break;
            }
            let answer = self.size(view, if column.is_none() { header_proposal } else { proposal });
            let height =
                if column.is_some() && laid.len() == 1 && uniform && !owns_height { g.height } else { answer.height };
            let frame = rect(x, y, if fills { w } else { min(answer.width, w) }, height);
            if !self.settled(view, frame) {
                self.place(view, frame);
            }
            y += answer.height;
        }
        self.m(row).bits &= !bit::PENDING;
    }

    fn eager_grid(&mut self, e: u32, s: &LayoutStyle, inner: Size, place: bool, origin: Point) -> Size {
        let g = self.cells(s, inner.width);
        let kids = self.laid(e);
        let uniform = g.height > 0.0;
        let proposal = size(g.width, if uniform { g.height } else { INF });
        let mut y = 0.0;
        let mut start = 0;
        while start < kids.len() {
            let end = (start + g.columns).min(kids.len());
            let mut height = if uniform { g.height } else { 0.0 };
            if !uniform {
                for i in start..end {
                    height = max(height, self.size(self.id(kids, i), proposal).height);
                }
            }
            if place {
                for i in start..end {
                    let c = self.id(kids, i);
                    let answer = self.size(c, proposal);
                    let cs = self.style(c);
                    let w = if cs.fills_column() { g.width } else { min(answer.width, g.width) };
                    let owns = !cs.height.is_nan() || !cs.height_share.is_nan() || cs.max_height.is_finite();
                    let h = if uniform && !owns { g.height } else { answer.height };
                    self.place(c, rect(origin.x + g.x(i - start), origin.y + y, w, h));
                }
            }
            y += height + g.row_spacing;
            start = end;
        }
        size(g.total, if kids.is_empty() { 0.0 } else { max(0.0, y - g.row_spacing) })
    }
}

#[derive(Clone, Copy)]
struct Fast {
    full: bool,
    had_estimate: bool,
    estimate: f64,
    extent: f64,
    count: usize,
}

