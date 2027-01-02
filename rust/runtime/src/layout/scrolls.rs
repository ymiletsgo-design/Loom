use super::box_model::Size;
use super::engine::{INF, Layout, Measurer, Pass, rect, same_size, size};
use super::style::{Justify, LayoutStyle, flag, max, min, or};
use super::tree::{EMPTY_REVEAL, NIL, NO_REVEAL, Point, bit};
use crate::model::Frame;

fn centered_offset(f: Frame, viewport: f64, max_x: f64) -> f64 {
    min(max(f.x + f.width / 2.0 - viewport / 2.0, 0.0), max_x)
}

fn page_slot(page: usize, selected: usize) -> usize {
    if page > selected {
        selected + 1
    } else if page < selected {
        selected - 1
    } else {
        selected
    }
}

impl Layout {
    pub(super) fn has_pending_page(&mut self, e: u32) -> bool {
        if !self.is_pager(e) {
            return false;
        }
        let pages = self.laid(e);
        (0..pages.len()).any(|i| {
            let page = self.id(pages, i);
            let node = self.n(page);
            (!node.has(bit::MEASURED) || node.has(bit::PENDING | bit::DEFERRED)) && self.page_attached(e, page)
        })
    }

    pub fn hold_hidden_pages(&mut self, root: u32) {
        if !self.held.is_empty() {
            let mut held = std::mem::take(&mut self.tree.held);
            held.retain(|&e| {
                if !self.is_live(e) {
                    return false;
                }
                if self.holds_hidden_pages && self.hidden_page(e).is_some() && self.topmost(e) == root {
                    return true;
                }
                self.release_held(e);
                false
            });
            self.tree.held = held;
        }
        if !self.holds_hidden_pages || self.boundaries.is_empty() {
            return;
        }
        let mut boundaries = std::mem::take(&mut self.tree.boundaries);
        boundaries.retain(|boundary| {
            let e = boundary.element;
            if !self.is_live(e) {
                return false;
            }
            if self.n(e).has(bit::MEASURED) || self.hidden_page(e).is_none() || self.topmost(e) != root {
                return true;
            }
            if !self.n(e).has(bit::HELD) {
                self.m(e).bits |= bit::HELD;
                self.held.push(e);
            }
            false
        });
        self.tree.boundaries = boundaries;
    }

    fn release_held(&mut self, e: u32) {
        self.m(e).bits &= !bit::HELD;
        let parent = self.n(e).parent;
        if parent != NIL {
            self.invalidate_from(parent);
        }
    }

    pub fn release_held_layouts(&mut self, container: u32) {
        let mut held = std::mem::take(&mut self.tree.held);
        held.retain(|&e| {
            let mut at = e;
            while at != NIL && at != container {
                at = self.n(at).parent;
            }
            if at == container {
                self.release_held(e);
            }
            at != container
        });
        self.tree.held = held;
    }

    pub(super) fn reveal_pending_pages(&mut self, root: u32) {
        let mut parked = std::mem::take(&mut self.parked);
        parked.retain(|&pager| {
            if !self.is_live(pager)
                || !self.is_pager(pager)
                || self.topmost(pager) != root
                || self.scroll(pager).is_some_and(|s| s.measures_pages)
            {
                return false;
            }
            if !self.holds_hidden_pages {
                self.invalidate(pager);
                return false;
            }
            if self.has_pending_page(pager) {
                self.invalidate(pager);
            }
            let pages = self.laid(pager);
            (0..pages.len()).any(|i| {
                let page = self.id(pages, i);
                !self.page_attached(pager, page)
            })
        });
        self.parked = parked;
    }

    fn page_frame(&self, c: u32, slot: Frame) -> Frame {
        let m = self.style(c).margin;
        rect(
            slot.x + m.leading,
            slot.y + m.top,
            max(0.0, slot.width - m.horizontal()),
            max(0.0, slot.height - m.vertical()),
        )
    }

    fn park_page(&mut self, pager: u32, c: u32, slot: Frame) {
        if !self.parked.contains(&pager) {
            self.parked.push(pager);
        }
        let target = if self.style(c).has(flag::MARGIN) { self.page_frame(c, slot) } else { slot };
        let old = self.n(c).frame;
        if !same_size(old, target) {
            self.forget_measure(c);
            let node = self.m(c);
            node.bits |= bit::PENDING;
            if old.width != 0.0 || old.height != 0.0 {
                node.bits |= bit::DEFERRED;
            }
        }
        if old != target {
            self.put(c, target);
            self.m(c).bits |= bit::MOVED;
            self.touch(c);
        }
    }

    fn defer_page(&mut self, c: u32, slot: Frame) -> bool {
        let target = if self.style(c).has(flag::MARGIN) { self.page_frame(c, slot) } else { slot };
        let old = self.n(c).frame;
        if (old.width == 0.0 && old.height == 0.0) || same_size(old, target) {
            return false;
        }
        self.mark_deferred(c);
        if old.x != target.x || old.y != target.y {
            self.put(c, Frame { x: target.x, y: target.y, ..old });
            self.m(c).bits |= bit::MOVED;
            self.touch(c);
        }
        true
    }

    fn reveal_frame(&self, target: u32, e: u32) -> Frame {
        let mut frame = self.n(target).frame;
        let mut at = self.host(target);
        while let Some(host) = at
            && host != e
        {
            frame.x += self.n(host).frame.x;
            at = self.host(host);
        }
        frame
    }

    pub(super) fn centered_reveal(&mut self, e: u32) -> Option<f64> {
        let state = *self.scroll(e)?;
        if self.style(e).justify != Justify::CenterNamed || state.target >= EMPTY_REVEAL || state.target != state.revealed {
            return None;
        }
        let target = self.find(e, state.target)?;
        let viewport = self.n(e).frame.width;
        let max_x = max(0.0, state.content.width - viewport);
        Some(centered_offset(self.reveal_frame(target, e), viewport, max_x))
    }

    fn visible_reveal(&mut self, e: u32, width: f64) -> Option<u32> {
        let state = *self.scroll(e)?;
        if state.revealed >= EMPTY_REVEAL || state.revealed != state.target {
            return None;
        }
        let target = self.find(e, state.revealed)?;
        let f = self.reveal_frame(target, e);
        let x = state.offset.x;
        (f.width > 0.0 && f.x >= x - 0.5 && f.x + f.width <= x + width + 0.5).then_some(target)
    }

    fn reveal(&mut self, e: u32, max_x: f64, keeping: Option<u32>) {
        let state = *self.own_scroll(e);
        let id = state.target;
        let content = state.content.width;
        let last = state.revealed;
        let named = last < EMPTY_REVEAL;
        if id >= EMPTY_REVEAL {
            if named {
                self.set_revealed(e, EMPTY_REVEAL, content);
            }
            return;
        }
        let viewport = self.n(e).frame.width;
        if last == id
            && (state.revealed_width == content || (self.settles_rows && !self.revealed_strips.contains(&e)))
        {
            self.set_revealed(e, id, content);
            if let Some(target) = keeping {
                let f = self.reveal_frame(target, e);
                self.own_scroll(e).offset.x = min(f.x, max(state.offset.x, f.x + f.width - viewport));
            }
            return;
        }
        if viewport <= 0.0 {
            return;
        }
        let Some(target) = self.find(e, id) else {
            if named && (last != id || !self.has_unbuilt_rows(e)) {
                self.set_revealed(e, EMPTY_REVEAL, content);
            }
            return;
        };
        self.set_revealed(e, id, content);
        if !self.revealed_strips.contains(&e) {
            self.revealed_strips.push(e);
        }
        if content < viewport {
            return;
        }
        let f = self.reveal_frame(target, e);
        let visible = state.offset.x;
        let offset;
        if self.style(e).justify == Justify::CenterNamed {
            offset = centered_offset(f, viewport, max_x);
            if offset == visible {
                return;
            }
            if last != NO_REVEAL && (!self.settles_rows || last != id) {
                self.own_scroll(e).reveal_from = visible;
            }
        } else {
            let end = f.x + f.width;
            if f.x >= visible - 0.5 && end <= visible + viewport + 0.5 {
                return;
            }
            let mut x = f.x;
            if f.width <= viewport {
                x = if end > viewport / 2.0 { f.x - ((viewport - f.width) / 2.0).floor() } else { 0.0 };
            }
            offset = min(max(x, 0.0), max_x).round();
            if offset == visible {
                return;
            }
        }
        self.own_scroll(e).offset.x = offset;
        self.touch_to_root(e);
    }

    fn set_revealed(&mut self, e: u32, id: u32, width: f64) {
        let state = self.own_scroll(e);
        state.revealed = id;
        state.revealed_width = width;
    }

    pub fn set_settles_rows(&mut self, on: bool) {
        self.settles_rows = on;
        if !on {
            self.revealed_strips.clear();
        }
    }
}

impl<M: Measurer> Pass<'_, M> {
    pub fn scroll_view(
        &mut self,
        e: u32,
        s: &LayoutStyle,
        inner: Size,
        place: bool,
        origin: Point,
        previous_height: f64,
    ) -> Size {
        let active = self.active_v;
        if (self.visible_resize_only || self.visible_reflow_only) && inner.height.is_finite() {
            self.active_v = Some((e, inner.height));
        }
        let kids = self.laid(e);
        let finite = inner.height.is_finite();
        let state = self.scroll(e).copied().unwrap_or_default();
        let (inset_top, inset_bottom) = (state.inset_top, state.inset_bottom);
        let proposal = size(inner.width, INF);
        if place && self.left_places.is_some() {
            self.left_offsets.push((e, state.offset));
        }
        let mut y = inset_top;
        let mut w = 0.0;
        let bottom = place && finite && self.anchors_bottom(e);
        if bottom {
            let mut total = inset_top + inset_bottom;
            let mut fills = false;
            for i in 0..kids.len() {
                let c = self.id(kids, i);
                total += self.size(c, proposal).height;
                let cs = self.style(c);
                fills |= or(cs.max_height, cs.height) == INF;
            }
            let lead = if fills { 0.0 } else { max(0.0, inner.height - total) };
            y += lead;
            self.own_scroll(e).lead = lead;
        } else if place && state.lead != 0.0 {
            self.own_scroll(e).lead = 0.0;
        }
        for i in 0..kids.len() {
            let c = self.id(kids, i);
            let answer = self.size(c, proposal);
            let cs = self.style(c);
            let h = if finite && or(cs.max_height, cs.height) == INF {
                max(answer.height, inner.height - y - inset_bottom)
            } else {
                answer.height
            };
            if place {
                let width = if inner.width.is_finite() && cs.max_width == INF {
                    max(answer.width, inner.width)
                } else {
                    answer.width
                };
                self.place(c, rect(origin.x, origin.y + y, width, h));
            }
            y += h;
            w = max(w, answer.width);
        }
        let content = y + inset_bottom;
        if place {
            let frame_height = self.n(e).frame.height;
            let state = self.own_scroll(e);
            let old_max = max(0.0, state.content.height - previous_height);
            let prior = state.offset.y;
            let over = if !state.elastic {
                0.0
            } else if prior < 0.0 {
                prior
            } else {
                max(0.0, prior - old_max)
            };
            let grew = content + s.padding.vertical() > state.content.height;
            state.content = size(w, content + s.padding.vertical());
            let max_y = max(0.0, state.content.height - frame_height);
            if over > 0.0 && state.loading_at_end && grew && max_y > old_max && !bottom {
                state.offset.y = old_max;
                state.elastic = false;
            } else if over < 0.0 {
                state.offset.y = over;
            } else if over > 0.0 {
                state.offset.y = max_y + over;
            } else if bottom && state.sticks_to_bottom {
                state.offset.y = max_y;
            } else {
                state.offset.y = min(max(0.0, state.offset.y), max_y);
                if bottom && state.offset.y >= max_y - 0.5 {
                    state.sticks_to_bottom = true;
                }
            }
            if grew || over <= 0.0 {
                state.loading_at_end = false;
            }
        }
        self.active_v = active;
        size(
            if inner.width.is_finite() { inner.width } else { w },
            if finite { inner.height } else { content },
        )
    }

    pub fn strip(
        &mut self,
        e: u32,
        s: &LayoutStyle,
        inner: Size,
        place: bool,
        origin: Point,
        previous_width: f64,
    ) -> Size {
        let active = self.active_h;
        if self.visible_resize_only && inner.width.is_finite() {
            self.active_h = Some((e, inner.width));
        }
        let kids = self.laid(e);
        let proposal = size(INF, inner.height);
        let mirrored = place && self.n(e).has(bit::RTL);
        let old_content = self.content(e).width;
        if place && self.left_places.is_some() {
            let offset = self.offset(e);
            self.left_offsets.push((e, offset));
        }
        let keep = if place && self.n(e).frame.width < previous_width {
            self.visible_reveal(e, previous_width)
        } else {
            None
        };
        if mirrored {
            let mut total = 0.0;
            for i in 0..kids.len() {
                total += self.size(self.id(kids, i), proposal).width;
            }
            self.own_scroll(e).content.width = total + s.padding.horizontal();
        }
        let (mut x, mut h) = (0.0, 0.0);
        for i in 0..kids.len() {
            let c = self.id(kids, i);
            let answer = self.size(c, proposal);
            let fills = self.style(c).max_height == INF && inner.height.is_finite();
            let own = if fills { inner.height } else { answer.height };
            if place {
                self.place(c, rect(origin.x + x, origin.y, answer.width, own));
            }
            x += answer.width;
            h = max(h, own);
        }
        let tall = if inner.height.is_finite() { inner.height } else { h };
        if place {
            let frame_width = self.n(e).frame.width;
            let state = self.own_scroll(e);
            let prior_max = max(0.0, old_content - previous_width);
            let stretched = if state.elastic {
                min(0.0, state.offset.x) + max(0.0, state.offset.x - prior_max)
            } else {
                0.0
            };
            state.content = size(x + s.padding.horizontal(), tall + s.padding.vertical());
            let max_x = max(0.0, state.content.width - frame_width);
            if mirrored {
                state.offset.x = if old_content == 0.0 { max_x } else { state.offset.x + (max_x - prior_max) };
            }
            self.reveal(e, max_x, keep);
            let state = self.own_scroll(e);
            state.offset.x = if stretched != 0.0 {
                stretched + if stretched > 0.0 { max_x } else { 0.0 }
            } else {
                min(max(0.0, state.offset.x), max_x)
            };
            state.offset.y = 0.0;
        }
        self.active_h = active;
        size(if inner.width.is_finite() { inner.width } else { x }, tall)
    }

    pub fn pager(&mut self, e: u32, s: &LayoutStyle, inner: Size, place: bool, origin: Point) -> Size {
        let pages = self.laid(e);
        let count = pages.len();
        let mut natural = Size::default();
        if !inner.width.is_finite() || !inner.height.is_finite() {
            if !self.own_scroll(e).measures_pages {
                self.own_scroll(e).measures_pages = true;
                self.release_held_layouts(e);
            }
            for i in 0..count {
                let answer = self.size(self.id(pages, i), inner);
                natural = size(max(natural.width, answer.width), max(natural.height, answer.height));
            }
        }
        let w = if inner.width.is_finite() { inner.width } else { natural.width };
        let h = if inner.height.is_finite() { inner.height } else { natural.height };
        let answer = size(w, h);
        if !place {
            return answer;
        }
        let state = self.own_scroll(e);
        if state.pager_shown >= count as i32 || state.pager_keep >= count as i32 {
            state.pager_shown = -1;
            state.pager_keep = -1;
            state.pager_offset = 0.0;
            state.reveal_from = f64::NAN;
            state.pager_shift = 0.0;
            state.offset = Point::default();
            state.content = Size::default();
        }
        if count == 0 {
            return answer;
        }
        let selected = self.selected_page(e);
        let rtl = self.n(e).has(bit::RTL);
        let last = count - 1;
        let state = self.own_scroll(e);
        let shown = state.pager_shown;
        if shown >= 0 && shown as usize != selected {
            let shown = shown as usize;
            let slot = page_slot(shown, selected);
            if state.reveal_from.is_nan() {
                let from = if rtl {
                    (last - slot) as f64 * w + state.pager_offset
                } else {
                    slot as f64 * w - state.pager_offset
                };
                state.reveal_from = from;
                state.pager_shift = from - state.offset.x;
            } else {
                let by = if rtl { shown as f64 - slot as f64 } else { slot as f64 - shown as f64 } * w;
                state.reveal_from += by;
                state.pager_shift = by;
            }
            state.pager_keep = shown as i32;
            state.pager_offset = 0.0;
        }
        state.pager_shown = selected as i32;
        let measures = state.measures_pages;
        for i in 0..count {
            let c = self.id(pages, i);
            let index = page_slot(i, selected);
            let at = if rtl { last as f64 - index as f64 } else { index as f64 };
            let slot = rect(origin.x + at * w, origin.y, w, h);
            if (self.holds_hidden_pages && !measures || self.visible_resize_only) && !self.page_attached(e, c) {
                if self.holds_hidden_pages && !measures {
                    self.park_page(e, c, slot);
                    continue;
                }
                if self.defer_page(c, slot) {
                    continue;
                }
            }
            self.m(c).bits &= !bit::DEFERRED;
            self.size(c, answer);
            self.place(c, slot);
        }
        let frame_width = self.n(e).frame.width;
        let state = self.own_scroll(e);
        state.content = size(count as f64 * w + s.padding.horizontal(), h + s.padding.vertical());
        let max_x = max(0.0, state.content.width - frame_width);
        let x = if rtl {
            (last - selected) as f64 * w + state.pager_offset
        } else {
            selected as f64 * w - state.pager_offset
        };
        state.offset = Point { x: min(max(0.0, x), max_x), y: 0.0 };
        answer
    }
}
