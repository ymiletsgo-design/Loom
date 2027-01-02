use super::box_model::Size;
use super::engine::{Band, Centering, INF, Layout, Measurer, Pass, is_zero, rect, same_size, size, ulp};
use super::style::{Align, Justify, LayoutStyle, flag, max, min, or};
use super::tree::{Kind, Point, Span, WidthRange, bit};
use std::cmp::Ordering;

struct Flex {
    grow: f64,
    floor: f64,
    limit: f64,
}

impl Layout {
    fn flex(&self, c: u32, vertical: bool) -> Flex {
        let s = self.style(c);
        let margin = if vertical { s.margin.vertical() } else { s.margin.horizontal() };
        let (least, most) =
            if vertical { (s.min_height, s.max_height) } else { (s.min_width, s.max_width) };
        let limit = if most.is_nan() { INF } else { most + margin };
        Flex {
            grow: max(s.grow, if self.n(c).kind == Kind::Spacer || s.grow == 0.0 { 1.0 } else { 0.0 }),
            floor: if least.is_nan() { 0.0 } else { min(least + margin, limit) },
            limit,
        }
    }

    fn column_band(&mut self, e: u32, s: &LayoutStyle, kids: Span) -> Option<Band> {
        if !s.height.is_nan()
            || !s.min_height.is_nan()
            || !s.max_height.is_nan()
            || !s.height_share.is_nan()
            || !s.aspect.is_nan()
        {
            return None;
        }
        let band = self.visible_band(e, false, false)?;
        for i in 0..kids.len() {
            let c = self.id(kids, i);
            if !self.style(c).height_share.is_nan() || self.is_flexible(c, true) {
                return None;
            }
        }
        Some(band)
    }

    fn is_height_independent_row(&self, s: &LayoutStyle, kids: Span) -> bool {
        if !s.height.is_nan()
            || !s.max_height.is_nan()
            || !s.min_height.is_nan()
            || !s.aspect.is_nan()
            || !s.height_share.is_nan()
        {
            return false;
        }
        self.lists.slice(kids).iter().all(|&c| {
            let cs = self.style(c);
            cs.aspect.is_nan()
                && cs.max_height != INF
                && cs.height_share.is_nan()
                && (cs.height.is_finite() || (self.n(c).kind == Kind::Text && cs.height_free()))
        })
    }

    fn known_ideal_width(&self, c: u32, proposal: Size) -> Option<f64> {
        let node = self.n(c);
        if !node.has(bit::MEASURED) {
            return None;
        }
        if node.proposal == proposal {
            return Some(node.answer.width);
        }
        let memo = self.memo(c)?;
        if memo.count > 0 && memo.proposal1 == proposal {
            Some(memo.answer1.width)
        } else if memo.count > 1 && memo.proposal2 == proposal {
            Some(memo.answer2.width)
        } else {
            None
        }
    }
}

impl<M: Measurer> Pass<'_, M> {
    pub fn column(
        &mut self,
        e: u32,
        s: &LayoutStyle,
        inner: Size,
        place: bool,
        origin: Point,
        range: &mut WidthRange,
    ) -> Size {
        let spacing = or(s.spacing, 8.0);
        let kids = self.laid(e);
        if !self.visible_resize_only && !kids.is_empty() {
            if !place && inner.height == INF {
                return self.measure_column(e, kids, inner, spacing, range);
            }
            if place
                && !self.right_to_left
                && kids.len() > 1
                && self.n(self.id(kids, 0)).answer.width == inner.width
                && self.place_natural_column(kids, inner, spacing, origin)
            {
                return inner;
            }
        }
        self.stack(e, s, inner, true, spacing, place, origin, range)
    }

    fn measure_column(&mut self, e: u32, kids: Span, inner: Size, spacing: f64, range: &mut WidthRange) -> Size {
        let mut height = (kids.len() - 1) as f64 * spacing;
        let mut width = 0.0;
        for i in 0..kids.len() {
            let c = self.id(kids, i);
            let answer = self.size(c, inner);
            width = max(width, answer.width);
            height += answer.height;
            if inner.width.is_finite() && self.takes_share(c, false) {
                width = max(width, inner.width);
            }
        }
        if width < inner.width && inner.width.is_finite() && self.can_narrow(e, kids, inner.width) {
            *range = WidthRange::Narrower;
        }
        size(width, height)
    }

    fn place_natural_column(&mut self, kids: Span, inner: Size, spacing: f64, origin: Point) -> bool {
        let proposal = size(inner.width, INF);
        let mut height = (kids.len() - 1) as f64 * spacing;
        for i in 0..kids.len() {
            let c = self.id(kids, i);
            let node = self.n(c);
            if !node.has(bit::MEASURED)
                || node.has(bit::DIRECTION)
                || node.proposal != proposal
                || node.answer.width != inner.width
                || self.style(c).boxed()
                || self.is_flexible(c, true)
            {
                return false;
            }
            height += self.n(c).answer.height;
        }
        if height != inner.height {
            return false;
        }
        let base = self.sizes.len();
        for i in 0..kids.len() {
            let answer = self.n(self.id(kids, i)).answer;
            self.sizes.push(answer);
        }
        let mut y = origin.y;
        for i in 0..kids.len() {
            let c = self.id(kids, i);
            let frame = rect(origin.x, y, inner.width, self.sizes[base + i].height);
            let node = self.n(c);
            if node.has(bit::PENDING) || !same_size(node.frame, frame) {
                self.place(c, frame);
            } else if node.frame.x != frame.x || node.frame.y != frame.y {
                self.mark_moved(c);
                self.put(c, frame);
            }
            y += frame.height + spacing;
        }
        self.sizes.truncate(base);
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stack(
        &mut self,
        e: u32,
        s: &LayoutStyle,
        inner: Size,
        vertical: bool,
        spacing: f64,
        place: bool,
        origin: Point,
        range: &mut WidthRange,
    ) -> Size {
        let kids = self.laid(e);
        if kids.is_empty() {
            return Size::default();
        }
        let starts = !vertical && s.has(flag::BASELINE) && !self.in_baseline_pass;
        if starts {
            self.in_baseline_pass = true;
        }
        let base = self.sizes.len();
        let answer = if vertical {
            self.stack_in::<true>(e, s, kids, inner, spacing, Some(place), origin, range, base)
        } else {
            self.stack_in::<false>(e, s, kids, inner, spacing, Some(place), origin, range, base)
        };
        self.sizes.truncate(base);
        if starts {
            self.in_baseline_pass = false;
            self.baseline_slots.clear();
        }
        answer
    }

    pub fn allocated_row_baseline(
        &mut self,
        e: u32,
        s: &LayoutStyle,
        kids: Span,
        inner: Size,
        depth: usize,
    ) -> Option<f64> {
        let count = kids.len();
        let base = self.sizes.len();
        let saved = self
            .baseline_slots
            .iter()
            .position(|(row, proposal, sizes)| *row == e && *proposal == inner && sizes.len() == count);
        if let Some(slot) = saved {
            let sizes = std::mem::take(&mut self.baseline_slots[slot].2);
            self.sizes.extend_from_slice(&sizes);
            self.baseline_slots[slot].2 = sizes;
        } else {
            let spacing = or(s.spacing, if self.n(e).kind == Kind::Button { 6.0 } else { 8.0 });
            let mut range = WidthRange::Exact;
            self.stack_in::<false>(e, s, kids, inner, spacing, None, Point::default(), &mut range, base);
            if self.in_baseline_pass {
                let saved = self.sizes[base..base + count].to_vec();
                self.baseline_slots.push((e, inner, saved));
            }
        }
        let lead = self.first_sharing(kids).unwrap_or(0);
        let mut has_baseline = false;
        let mut ascent = 0.0;
        for i in lead..count {
            let c = self.id(kids, i);
            if i == lead || self.shares_baseline(c) {
                let own = self.sizes[base + i];
                let line = match self.first_baseline(c, own, depth + 1) {
                    Some(b) => {
                        has_baseline = true;
                        b
                    }
                    None => own.height,
                };
                ascent = max(ascent, line);
            }
        }
        self.sizes.truncate(base);
        has_baseline.then_some(ascent)
    }

    #[allow(clippy::too_many_arguments)]
    fn stack_in<const V: bool>(
        &mut self,
        e: u32,
        s: &LayoutStyle,
        kids: Span,
        inner: Size,
        spacing: f64,
        place: Option<bool>,
        origin: Point,
        range: &mut WidthRange,
        base: usize,
    ) -> Size {
        let placing = place == Some(true);
        let count = kids.len();
        let main_avail = if V { inner.height } else { inner.width };
        let cross_avail = if V { inner.width } else { inner.height };
        let total_spacing = spacing * (count - 1) as f64;
        let along = |main: f64| if V { size(cross_avail, main) } else { size(main, cross_avail) };
        let main = |s: Size| if V { s.height } else { s.width };
        let mut used = total_spacing;
        let mut percent_fill = false;
        let mut ideal_fits: Option<(f64, f64)> = None;
        let mut any_deferred = false;
        let narrows = !placing && !s.has(flag::BASELINE) && s.accepts_width_range(false);
        self.sizes.resize(base + count, Size::default());
        let flexible = self.indices.len();
        let flags = self.flags.len();
        let band = if V && self.visible_resize_only { self.column_band(e, s, kids) } else { None };
        if V || !main_avail.is_finite() {
            let mut y = 0.0;
            if band.is_some() {
                self.flags.resize(flags + count, false);
            }
            for i in 0..count {
                let c = self.id(kids, i);
                if main_avail.is_finite() && self.is_flexible(c, V) {
                    self.indices.push(i as u32);
                    continue;
                }
                if let Some(b) = band {
                    let node = self.n(c);
                    if !is_zero(node.frame) && node.kind != Kind::Spacer {
                        let margin = self.style(c).margin;
                        let length = node.frame.height + margin.vertical();
                        if y + length < b.lo || y > b.hi {
                            self.sizes[base + i] =
                                size(min(node.frame.width + margin.horizontal(), cross_avail), length);
                            self.flags[flags + i] = true;
                            any_deferred = true;
                            used += length;
                            y += length + spacing;
                            continue;
                        }
                    }
                }
                let offered = self.percent_main(c, V, main_avail);
                percent_fill |= offered.is_finite();
                let answer = self.size(c, along(offered));
                self.sizes[base + i] = answer;
                used += main(answer);
                y += main(answer) + spacing;
            }
            if any_deferred {
                self.mark_deferred(e);
            }
        } else {
            let shrinkable = self.flags.len();
            self.flags.resize(shrinkable + count, false);
            let mut shrinks = 0;
            let mut only = 0;
            let mut spacer_minimum = 0.0;
            for i in 0..count {
                let c = self.id(kids, i);
                if self.is_flexible(c, false) {
                    if self.n(c).kind == Kind::Spacer {
                        spacer_minimum += max(0.0, self.flex(c, false).floor);
                    }
                    self.indices.push(i as u32);
                } else if self.is_rigid(c) {
                    let offered = self.percent_main(c, false, main_avail);
                    percent_fill |= offered.is_finite();
                    let answer = self.size(c, along(offered));
                    self.sizes[base + i] = answer;
                    used += answer.width;
                } else {
                    self.flags[shrinkable + i] = true;
                    only = i;
                    shrinks += 1;
                }
            }
            let narrows = narrows && self.indices.len() == flexible && !percent_fill;
            let left = max(0.0, main_avail - used - spacer_minimum);
            let fits = |ideal: f64, used: f64| {
                ideal <= left || (ideal - left <= ulp(main_avail) * 4.0 && used != used.round())
            };
            if shrinks == 1 {
                let c = self.id(kids, only);
                let cap = left.floor();
                let cs = self.style(c);
                let simple = left == cap
                    && used == used.round()
                    && self.n(c).kind == Kind::Text
                    && !cs.has(flag::BOX | flag::BALANCE)
                    && cs.aspect.is_nan()
                    && cs.first_line_indent == 0.0;
                let answer;
                if simple {
                    let ideal = along(INF);
                    if let Some(w) = self.known_ideal_width(c, ideal).filter(|&w| w <= left) {
                        if narrows {
                            ideal_fits = Some((used, w));
                        }
                        self.size(c, ideal);
                        answer = self.size(c, along(w));
                    } else {
                        answer = self.size(c, along(cap));
                        if narrows && answer.width <= left && self.n(c).range != WidthRange::Exact {
                            ideal_fits = Some((used, answer.width));
                        }
                    }
                } else {
                    let w = self.size(c, along(INF)).width;
                    if fits(w, used) {
                        if narrows {
                            ideal_fits = Some((used, w));
                        }
                        answer = self.size(c, along(w));
                    } else {
                        answer = self.size(c, along(min(w, cap)));
                    }
                }
                self.sizes[base + only] = answer;
                used += answer.width;
            } else if shrinks > 1 {
                let mut ideal_sum = 0.0;
                for i in 0..count {
                    if self.flags[shrinkable + i] {
                        let c = self.id(kids, i);
                        let w = self.size(c, along(INF)).width;
                        self.sizes[base + i].width = w;
                        ideal_sum += w;
                    }
                }
                if fits(ideal_sum, used) {
                    if narrows {
                        ideal_fits = Some((used, ideal_sum));
                    }
                    for i in 0..count {
                        if self.flags[shrinkable + i] {
                            let c = self.id(kids, i);
                            let answer = self.size(c, along(self.sizes[base + i].width));
                            self.sizes[base + i] = answer;
                            used += answer.width;
                        }
                    }
                } else {
                    used = self.shrink(kids, base, shrinkable, left, used, cross_avail);
                }
            }
            self.flags.truncate(shrinkable);
        }
        let mut flex_count = self.indices.len() - flexible;
        if main_avail.is_finite() && flex_count > 0 {
            flex_count = self.grow::<V>(s, kids, base, flexible, max(0.0, main_avail - used), cross_avail);
        }
        self.indices.truncate(flexible);
        let Some(_) = place else {
            self.flags.truncate(flags);
            return Size::default();
        };

        let mut sum = 0.0;
        let mut cross = 0.0;
        for i in 0..count {
            let own = self.sizes[base + i];
            sum += main(own);
            cross = max(cross, if V { own.width } else { own.height });
            if cross_avail.is_finite() && self.takes_share(self.id(kids, i), !V) {
                cross = max(cross, cross_avail);
            }
        }
        if main_avail.is_finite() {
            used = total_spacing + sum;
        }
        if let Some((_, ideal)) = ideal_fits.filter(|&(fixed, ideal)| ideal <= max(0.0, used - fixed)) {
            debug_assert!(!ideal.is_nan());
            *range = if !V && self.is_height_independent_row(s, kids) {
                WidthRange::IdealBox
            } else {
                WidthRange::IdealRow
            };
        } else if V
            && !placing
            && band.is_none()
            && cross < cross_avail
            && cross_avail.is_finite()
            && self.can_narrow(e, kids, inner.width)
        {
            *range = WidthRange::Narrower;
        }
        let content_main = if percent_fill && used < main_avail { main_avail } else { used };
        let aligned = !V && s.has(flag::BASELINE);
        let lines = self.baselines.len();
        let mut ascent = 0.0;
        if aligned {
            self.baselines.resize(lines + count, f64::NAN);
            let mut descent = 0.0;
            for i in 0..count {
                let c = self.id(kids, i);
                if self.shares_baseline(c) {
                    let own = self.sizes[base + i];
                    let line = self.first_baseline(c, own, 0).unwrap_or(own.height);
                    self.baselines[lines + i] = line;
                    ascent = max(ascent, line);
                    descent = max(descent, own.height - line);
                }
            }
            cross = max(cross, ascent + descent);
        }
        if placing {
            let align = s.align.axis(if V { 0 } else { 1 });
            let cross_box = if cross_avail.is_finite() { cross_avail } else { cross };
            let free = if main_avail.is_finite() { main_avail - used } else { 0.0 };
            let mut pos = 0.0;
            let mut gap = spacing;
            if flex_count == 0 && !any_deferred {
                pos = self.justified_start(s, free);
                if free > 0.5 && s.justify == Justify::SpaceBetween && count > 1 {
                    gap += free / (count - 1) as f64;
                }
            }
            let pixel = s.has(flag::PIXEL_CENTER);
            let how = Centering {
                pixel,
                round: pixel && s.has(flag::ROUND_CENTER),
                exact: false,
                overflow: s.has(flag::OVERFLOW),
            };
            for i in 0..count {
                let c = self.id(kids, i);
                let mut own = self.sizes[base + i];
                if any_deferred && self.flags[flags + i] {
                    self.m(c).bits |= bit::PENDING;
                    pos += own.height + gap;
                    continue;
                }
                let line = if aligned { self.baselines[lines + i] } else { f64::NAN };
                if aligned && !line.is_nan() {
                    self.place(c, rect(origin.x + pos, origin.y + ascent - line, own.width, own.height));
                    pos += own.width + gap;
                    continue;
                }
                let cs = self.style(c);
                let a = cs.align_self.own(if V { 0 } else { 1 }).unwrap_or(align);
                let how = Centering { exact: self.fractional_frames && cs.has(flag::FRACTIONAL), ..how };
                let fills = a == Align::Stretch
                    || (if V { cs.max_width } else { cs.max_height }) == INF
                    || (self.n(c).kind == Kind::Divider && !self.limits_cross(c, V));
                let frame = if V {
                    if fills {
                        own.width = cross_box;
                    }
                    let x = self.offset_for(a, cross_box - own.width, how);
                    rect(origin.x + x, origin.y + pos, own.width, own.height)
                } else {
                    if fills {
                        own.height = cross_box;
                    }
                    let y = self.offset_for(a, cross_box - own.height, how);
                    rect(origin.x + pos, origin.y + y, own.width, own.height)
                };
                if !self.settled(c, frame) {
                    self.place(c, frame);
                }
                pos += main(own) + gap;
            }
        }
        self.baselines.truncate(lines);
        self.flags.truncate(flags);
        if V { size(cross, content_main) } else { size(content_main, cross) }
    }

    fn shrink(
        &mut self,
        kids: Span,
        base: usize,
        shrinkable: usize,
        left: f64,
        mut used: f64,
        cross: f64,
    ) -> f64 {
        let mut stack = [(0u32, 0usize, 0.0f64); 8];
        let mut stack_len = 0;
        let mut heap: Vec<(u32, usize, f64)> = Vec::new();
        for i in 0..kids.len() {
            if self.flags[shrinkable + i] {
                let c = self.id(kids, i);
                let item = (c, base + i, self.style(c).priority);
                if !heap.is_empty() {
                    heap.push(item);
                } else if stack_len < stack.len() {
                    stack[stack_len] = item;
                    stack_len += 1;
                } else {
                    heap.reserve(kids.len());
                    heap.extend_from_slice(&stack);
                    heap.push(item);
                }
            }
        }
        let order = if heap.is_empty() { &mut stack[..stack_len] } else { heap.as_mut_slice() };
        if let [a, b] = order[..] {
            let (wa, wb) = (self.sizes[a.1].width, self.sizes[b.1].width);
            let reversed = if a.2 != b.2 { b.2 > a.2 } else { wb < wa };
            let (first, second) = if reversed { (b, a) } else { (a, b) };
            let share = if a.2 != b.2 { left } else { (left / 2.0).floor() };
            let answer = self.size(first.0, size(min(self.sizes[first.1].width, share), cross));
            self.sizes[first.1] = answer;
            used += answer.width;
            let rest = (left - answer.width).floor();
            let answer = self.size(second.0, size(min(self.sizes[second.1].width, rest), cross));
            self.sizes[second.1] = answer;
            return used + answer.width;
        }
        order.sort_by(|a, b| {
            let widths = (self.sizes[a.1].width, self.sizes[b.1].width);
            b.2.partial_cmp(&a.2)
                .unwrap_or(Ordering::Equal)
                .then(widths.0.partial_cmp(&widths.1).unwrap_or(Ordering::Equal))
        });
        let mut remaining = left;
        let mut group_end = 0;
        for (position, &(c, slot, priority)) in order.iter().enumerate() {
            if position == group_end {
                group_end += 1;
                while group_end < order.len() && order[group_end].2 == priority {
                    group_end += 1;
                }
            }
            let count = order.len() - position;
            let lower = order.len() - group_end;
            let share = if lower > 0 && lower == count - 1 {
                remaining
            } else {
                (remaining / (count - lower) as f64).floor()
            };
            let answer = self.size(c, size(min(self.sizes[slot].width, share), cross));
            self.sizes[slot] = answer;
            remaining -= answer.width;
            used += answer.width;
        }
        used
    }

    fn grow<const V: bool>(
        &mut self,
        s: &LayoutStyle,
        kids: Span,
        base: usize,
        first: usize,
        mut free: f64,
        cross: f64,
    ) -> usize {
        let along = |main: f64| if V { size(cross, main) } else { size(main, cross) };
        let main = |s: Size| if V { s.height } else { s.width };
        let mut open = self.indices.len() - first;
        let mut total = 0.0;
        for k in 0..open {
            total += self.flex(self.id(kids, self.indices[first + k] as usize), V).grow;
        }
        let mut checked = usize::MAX;
        while checked != open {
            checked = open;
            let mut excess = 0.0;
            for k in 0..checked {
                let f = self.flex(self.id(kids, self.indices[first + k] as usize), V);
                let share = free * f.grow / total;
                excess += min(max(share, f.floor), f.limit) - share;
            }
            open = 0;
            for k in 0..checked {
                let i = self.indices[first + k];
                let c = self.id(kids, i as usize);
                let f = self.flex(c, V);
                let share = free * f.grow / total;
                let length = if excess > 0.0 { f.floor } else { f.limit };
                if if excess > 0.0 { length > share } else { length <= share } {
                    let answer = self.size(c, along(length));
                    let m = if excess > 0.0 && self.n(c).kind != Kind::Spacer {
                        max(main(answer), length)
                    } else {
                        length
                    };
                    self.sizes[base + i as usize] =
                        if V { size(answer.width, m) } else { size(m, answer.height) };
                    free = max(0.0, free - m);
                    total -= f.grow;
                    continue;
                }
                self.indices[first + open] = i;
                open += 1;
            }
        }
        let unit = if s.has(flag::PIXEL_SHARES) || self.interface_scale != 1.0 {
            max(1.0, self.scale)
        } else {
            1.0
        };
        let (free0, total0) = (free, total);
        for k in 0..open {
            if total.is_nan() || total <= 0.0 {
                break;
            }
            let i = self.indices[first + k] as usize;
            let c = self.id(kids, i);
            let f = self.flex(c, V);
            let share = if s.has(flag::CEIL_SHARES) {
                (free0 * f.grow / total0).ceil()
            } else {
                let points = free * f.grow / total;
                let pixels = points * unit;
                let whole = pixels.round();
                let snapped = if (whole - pixels).abs() <= ulp(pixels) * 2.0 {
                    whole
                } else {
                    pixels.floor()
                };
                let share = snapped / unit;
                if open == 1 && self.interface_scale != 1.0 { points } else { share }
            };
            let answer = self.size(c, along(share));
            let m = min(
                f.limit,
                if self.n(c).kind == Kind::Spacer { share } else { max(main(answer), share) },
            );
            self.sizes[base + i] = if V { size(answer.width, m) } else { size(m, answer.height) };
            free = max(0.0, free - m);
            total -= f.grow;
        }
        open
    }

    pub fn grid(&mut self, e: u32, s: &LayoutStyle, inner: Size, place: bool, origin: Point) -> Size {
        let kids = self.laid(e);
        let spacing = or(s.spacing, 8.0);
        let row_spacing = or(s.row_spacing, spacing);
        let width = if inner.width.is_finite() { inner.width } else { s.columns as f64 * 80.0 };
        let n = grid_columns(s, width, spacing);
        let column = max(0.0, (width - spacing * (n - 1) as f64) / n as f64);
        let fixed = s.cell_height > 0.0;
        let proposal = size(column, if fixed { s.cell_height } else { INF });
        let mut y = 0.0;
        let mut start = 0;
        while start < kids.len() {
            let end = (start + n).min(kids.len());
            let mut row_height = s.cell_height;
            if !fixed {
                row_height = 0.0;
                for i in start..end {
                    let c = self.id(kids, i);
                    row_height = max(row_height, self.size(c, proposal).height);
                }
            }
            if place {
                for i in start..end {
                    let c = self.id(kids, i);
                    let own = self.size(c, proposal);
                    let cs = self.style(c);
                    let w = if cs.fills_column() { column } else { min(own.width, column) };
                    let h = if cs.height.is_finite() { own.height } else { row_height };
                    let x = (i - start) as f64 * (column + spacing);
                    self.place(c, rect(origin.x + x, origin.y + y, w, h));
                }
            }
            y += row_height + row_spacing;
            start = end;
        }
        size(width, if kids.is_empty() { 0.0 } else { max(0.0, y - row_spacing) })
    }

    pub fn wrap(&mut self, e: u32, s: &LayoutStyle, inner: Size, place: bool, origin: Point) -> Size {
        let kids = self.laid(e);
        let spacing = or(s.spacing, 6.0);
        let finite = inner.width.is_finite();
        let limit = if finite { inner.width } else { f64::MAX };
        let (mut x, mut y, mut line, mut widest) = (0.0, 0.0, 0.0, 0.0);
        for i in 0..kids.len() {
            let c = self.id(kids, i);
            let cs = self.style(c);
            let shares = cs.has(flag::SHARE_W);
            let rest = if finite && (cs.width == INF || cs.max_width == INF) { cs.min_width } else { f64::NAN };
            if x > 0.0 && limit - x < rest {
                y += line + spacing;
                x = 0.0;
                line = 0.0;
            }
            let offered = if rest.is_nan() { inner.width } else { max(0.0, limit - x) };
            let mut own = self.size(c, size(offered, INF));
            if x > 0.0 && x + own.width > limit + ulp(limit) * 4.0 {
                y += line + spacing;
                x = 0.0;
                line = 0.0;
                if !rest.is_nan() {
                    own = self.size(c, size(inner.width, INF));
                }
            }
            if place {
                self.place(c, rect(origin.x + x, origin.y + y, own.width, own.height));
            }
            x += own.width + spacing;
            line = max(line, own.height);
            widest = max(widest, x - spacing);
            if finite && shares {
                widest = max(widest, inner.width);
            }
        }
        size(widest, y + line)
    }
}

pub(super) fn grid_columns(s: &LayoutStyle, width: f64, spacing: f64) -> usize {
    if s.min_cell_width <= 0.0 {
        return s.columns as usize;
    }
    let pitch = s.min_cell_width + spacing;
    let columns = if pitch == 0.0 { 1.0 } else { (width + spacing) / pitch };
    min(64.0, max(1.0, columns)) as usize
}

