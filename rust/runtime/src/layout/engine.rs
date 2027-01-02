use super::box_model::{Insets, Size};
use super::style::{Align, Justify, LayoutStyle, flag, max, min, or};
use super::tree::{Kind, NIL, Point, SavedMeasures, Span, Tree, WidthRange, bit};
use crate::model::Frame;
use std::cell::Cell;
use std::ops::{Deref, DerefMut};

pub const INF: f64 = f64::INFINITY;

#[derive(Clone, Copy, Debug)]
pub struct TextAnswer {
    pub size: Size,
    pub reusable: bool,
}

pub trait Measurer {
    fn text(&mut self, tree: &Tree, element: u32, max_width: f64) -> TextAnswer;
    fn text_size_only(&self) -> bool {
        false
    }
    fn text_broke(&mut self, _tree: &Tree, _element: u32) -> Option<bool> {
        None
    }
    fn image(&mut self, tree: &Tree, element: u32) -> Size;
    fn control(&mut self, _tree: &Tree, _element: u32, _max_width: f64) -> Option<Size> {
        None
    }
    fn media(&mut self, tree: &Tree, element: u32, offered: Size) -> Option<Size> {
        self.control(tree, element, offered.width)
    }
    fn first_baseline(&mut self, _tree: &Tree, _element: u32) -> Option<f64> {
        None
    }
    fn field_baseline(&mut self, _tree: &Tree, _element: u32, _height: f64) -> Option<f64> {
        None
    }
}

#[derive(Clone, Copy)]
pub(super) struct Band {
    pub lo: f64,
    pub hi: f64,
}

#[derive(Clone, Copy)]
pub(super) struct ResizeAnchor {
    scroll: u32,
    stack: u32,
    child: u32,
    y: f64,
    offset: f64,
    depth: usize,
}

#[derive(Clone, Copy)]
struct Settling {
    element: u32,
    saved: SavedMeasures,
    depth: usize,
}

pub struct Layout {
    pub tree: Tree,
    pub scale: f64,
    pub interface_scale: f64,
    pub fractional_frames: bool,
    pub visible_resize_only: bool,
    pub visible_reflow_only: bool,
    pub resize_margin: f64,
    pub right_to_left: bool,
    pub legends: crate::hashing::Map<u32, super::legend::Legend>,
    pub holds_hidden_pages: bool,
    pub measure_count: usize,
    pub place_count: usize,
    pub arrange_count: usize,
    pub move_count: usize,
    pub(crate) left_places: Option<Vec<(u32, Frame)>>,
    pub(crate) arrived: Vec<u32>,
    pub(crate) left_offsets: Vec<(u32, Point)>,
    pub list_walks: usize,
    pub rows_resized: bool,
    pub settles_rows: bool,
    pub measures_per_view: usize,
    pub least_pass_limit: usize,
    pub(super) active_v: Option<(u32, f64)>,
    pub(super) active_h: Option<(u32, f64)>,
    pub(super) deferred: Vec<u32>,
    pub(super) anchors: Vec<ResizeAnchor>,
    pub(super) parked: Vec<u32>,
    pub(super) revealed_strips: Vec<u32>,
    pub(super) sizes: Vec<Size>,
    pub(super) indices: Vec<u32>,
    pub(super) flags: Vec<bool>,
    pub(super) baselines: Vec<f64>,
    pub(super) baseline_slots: Vec<(u32, Size, Vec<Size>)>,
    pub(super) in_baseline_pass: bool,
    pub(super) placements: Vec<(u32, u32, f64, f64)>,
    pub(super) changed: Vec<(u32, f64)>,
    pub(super) processed: Vec<u32>,
    top_down: bool,
    baseline_depth: usize,
    pass_start: usize,
    pass_limit: Option<usize>,
    approximate: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            tree: Tree::new(),
            scale: 2.0,
            interface_scale: 1.0,
            fractional_frames: false,
            visible_resize_only: false,
            visible_reflow_only: false,
            resize_margin: 250.0,
            right_to_left: false,
            legends: Default::default(),
            holds_hidden_pages: false,
            measure_count: 0,
            place_count: 0,
            arrange_count: 0,
            move_count: 0,
            left_places: None,
            arrived: Vec::new(),
            left_offsets: Vec::new(),
            list_walks: 0,
            rows_resized: false,
            settles_rows: false,
            measures_per_view: 64,
            least_pass_limit: 16_384,
            active_v: None,
            active_h: None,
            deferred: Vec::new(),
            anchors: Vec::new(),
            parked: Vec::new(),
            revealed_strips: Vec::new(),
            sizes: Vec::new(),
            indices: Vec::new(),
            flags: Vec::new(),
            baselines: Vec::new(),
            baseline_slots: Vec::new(),
            in_baseline_pass: false,
            placements: Vec::new(),
            changed: Vec::new(),
            processed: Vec::new(),
            top_down: false,
            baseline_depth: 0,
            pass_start: 0,
            pass_limit: None,
            approximate: false,
        }
    }
}

impl Deref for Layout {
    type Target = Tree;
    fn deref(&self) -> &Tree {
        &self.tree
    }
}

impl DerefMut for Layout {
    fn deref_mut(&mut self) -> &mut Tree {
        &mut self.tree
    }
}

thread_local! {
    static WORK: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

pub fn take_work() -> (usize, usize) {
    WORK.take()
}

pub(super) struct Pass<'a, M: Measurer> {
    l: &'a mut Layout,
    pub host: &'a mut M,
    before: (usize, usize),
}

impl<'a, M: Measurer> Pass<'a, M> {
    pub fn new(l: &'a mut Layout, host: &'a mut M) -> Self {
        let before = (l.measure_count, l.arrange_count);
        Self { l, host, before }
    }
}

impl<M: Measurer> Drop for Pass<'_, M> {
    fn drop(&mut self) {
        let (measured, arranged) = WORK.get();
        WORK.set((measured + self.l.measure_count - self.before.0, arranged + self.l.arrange_count - self.before.1));
    }
}

impl<M: Measurer> Deref for Pass<'_, M> {
    type Target = Layout;
    fn deref(&self) -> &Layout {
        self.l
    }
}

impl<M: Measurer> DerefMut for Pass<'_, M> {
    fn deref_mut(&mut self) -> &mut Layout {
        self.l
    }
}

#[inline(always)]
pub(super) fn size(width: f64, height: f64) -> Size {
    Size { width, height }
}

#[inline(always)]
pub(super) fn rect(x: f64, y: f64, width: f64, height: f64) -> Frame {
    Frame { x, y, width, height }
}

pub(super) fn ulp(value: f64) -> f64 {
    let magnitude = value.abs();
    if magnitude == f64::MAX { magnitude - magnitude.next_down() } else { magnitude.next_up() - magnitude }
}

#[inline(always)]
fn width_key(width: f64) -> f32 {
    let key = width as f32;
    if key as f64 == width { key } else { f32::NAN }
}

#[inline(always)]
fn outset(insets: &Insets, frame: Frame) -> Frame {
    rect(
        frame.x + insets.leading,
        frame.y + insets.top,
        max(0.0, frame.width - insets.horizontal()),
        max(0.0, frame.height - insets.vertical()),
    )
}

#[inline(always)]
pub(super) fn same_size(a: Frame, b: Frame) -> bool {
    a.width == b.width && a.height == b.height
}

pub(super) fn is_zero(frame: Frame) -> bool {
    frame == Frame::default()
}

impl Layout {
    pub fn layout<M: Measurer>(&mut self, host: &mut M, root: u32, viewport: Size) {
        let mut pass = Pass::new(self, host);
        pass.start_pass();
        if pass.visible_resize_only && !pass.deferred.is_empty() {
            pass.revisit_deferred_stacks();
        }
        pass.hold_hidden_pages(root);
        if !pass.parked.is_empty() {
            pass.reveal_pending_pages(root);
        }
        if !pass.boundaries.is_empty() {
            pass.relayout_boundaries(root);
        }
        let previous = pass.enter_top_down(root);
        let s = pass.size(root, viewport);
        let frame = rect(
            0.0,
            0.0,
            if viewport.width.is_finite() { viewport.width } else { s.width },
            if viewport.height.is_finite() { viewport.height } else { s.height },
        );
        pass.place(root, frame);
        (pass.top_down, pass.baseline_depth) = previous;
        if !pass.anchors.is_empty() {
            pass.restore_resize_anchors();
        }
        pass.tree.recycle();
    }

    pub fn probe_size<M: Measurer>(&mut self, host: &mut M, root: u32, viewport: Size) {
        let mut pass = Pass::new(self, host);
        pass.start_pass();
        pass.hold_hidden_pages(root);
        let previous = pass.enter_top_down(root);
        let _ = pass.size(root, viewport);
        (pass.top_down, pass.baseline_depth) = previous;
    }

    pub fn root_size<M: Measurer>(&mut self, host: &mut M, root: u32, proposal: Size) -> Size {
        let mut pass = Pass::new(self, host);
        if !pass.boundaries.is_empty() {
            pass.relayout_boundaries(root);
        }
        let previous = pass.enter_top_down(root);
        let answer = pass.size(root, proposal);
        (pass.top_down, pass.baseline_depth) = previous;
        answer
    }

    fn enter_top_down(&mut self, root: u32) -> (bool, usize) {
        let previous = (self.top_down, self.baseline_depth);
        if self.n(root).parent == NIL {
            (self.top_down, self.baseline_depth) = (true, 0);
        }
        previous
    }

    fn start_pass(&mut self) {
        self.pass_start = self.measure_count;
        self.pass_limit = None;
    }

    pub fn has_deferred_resize(&self) -> bool {
        !self.deferred.is_empty()
    }

    pub(super) fn mark_deferred(&mut self, e: u32) {
        if !self.n(e).has(bit::DEFERRED) {
            self.m(e).bits |= bit::DEFERRED;
            self.deferred.push(e);
        }
    }

    pub fn take_deferred_resize(&mut self) -> bool {
        let mut deferred = std::mem::take(&mut self.deferred);
        deferred.retain(|&e| self.is_live(e));
        if deferred.is_empty() {
            return false;
        }
        for &e in &deferred {
            if self.n(e).kind != Kind::VStack {
                continue;
            }
            if let Some(anchor) = self.resize_anchor(e) {
                match self.anchors.iter_mut().find(|a| a.scroll == anchor.scroll) {
                    Some(known) if anchor.depth < known.depth => *known = anchor,
                    Some(_) => {}
                    None => self.anchors.push(anchor),
                }
            }
        }
        for &e in &deferred {
            if self.n(e).kind == Kind::VStack && !self.below_deferred_stack(e) {
                self.invalidate_subtree(e);
            }
        }
        for &e in &deferred {
            self.m(e).bits &= !bit::DEFERRED;
            if self.is_lazy(e) {
                self.rows_mut(e).placed = false;
            }
            self.invalidate(e);
        }
        deferred.clear();
        self.deferred = deferred;
        true
    }

    fn below_deferred_stack(&self, e: u32) -> bool {
        let mut at = self.n(e).parent;
        while at != NIL {
            let node = self.n(at);
            if node.has(bit::DEFERRED) && node.kind == Kind::VStack {
                return true;
            }
            at = node.parent;
        }
        false
    }

    fn revisit_deferred_stacks(&mut self) {
        for i in 0..self.deferred.len() {
            let e = self.deferred[i];
            if self.is_live(e) && self.n(e).kind == Kind::VStack && !self.n(e).has(bit::NEEDS) {
                self.m(e).bits |= bit::NEEDS;
                self.flag_above(e);
            }
        }
    }

    pub fn content_top(&self, e: u32) -> Option<(u32, f64, usize)> {
        let mut y = 0.0;
        let mut depth = 0;
        let mut node = e;
        while let Some(host) = self.host(node) {
            y += self.n(node).frame.y;
            match self.n(host).kind {
                Kind::Scroll => return Some((host, y, depth)),
                Kind::HScroll => return None,
                _ => {}
            }
            node = host;
            depth += 1;
        }
        None
    }

    fn resize_anchor(&mut self, deferred: u32) -> Option<ResizeAnchor> {
        let mut stack = deferred;
        let mut node = deferred;
        while let Some(host) = self.host(node) {
            match self.n(host).kind {
                Kind::Scroll => break,
                Kind::HScroll => return None,
                Kind::VStack => stack = host,
                _ => {}
            }
            node = host;
        }
        let (scroll, top, depth) = self.content_top(stack)?;
        let offset = self.offset(scroll).y;
        if self.anchors_bottom(scroll) || offset.is_nan() || offset <= 0.5 {
            return None;
        }
        let laid = self.laid(stack);
        for i in 0..laid.len() {
            let child = self.id(laid, i);
            let node = self.n(child);
            if !node.has(bit::NEEDS)
                && !is_zero(node.frame)
                && top + (node.frame.y + node.frame.height) > offset
            {
                return Some(ResizeAnchor { scroll, stack, child, y: top + node.frame.y, offset, depth });
            }
        }
        None
    }

    fn restore_resize_anchors(&mut self) {
        for a in std::mem::take(&mut self.anchors) {
            if !self.is_live(a.child) || !self.is_live(a.stack) || self.host(a.child) != Some(a.stack) {
                continue;
            }
            let Some((scroll, top, _)) = self.content_top(a.stack) else { continue };
            if scroll != a.scroll {
                continue;
            }
            let y = a.offset + top + self.n(a.child).frame.y - a.y;
            let target = min(max(0.0, y), self.max_offset(scroll));
            if target != self.offset(scroll).y {
                self.own_scroll(scroll).offset.y = target;
                self.touch_to_root(scroll);
            }
        }
    }

    pub(super) fn visible_band(&self, list: u32, horizontal: bool, lazy_rows: bool) -> Option<Band> {
        let tight = lazy_rows && self.visible_reflow_only && !horizontal;
        if !self.visible_resize_only && !tight {
            return None;
        }
        let (scroll, viewport) = if horizontal { self.active_h } else { self.active_v }?;
        if viewport <= 0.0 {
            return None;
        }
        let padding = self.style(list).padding;
        let mut offset = if horizontal { padding.leading } else { padding.top };
        let mut node = list;
        loop {
            let frame = self.n(node).frame;
            offset += if horizontal { frame.x } else { frame.y };
            let host = self.host(node)?;
            if host == scroll {
                break;
            }
            if self.n(host).kind == if horizontal { Kind::HScroll } else { Kind::Scroll } {
                return None;
            }
            node = host;
        }
        let at = self.offset(scroll);
        let mut top = (if horizontal { at.x } else { at.y }) - offset;
        if horizontal && self.n(list).has(bit::RTL) {
            top = self.n(list).frame.width - 2.0 * padding.leading - top - viewport;
        }
        let margin = if tight { 0.0 } else { max(self.resize_margin, viewport * 0.35) };
        Some(Band { lo: top - margin, hi: top + viewport + margin })
    }

    #[inline(always)]
    fn is_baseline_reachable(&mut self, e: u32) -> bool {
        if self.top_down && self.baseline_depth == 0 { false } else { self.baseline_reachable(e) }
    }

    fn has_measured_enough(&mut self, e: u32) -> bool {
        let measures = self.measure_count - self.pass_start;
        if measures <= self.least_pass_limit {
            return false;
        }
        let limit = match self.pass_limit {
            Some(limit) => limit,
            None => {
                let views = self.count_views(self.topmost(e));
                self.least_pass_limit.max(self.measures_per_view * views)
            }
        };
        self.pass_limit = Some(limit);
        if measures > limit {
            self.approximate = true;
        }
        measures > limit
    }

    fn count_views(&self, e: u32) -> usize {
        1 + self.children(e).iter().map(|&c| self.count_views(c)).sum::<usize>()
    }

    #[inline(always)]
    pub(super) fn mark_moved(&mut self, e: u32) {
        self.move_count += 1;
        let old = self.n(e).frame;
        if let Some(places) = self.left_places.as_mut() {
            if !is_zero(old) {
                places.push((e, old));
            } else if self.right_to_left {
                self.arrived.push(e);
            }
        }
        self.m(e).bits |= bit::MOVED;
        self.touch(e);
    }

    pub(crate) fn mirror_width(&self, e: u32) -> f64 {
        let width = self.n(e).frame.width;
        if self.n(e).kind == Kind::HScroll { max(self.content(e).width, width) } else { width }
    }

    fn mirrored(&self, e: u32, frame: Frame) -> Frame {
        match self.host(e) {
            Some(host) if self.n(e).has(bit::MIRRORED) => {
                Frame { x: self.mirror_width(host) - (frame.x + frame.width), ..frame }
            }
            _ => frame,
        }
    }

    fn resolve_direction(&mut self, e: u32) {
        let host = self.host(e);
        let inherited = host.map_or(self.right_to_left, |h| self.n(h).has(bit::RTL));
        let style = self.style(e);
        let rtl = self.right_to_left
            && if style.has(flag::LTR | flag::RTL) { style.has(flag::RTL) } else { inherited };
        let pages = host.is_some_and(|h| self.is_pager(h));
        let mut bits = if rtl { bit::RTL } else { 0 };
        if host.is_some() && inherited && !pages {
            bits |= bit::MIRRORED;
        }
        let old = self.n(e).bits & bit::DIRECTION;
        if old == bits {
            return;
        }
        self.m(e).bits = self.n(e).bits & !bit::DIRECTION | bits;
        self.reshape();
        if (old ^ bits) & bit::RTL == 0 {
            return;
        }
        self.touch(e);
        self.forget_reach(e);
        self.m(e).bits |= bit::TEXT_STALE | bit::PAINT;
        if self.n(e).kind == Kind::HScroll && !self.is_pager(e) {
            let width = self.n(e).frame.width;
            let state = self.own_scroll(e);
            state.offset.x = max(0.0, state.content.width - width) - state.offset.x;
            state.revealed = super::tree::NO_REVEAL;
            state.revealed_width = 0.0;
        }
        if old != 0 || !is_zero(self.n(e).frame) || !self.n(e).has(bit::NEEDS) {
            self.invalidate_subtree(e);
        }
    }

    #[inline(always)]
    pub(super) fn settled(&self, e: u32, frame: Frame) -> bool {
        let node = self.n(e);
        if node.has(bit::PENDING) || self.style(e).boxed() {
            return false;
        }
        if node.has(bit::MIRRORED) {
            return node.frame == self.mirrored(e, frame);
        }
        node.frame == frame
    }

    pub(super) fn is_flexible(&mut self, c: u32, vertical: bool) -> bool {
        let style = self.style(c);
        let kind = self.n(c).kind;
        if kind == Kind::Spacer {
            return !(if vertical { style.height } else { style.width }).is_finite();
        }
        if style.has(if vertical { flag::FLEX_H } else { flag::FLEX_W }) {
            return true;
        }
        if vertical && kind == Kind::Fits {
            let laid = self.laid(c);
            return (0..laid.len()).any(|i| {
                let id = self.id(laid, i);
                self.is_flexible(id, true)
            });
        }
        false
    }

    pub(super) fn limits_cross(&self, c: u32, vertical: bool) -> bool {
        self.style(c).has(if vertical { flag::LIMIT_W } else { flag::LIMIT_H })
    }

    pub(super) fn is_rigid(&self, c: u32) -> bool {
        let style = self.style(c);
        matches!(
            self.n(c).kind,
            Kind::Image
                | Kind::Toggle
                | Kind::Spinner
                | Kind::Circle
                | Kind::Media
                | Kind::Segments
                | Kind::Svg
                | Kind::RadialProgress
                | Kind::InfiniteProgress
                | Kind::VoiceBlob
                | Kind::FireTimer
                | Kind::TimePicker
                | Kind::CodeField
        ) || style.width.is_finite()
            || !style.width_share.is_nan()
    }

    fn holds_text(&mut self, e: u32) -> bool {
        match self.n(e).kind {
            Kind::Text | Kind::TextField => true,
            Kind::VStack
            | Kind::HStack
            | Kind::ZStack
            | Kind::Button
            | Kind::Group
            | Kind::List
            | Kind::HList
            | Kind::Fits => {
                let laid = self.laid(e);
                (0..laid.len()).any(|i| {
                    let id = self.id(laid, i);
                    self.holds_text(id)
                })
            }
            _ => false,
        }
    }

    pub(super) fn shares_baseline(&mut self, c: u32) -> bool {
        let style = self.style(c);
        if style.align_self.own(1).is_some() {
            return false;
        }
        if style.max_height == INF {
            return self.holds_text(c);
        }
        match self.n(c).kind {
            Kind::Divider => style.has(flag::LIMIT_H),
            Kind::Rect | Kind::Particles => style.has(flag::LIMIT_H) || !style.aspect.is_nan(),
            _ => true,
        }
    }

    pub(super) fn is_filling_picture(&mut self, e: u32) -> bool {
        if !self.style(e).fills_box() {
            return false;
        }
        match self.n(e).kind {
            Kind::Image => true,
            Kind::ZStack => {
                let laid = self.laid(e);
                (0..laid.len()).all(|i| {
                    let c = self.id(laid, i);
                    matches!(self.n(c).kind, Kind::Rect | Kind::Circle) || self.is_filling_picture(c)
                })
            }
            _ => false,
        }
    }

    #[inline(always)]
    pub(super) fn percent_main(&self, c: u32, vertical: bool, main: f64) -> f64 {
        let style = self.style(c);
        let share = if vertical { style.height_share } else { style.width_share };
        if share.is_nan() { INF } else { main }
    }

    pub(super) fn takes_share(&self, c: u32, vertical: bool) -> bool {
        self.style(c).has(if vertical { flag::SHARE_H } else { flag::SHARE_W })
    }

    pub(super) fn center(&self, free: f64, pixel: bool, round: bool) -> f64 {
        let unit = if self.interface_scale != 1.0 || (pixel && !round) { max(1.0, self.scale) } else { 1.0 };
        let half = free / 2.0 * unit;
        (if round { half.round() } else { half.floor() }) / unit
    }

    #[inline(always)]
    pub(super) fn offset_for(&self, a: Align, free: f64, how: Centering) -> f64 {
        if !free.is_finite() || free == 0.0 || (free < 0.0 && !how.overflow) {
            return 0.0;
        }
        match a {
            Align::Start | Align::Stretch => 0.0,
            Align::Center if how.exact => free / 2.0,
            Align::Center if free < 0.0 => self.center(free, false, false),
            Align::Center => self.center(free, how.pixel, how.round),
            Align::End => free,
        }
    }

    pub(super) fn justified_start(&self, style: &LayoutStyle, free: f64) -> f64 {
        if style.has(flag::OVERFLOW) && free < -0.5 {
            return match style.justify {
                Justify::Start | Justify::SpaceBetween => 0.0,
                Justify::End => free,
                _ => self.center(free, false, false),
            };
        }
        if free.is_nan() || free <= 0.5 {
            return 0.0;
        }
        match style.justify {
            Justify::Start | Justify::SpaceBetween => 0.0,
            Justify::End => free,
            _ => {
                let pixel = style.has(flag::PIXEL_CENTER);
                self.center(free, pixel, pixel && style.has(flag::ROUND_CENTER))
            }
        }
    }

    pub(super) fn can_narrow(&mut self, e: u32, laid: Span, inner_width: f64) -> bool {
        let style = self.style(e);
        let node = self.n(e);
        if !style.accepts_width_range(node.kind == Kind::Text)
            || (!node.has(bit::MEASURED)
                && node.frame.width - style.padding.horizontal() == inner_width
                && node.parent == NIL)
        {
            return false;
        }
        self.lists.slice(laid).iter().all(|&c| {
            self.n(c).range != WidthRange::Exact
                || (self.style(c).width.is_finite() && !self.style(c).boxed())
        })
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Centering {
    pub pixel: bool,
    pub round: bool,
    pub exact: bool,
    pub overflow: bool,
}

#[inline(always)]
fn free_axis(m: f64, p: f64, fixed: f64, cap: f64) -> bool {
    m == p || fixed.is_finite() || (fixed.is_nan() && cap.is_finite() && m >= cap && p >= cap)
}

impl<M: Measurer> Pass<'_, M> {
    fn relayout_boundaries(&mut self, root: u32) {
        self.start_pass();
        if self.approximate {
            self.invalidate(root);
        }
        let mut list = std::mem::take(&mut self.tree.boundaries);
        let mut queued = Vec::new();
        if let [only] = list.as_slice() {
            let mut next = if self.is_live(only.element) && !self.n(only.element).has(bit::MEASURED) {
                self.settle(only.element, &only.saved, 0, &queued)
            } else {
                None
            };
            while let Some(s) = next {
                next = self.settle(s.element, &s.saved, s.depth, &queued);
            }
        } else {
            let mut items = Vec::with_capacity(list.len());
            for b in &list {
                if self.is_live(b.element)
                    && !self.n(b.element).has(bit::MEASURED)
                    && let Some(depth) = self.depth_under(b.element, root)
                {
                    items.push((depth, b));
                }
            }
            items.sort_by_key(|&(depth, _)| std::cmp::Reverse(depth));
            let mut raised: Vec<Settling> = Vec::new();
            let (mut i, mut r) = (0, 0);
            while i < items.len() || r < raised.len() {
                let (element, saved, depth) = if r < raised.len() && (i >= items.len() || raised[r].depth >= items[i].0) {
                    let s = &raised[r];
                    r += 1;
                    (s.element, &s.saved, s.depth)
                } else {
                    let (depth, b) = items[i];
                    i += 1;
                    if self.n(b.element).has(bit::MEASURED) {
                        continue;
                    }
                    (b.element, &b.saved, depth)
                };
                if let Some(up) = self.settle(element, saved, depth, &queued) {
                    queued.push(up.element);
                    raised.push(up);
                }
            }
        }
        list.clear();
        if list.capacity() <= 256 {
            self.tree.boundaries = list;
        }
    }

    fn depth_under(&self, e: u32, root: u32) -> Option<usize> {
        let mut depth = 0;
        let mut at = e;
        while self.n(at).parent != NIL {
            depth += 1;
            at = self.n(at).parent;
        }
        (at == root).then_some(depth)
    }

    fn settle(&mut self, x: u32, saved: &SavedMeasures, depth: usize, queued: &[u32]) -> Option<Settling> {
        let first = self.n(x).parent;
        if first == NIL {
            return None;
        }
        if !self.style(x).has(flag::HIDDEN) && self.answers_as_before(x, saved) {
            let frame = self.mirrored(x, self.n(x).frame);
            self.place(x, frame);
            return None;
        }
        let mut at = first;
        let mut depth = depth.wrapping_sub(1);
        while at != NIL {
            let node = *self.n(at);
            if node.kind.transparent() {
                self.forget_measure(at);
                self.m(at).bits |= bit::BELOW;
            } else if !node.has(bit::MEASURED) {
                self.m(at).bits |= bit::BELOW;
                if queued.contains(&at) {
                    return None;
                }
            } else {
                let saved = if !self.visible_resize_only
                    && node.parent != NIL
                    && self.may_bound(at)
                    && !self.baseline_reachable(at)
                {
                    self.saved(at)
                } else {
                    None
                };
                self.forget_measure(at);
                self.m(at).bits |= bit::BELOW;
                if let Some(saved) = saved {
                    return Some(Settling { element: at, saved, depth });
                }
            }
            at = node.parent;
            depth = depth.wrapping_sub(1);
        }
        None
    }

    fn answers_as_before(&mut self, x: u32, saved: &SavedMeasures) -> bool {
        let again = |pass: &mut Self, i: usize| {
            pass.size(x, saved.proposals[i]) == saved.answers[i] && pass.n(x).range == saved.ranges[i]
        };
        let [p0, p1, _] = saved.proposals;
        let level = saved.count > 1 && p1.height == p0.height;
        let second_first = level
            && if self.n(x).kind == Kind::Text {
                p1.width > p0.width && p1.width.is_finite()
            } else {
                !p1.width.is_finite() && p0.width.is_finite()
            };
        if second_first {
            if !again(self, 1) || !again(self, 0) {
                return false;
            }
            if saved.count > 2 {
                if !again(self, 2) {
                    return false;
                }
                self.size(x, p0);
            }
            return true;
        }
        for i in 0..saved.count as usize {
            if !again(self, i) {
                return false;
            }
        }
        if saved.count > 1 {
            self.size(x, p0);
        }
        true
    }

    #[inline]
    pub fn size(&mut self, e: u32, p: Size) -> Size {
        if self.right_to_left || self.n(e).has(bit::DIRECTION) {
            self.resolve_direction(e);
        }
        let node = *self.n(e);
        if node.has(bit::MEASURED) {
            if node.proposal == p {
                if !self.memo(e).is_some_and(|m| m.recalled) || !self.is_baseline_reachable(e) {
                    return node.answer;
                }
            } else {
                let mut widened = false;
                if self.answers(e, node.proposal, node.answer, node.range, p, &mut widened) {
                    if !self.is_baseline_reachable(e) {
                        if widened {
                            self.m(e).bits |= bit::WIDENED;
                        }
                        return node.answer;
                    }
                } else if self.memo(e).is_some_and(|m| m.count > 0) && self.recall(e, p) {
                    return self.n(e).answer;
                }
            }
            if self.has_measured_enough(e) {
                return self.n(e).answer;
            }
        }
        self.measure(e, p)
    }

    pub fn size_height(&mut self, e: u32, height: f64) -> Size {
        let node = self.n(e);
        if node.kind == Kind::Text || !node.has(bit::MEASURED) || node.proposal.height == height {
            return node.answer;
        }
        let width = node.proposal.width;
        self.size(e, size(width, height))
    }

    #[inline(never)]
    fn measure(&mut self, e: u32, p: Size) -> Size {
        if self.n(e).parent == NIL {
            self.start_pass();
            if self.approximate {
                self.approximate = false;
                for i in 0..self.n(e).kids.len() {
                    let child = self.id(self.n(e).kids, i);
                    self.invalidate_subtree(child);
                }
            }
        }
        self.measure_count += 1;
        let mut range = WidthRange::Exact;
        let style = self.n(e).style;
        let s = self.styles.get(style);
        let answer = if s.boxed() {
            self.box_size(e, style, p, &mut range)
        } else {
            let (width, height) = (s.width, s.height);
            self.size_in(e, style, p, width, height, &mut range)
        };
        if self.n(e).has(bit::MEASURED) {
            let node = *self.n(e);
            self.own_memo(e).push(node.proposal, node.answer, node.range);
        }
        self.m(e).remembered(p, answer, range);
        answer
    }

    pub fn answers(&mut self, e: u32, m: Size, a: Size, range: WidthRange, p: Size, widened: &mut bool) -> bool {
        if range == WidthRange::IdealBox && p.width >= a.width && p.width.is_finite() && p.height >= a.height {
            return true;
        }
        let kind = self.n(e).kind;
        let s = self.style(e);
        if range != WidthRange::Exact
            && p.width >= a.width
            && (p.height == m.height || (kind == Kind::Text && s.height_free()))
            && (p.width < m.width || (range.ideal() && p.width.is_finite()))
        {
            return true;
        }
        if !s.boxed()
            && free_axis(m.width, p.width, s.width, s.max_width)
            && free_axis(m.height, p.height, s.height, s.max_height)
        {
            return true;
        }
        if kind == Kind::Text {
            let wide = || {
                (m.width == INF || range == WidthRange::Narrower) && p.width >= a.width && s.natural_text()
            };
            if m.height == p.height {
                return wide();
            }
            return s.height_free() && (m.width == p.width || wide());
        }
        if kind == Kind::Spacer || (kind == Kind::Media && !s.height.is_nan()) {
            return !s.boxed()
                && s.width != INF
                && s.max_width != INF
                && s.height != INF
                && s.max_height != INF;
        }
        if kind != Kind::ZStack
            || m.width != INF
            || p.width.is_nan()
            || p.width < a.width
            || !self.intrinsic(e, 0)
        {
            return false;
        }
        *widened = true;
        true
    }

    fn recall(&mut self, e: u32, p: Size) -> bool {
        let Some(memo) = self.memo(e).copied() else { return false };
        let node = *self.n(e);
        let mut widened = false;
        let first = memo.proposal1 == p
            || self.answers(e, memo.proposal1, memo.answer1, memo.range1, p, &mut widened);
        if !first {
            if memo.count < 2 {
                return false;
            }
            widened = false;
            if memo.proposal2 != p
                && !self.answers(e, memo.proposal2, memo.answer2, memo.range2, p, &mut widened)
            {
                return false;
            }
        }
        if self.is_baseline_reachable(e) {
            return false;
        }
        let target = self.m(e);
        if widened {
            target.bits |= bit::WIDENED;
        }
        if first {
            target.remembered(memo.proposal1, memo.answer1, memo.range1);
        } else {
            target.remembered(memo.proposal2, memo.answer2, memo.range2);
        }
        if let Some(m) = self.memo_mut(e) {
            m.recalled = true;
            if !first {
                m.range2 = memo.range1;
                m.proposal2 = memo.proposal1;
                m.answer2 = memo.answer1;
            }
            m.range1 = node.range;
            m.proposal1 = node.proposal;
            m.answer1 = node.answer;
        }
        true
    }

    fn measure_text(&mut self, e: u32, max_width: f64, check_floor: bool) -> Size {
        let answer = self.host.text(&self.l.tree, e, max_width);
        self.m(e).bits &= !bit::TEXT_STALE;
        let r = answer.size;
        self.l.tree.set_letters(e, r.width);
        if answer.reusable {
            let key = width_key(max_width);
            if key.is_nan() {
                self.own_memo(e).text_width = max_width;
                self.m(e).text_width = -1.0;
            } else {
                self.m(e).text_width = key;
                if let Some(memo) = self.memo_mut(e) {
                    memo.text_width = f64::NAN;
                }
            }
        } else {
            self.m(e).text_width = f32::NAN;
            if let Some(memo) = self.memo_mut(e) {
                memo.text_width = f64::NAN;
            }
        }
        if check_floor && self.memo(e).is_some() {
            let s = self.style(e);
            let floors = answer.reusable
                && s.max_width == INF
                && r.width < max_width
                && s.reuses_text_width()
                && self.host.text_broke(&self.l.tree, e) == Some(false);
            if let Some(memo) = self.memo_mut(e) {
                memo.set_floor(if floors { r.width } else { f64::NAN });
            }
        }
        r
    }

    fn keep_text_placeable(&mut self, e: u32, r: Size, width: f64) {
        let padding = self.style(e).padding;
        let frame = self.n(e).frame;
        let framed = max(0.0, frame.width - padding.horizontal());
        if r.width == framed && r.height == max(0.0, frame.height - padding.vertical()) && width >= framed {
            return;
        }
        let mut at = e;
        while at != NIL {
            let node = self.m(at);
            if !node.kind.transparent() && !node.has(bit::PENDING) {
                node.bits |= bit::BELOW;
            }
            at = node.parent;
        }
    }

    fn box_size(&mut self, e: u32, style: u32, p: Size, range: &mut WidthRange) -> Size {
        let s = self.styles.get(style);
        let (mut width, mut height, margin) = (s.width, s.height, s.margin);
        let (share_w, share_h) = (s.width_share, s.height_share);
        let has_margin = s.has(flag::MARGIN);
        let mut proposal = p;
        if has_margin {
            proposal.width = max(0.0, proposal.width - margin.horizontal());
            proposal.height = max(0.0, proposal.height - margin.vertical());
        }
        if !share_w.is_nan() && p.width.is_finite() {
            width = (p.width * share_w).floor();
        }
        if !share_h.is_nan() && p.height.is_finite() {
            height = (p.height * share_h).floor();
        }
        let mut inner = WidthRange::Exact;
        let mut r = self.size_in(e, style, proposal, width, height, &mut inner);
        if share_w.is_nan() && share_h.is_nan() {
            *range = inner;
        }
        if has_margin {
            r.width = max(0.0, r.width + margin.horizontal());
            r.height = max(0.0, r.height + margin.vertical());
        }
        r
    }

    fn size_in(&mut self, e: u32, style: u32, p: Size, width: f64, height: f64, range: &mut WidthRange) -> Size {
        let s = *self.styles.get(style);
        let kind = self.n(e).kind;
        let mut inner = p;
        if width.is_finite() {
            inner.width = width;
        }
        if !s.min_width.is_nan() && self.keeps_minimum_width(e, &s) {
            inner.width = max(inner.width, s.min_width);
        }
        if s.max_width.is_finite() {
            inner.width = min(inner.width, s.max_width);
        }
        if height.is_finite() {
            inner.height = height;
        }
        if s.max_height.is_finite() {
            inner.height = min(inner.height, s.max_height);
        }
        inner.width = max(0.0, inner.width - s.padding.horizontal());
        inner.height = max(0.0, inner.height - s.padding.vertical());
        let content = if kind == Kind::ZStack
            && width.is_finite()
            && height.is_nan()
            && !s.width_share.is_nan()
            && s.aspect > 0.0
        {
            Size::default()
        } else if kind == Kind::Svg {
            svg_size(s.leaf, inner, width, height)
        } else {
            let fixed = kind == Kind::ZStack && has_fixed_size(&s, p, width, height);
            self.arrange(e, inner, false, fixed, range, 0.0, 0.0)
        };
        let mut w = content.width + s.padding.horizontal();
        let mut h = content.height + s.padding.vertical();
        if !width.is_nan() {
            if width.is_finite() {
                w = width;
            } else if p.width.is_finite() {
                w = p.width;
            }
        } else if s.max_width == INF && p.width.is_finite() {
            w = max(w, p.width);
        }
        if !height.is_nan() {
            if height.is_finite() {
                h = height;
            } else if p.height.is_finite() {
                h = p.height;
            }
        } else if s.max_height == INF && p.height.is_finite() {
            h = max(h, p.height);
        }
        if s.aspect > 0.0 {
            let fills_height =
                width.is_nan() && s.max_width != INF && s.max_height == INF && p.height.is_finite();
            if height.is_nan()
                && !fills_height
                && (!width.is_nan() || content.height == 0.0 || self.takes_only_offered_height(e, &s))
            {
                h = min(max(w, or(s.min_width, 0.0)), or(s.max_width, INF)) / s.aspect;
            } else if width.is_nan() && (!height.is_nan() || fills_height) {
                if !s.min_height.is_nan() {
                    h = max(h, s.min_height);
                }
                if s.max_height.is_finite() {
                    h = min(h, s.max_height);
                }
                w = h * s.aspect;
            }
        }
        if !s.min_width.is_nan() {
            w = max(w, s.min_width);
        }
        if s.max_width.is_finite() {
            w = min(w, s.max_width);
        }
        if !s.min_height.is_nan() {
            h = max(h, s.min_height);
        }
        if s.max_height.is_finite() {
            h = min(h, s.max_height);
        }
        if *range != WidthRange::Exact
            && (max(0.0, w - s.padding.horizontal()) < content.width || !p.width.is_finite())
        {
            *range = WidthRange::Exact;
        } else if *range == WidthRange::IdealBox && max(0.0, h - s.padding.vertical()) < content.height {
            *range = WidthRange::IdealRow;
        }
        size(max(0.0, w), max(0.0, h))
    }

    fn keeps_minimum_width(&self, e: u32, s: &LayoutStyle) -> bool {
        if s.max_width == INF {
            return false;
        }
        let Some(host) = self.host(e) else { return false };
        match self.n(host).kind {
            Kind::HStack | Kind::Button | Kind::ZStack | Kind::Scroll | Kind::Wrap => true,
            Kind::VStack => {
                s.align_self.own(0).unwrap_or_else(|| self.style(host).align.axis(0)) != Align::Stretch
            }
            _ => false,
        }
    }

    fn takes_only_offered_height(&self, e: u32, s: &LayoutStyle) -> bool {
        if !matches!(self.n(e).kind, Kind::Rect | Kind::Particles) || s.max_height == INF {
            return false;
        }
        match self.host_kind(e) {
            Some(Kind::VStack) => s.grow <= 0.0,
            Some(Kind::List) => false,
            _ => true,
        }
    }

    pub fn place(&mut self, e: u32, frame: Frame) {
        let style = self.n(e).style;
        let s = self.styles.get(style);
        let padding = s.padding;
        let mut frame = if s.has(flag::MARGIN) { outset(&s.margin, frame) } else { frame };
        if self.right_to_left || self.n(e).has(bit::DIRECTION) {
            self.resolve_direction(e);
            frame = self.mirrored(e, frame);
        }
        self.place_count += 1;
        let old = self.n(e).frame;
        if old != frame {
            if !is_zero(old)
                && !self.rows_resized
                && matches!(self.host_kind(e), Some(Kind::List | Kind::HList))
            {
                self.rows_resized = true;
            }
            self.mark_moved(e);
        }
        if !self.n(e).has(bit::PENDING)
            && same_size(old, frame)
            && (self.n(e).kind != Kind::Text || self.host.text_size_only() || self.n(e).text_width == width_key(max(0.0, frame.width - padding.horizontal())))
            && !(self.n(e).kind == Kind::HScroll && self.has_pending_page(e))
        {
            self.put(e, frame);
            return;
        }
        self.put(e, frame);
        let inner = size(
            max(0.0, frame.width - padding.horizontal()),
            max(0.0, frame.height - padding.vertical()),
        );
        if self.n(e).kind == Kind::Text {
            let previous = self.n(e).text_width;
            let floor = self.memo(e).map_or(f32::NAN, |m| m.floor) as f64;
            let matched = if previous == -1.0 {
                self.memo(e).is_some_and(|m| m.text_width == inner.width) || inner.width >= floor
            } else {
                previous == width_key(inner.width) || (previous.is_finite() && inner.width >= floor)
            };
            if !matched && (previous.is_nan() || !self.host.text_size_only()) {
                self.measure_text(e, inner.width, true);
            }
        } else {
            self.arrange_count += 1;
            let mut range = WidthRange::Exact;
            self.arrange(e, inner, true, false, &mut range, old.width, old.height);
        }
        self.m(e).bits &= !bit::PENDING;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn arrange(
        &mut self,
        e: u32,
        inner: Size,
        place: bool,
        fixed: bool,
        range: &mut WidthRange,
        previous_width: f64,
        previous_height: f64,
    ) -> Size {
        let enters = self.top_down && self.reads_baselines(e);
        if enters {
            self.baseline_depth += 1;
        }
        let answer = self.arrange_kind(e, inner, place, fixed, range, previous_width, previous_height);
        if enters {
            self.baseline_depth -= 1;
        }
        answer
    }

    #[allow(clippy::too_many_arguments)]
    fn arrange_kind(
        &mut self,
        e: u32,
        inner: Size,
        place: bool,
        fixed: bool,
        range: &mut WidthRange,
        previous_width: f64,
        previous_height: f64,
    ) -> Size {
        let s = *self.style(e);
        let origin = Point { x: s.padding.leading, y: s.padding.top };
        let wide = |fallback: f64| if inner.width.is_finite() { inner.width } else { fallback };
        let tall = |fallback: f64| if inner.height.is_finite() { inner.height } else { fallback };
        match self.n(e).kind {
            Kind::VStack => self.column(e, &s, inner, place, origin, range),
            Kind::HStack | Kind::Button => {
                let gap = if self.n(e).kind == Kind::Button { 6.0 } else { 8.0 };
                self.stack(e, &s, inner, false, or(s.spacing, gap), place, origin, range)
            }
            Kind::List => self.list(e, &s, inner, place, origin, false),
            Kind::HList => self.list(e, &s, inner, place, origin, true),
            Kind::Scene3D if s.has(flag::SCENE3D) => {
                if place && s.has(flag::PANEL3D) {
                    self.place_panels(e);
                }
                size(wide(320.0), tall(320.0))
            }
            Kind::ZStack | Kind::Group | Kind::Conditional | Kind::ForEach | Kind::Bind | Kind::Scene3D => {
                self.overlay(e, &s, inner, place, fixed, origin, range)
            }
            Kind::Fits => self.fits(e, inner, place, origin),
            Kind::Scroll => self.scroll_view(e, &s, inner, place, origin, previous_height),
            Kind::HScroll if s.has(flag::PAGER) => self.pager(e, &s, inner, place, origin),
            Kind::HScroll => self.strip(e, &s, inner, place, origin, previous_width),
            Kind::Grid => self.grid(e, &s, inner, place, origin),
            Kind::Wrap => self.wrap(e, &s, inner, place, origin),
            Kind::Text => self.text(e, inner, range),
            Kind::Image => {
                if place && s.fills_box() {
                    return inner;
                }
                self.host.image(&self.l.tree, e)
            }
            Kind::Media => {
                let fills = inner.height.is_finite() && (s.max_height == INF || s.grow > 0.0 && self.host_kind(e) == Some(Kind::VStack));
                let fits = inner.width.is_finite() && s.max_width == INF && s.aspect > 0.0;
                if s.height.is_nan() && !fills && !fits
                    && let Some(m) = self.host.media(&self.l.tree, e, inner)
                {
                    return m;
                }
                Size::default()
            }
            Kind::Spacer | Kind::Svg => Size::default(),
            Kind::Divider => match self.host_kind(e) {
                Some(Kind::HStack | Kind::Button | Kind::HList | Kind::HScroll) => size(1.0, tall(16.0)),
                _ => size(wide(0.0), 1.0),
            },
            Kind::Toggle => size(44.0, 24.0),
            Kind::Spinner => size(20.0, 20.0),
            Kind::RadialProgress | Kind::InfiniteProgress | Kind::VoiceBlob => size(40.0, 40.0),
            Kind::GlassWave => {
                size(if s.has(flag::DISC) { s.leaf.height } else { wide(200.0) }, s.leaf.height)
            }
            Kind::FireTimer => size(50.0, 50.0),
            Kind::PieChart => size(wide(200.0), 200.0),
            Kind::Chart | Kind::ChartLegend => {
                let w = wide(320.0);
                self.host.control(&self.l.tree, e, w).unwrap_or_else(|| {
                    let legend = self.l.legends.get(&e);
                    size(w, legend.map_or(super::legend::PLOT_HEIGHT, |l| l.height(w)))
                })
            }
            Kind::ChartPreview => size(wide(320.0), 48.0),
            Kind::Segments => self.host.control(&self.l.tree, e, inner.width).unwrap_or_else(|| {
                size(max(1.0, s.leaf.width) * 68.0 + 6.0, if s.has(flag::COMPACT) { 30.0 } else { 40.0 })
            }),
            Kind::SearchField => size(wide(200.0), 30.0),
            Kind::TimePicker => size(120.0, 30.0),
            Kind::ColorPicker => size(wide(350.0), 122.0),
            Kind::CodeField => size(s.columns as f64 * 48.0 + 12.0, 40.0),
            Kind::KeyEntry => size(wide(100.0), tall(30.0)),
            Kind::TokenField => {
                let w = wide(200.0);
                self.host.control(&self.l.tree, e, w).unwrap_or(size(w, 30.0))
            }
            Kind::Slider => size(wide(160.0), 22.0),
            Kind::StepSlider => self.host.control(&self.l.tree, e, inner.width).unwrap_or_else(|| {
                let height = if s.has(flag::TITLED) { 70.0 } else { 40.0 };
                size(wide(160.0), max(0.0, height - s.padding.vertical()))
            }),
            Kind::Progress => size(wide(160.0), 6.0),
            Kind::TextField => {
                self.host.control(&self.l.tree, e, inner.width).unwrap_or(size(wide(200.0), 28.0))
            }
            Kind::Rect | Kind::Particles => size(wide(0.0), tall(0.0)),
            Kind::Circle => {
                let (w, h) = (wide(0.0), tall(0.0));
                if s.width.is_nan() || s.height.is_nan() {
                    let diameter =
                        if inner.width.is_finite() { min(w, if h == 0.0 { w } else { h }) } else { h };
                    return size(diameter, diameter);
                }
                size(w, h)
            }
        }
    }

    fn text(&mut self, e: u32, inner: Size, range: &mut WidthRange) -> Size {
        let r = self.measure_text(e, inner.width, false);
        if let Some(memo) = self.memo_mut(e) {
            memo.floor = f32::NAN;
        }
        let s = self.style(e);
        if r.width < inner.width
            && !self.n(e).text_width.is_nan()
            && s.accepts_width_range(true)
            && s.reuses_text_width()
            && self.host.text_broke(&self.l.tree, e) == Some(false)
        {
            if inner.width.is_finite() {
                *range = WidthRange::Narrower;
            }
            self.own_memo(e).set_floor(r.width);
            let key = width_key(r.width);
            if self.n(e).parent != NIL && !key.is_nan() {
                self.m(e).text_width = key;
            }
        }
        if !self.n(e).has(bit::PENDING) {
            self.keep_text_placeable(e, r, inner.width);
        }
        r
    }

    fn place_panels(&mut self, scene: u32) {
        for i in 0..self.n(scene).kids.len() {
            let c = self.id(self.n(scene).kids, i);
            let s = self.style(c);
            if s.has(flag::PANEL3D) {
                let answer = self.size(c, size(320.0, INF));
                self.place(c, rect(0.0, 0.0, answer.width, answer.height));
            } else if s.has(flag::NODE3D) || self.n(c).kind.transparent() {
                self.place_panels(c);
            }
        }
    }

    fn view_below_root(&self, e: u32) -> Option<u32> {
        if self.n(e).kind != Kind::Bind || self.host(e).is_some() {
            return None;
        }
        let mut node = e;
        while self.n(node).kind == Kind::Bind && self.n(node).kids.len() == 1 {
            node = self.children(node)[0];
        }
        (!self.n(node).kind.transparent() && !self.style(node).has(flag::HIDDEN)).then_some(node)
    }

    #[allow(clippy::too_many_arguments)]
    fn overlay(
        &mut self,
        e: u32,
        s: &LayoutStyle,
        inner: Size,
        place: bool,
        fixed: bool,
        origin: Point,
        range: &mut WidthRange,
    ) -> Size {
        let kids = self.laid(e);
        if kids.is_empty() {
            return Size::default();
        }
        if let Some(view) = self.view_below_root(e) {
            if !place {
                return self.size(view, inner);
            }
            self.place(view, rect(origin.x, origin.y, inner.width, inner.height));
            return inner;
        }
        let base = self.sizes.len();
        let mut total = Size::default();
        let boxed = fixed || (place && inner.width.is_finite() && inner.height.is_finite());
        for i in 0..kids.len() {
            let c = self.id(kids, i);
            let cs = self.style(c);
            if cs.has(flag::MASK) {
                self.sizes.push(Size::default());
                continue;
            }
            let shares = cs.flags & (flag::SHARE_W | flag::SHARE_H);
            let answer = if boxed && !self.n(c).has(bit::MEASURED) && self.is_filling_picture(c) {
                inner
            } else {
                self.size(c, inner)
            };
            self.sizes.push(answer);
            total.width = max(total.width, answer.width);
            total.height = max(total.height, answer.height);
            if shares & flag::SHARE_W != 0 && inner.width.is_finite() {
                total.width = max(total.width, inner.width);
            }
            if shares & flag::SHARE_H != 0 && inner.height.is_finite() {
                total.height = max(total.height, inner.height);
            }
        }
        if !place
            && total.width < inner.width
            && inner.width.is_finite()
            && self.can_narrow(e, kids, inner.width)
        {
            *range = WidthRange::Narrower;
        }
        if place {
            self.place_overlay(kids, s, inner, total, origin, base);
        }
        self.sizes.truncate(base);
        total
    }

    fn place_overlay(&mut self, kids: Span, s: &LayoutStyle, inner: Size, total: Size, origin: Point, base: usize) {
        let area = size(
            if inner.width.is_finite() { inner.width } else { total.width },
            if inner.height.is_finite() { inner.height } else { total.height },
        );
        let pixel = s.has(flag::PIXEL_CENTER);
        let round = pixel && s.has(flag::ROUND_CENTER);
        let round_x = pixel && s.has(flag::ROUND_CENTER_X);
        let overflow = s.has(flag::OVERFLOW);
        for i in 0..kids.len() {
            let c = self.id(kids, i);
            let cs = self.style(c);
            if cs.has(flag::MASK) {
                self.size(c, area);
                self.place(c, rect(origin.x, origin.y, area.width, area.height));
                continue;
            }
            let answer = self.sizes[base + i];
            let w = if cs.max_width == INF {
                area.width
            } else if inner.width.is_finite() {
                min(answer.width, max(answer.width, 0.0))
            } else {
                answer.width
            };
            let h = if cs.max_height == INF { area.height } else { answer.height };
            let exact = self.fractional_frames && cs.has(flag::FRACTIONAL);
            let how = Centering { pixel: false, round, exact, overflow };
            let (free_x, free_y) = (inner.width - w, inner.height - h);
            let (x, y);
            if let (Some(ax), Some(ay)) = (cs.align_self.own(0), cs.align_self.own(1)) {
                let how = Centering { round: false, ..how };
                x = self.offset_for(ax, free_x, how);
                y = self.offset_for(ay, free_y, how);
            } else {
                let ay = s.align.axis(1);
                y = if round_x && ay == Align::Center && free_y.is_finite() && !exact {
                    free_y - (free_y / 2.0 * self.scale).floor() / self.scale
                } else {
                    self.offset_for(ay, free_y, how)
                };
                x = self.offset_for(s.align.axis(0), free_x, Centering { round: round || round_x, ..how });
            }
            self.place(c, rect(origin.x + x, origin.y + y, w, h));
        }
    }

    fn fills_fits_height(&mut self, c: u32, fits: u32) -> bool {
        self.style(c).max_height == INF
            || (self.host_kind(fits) == Some(Kind::VStack) && self.is_flexible(c, true))
    }

    fn measure_fit(&mut self, e: u32, kids: Span, inner: Size) -> (usize, Size) {
        let last = kids.len() - 1;
        let mut choice = last;
        let mut chosen = Size::default();
        for i in 0..kids.len() {
            let c = self.id(kids, i);
            let answer = self.size(c, size(inner.width, INF));
            if i == last || !inner.width.is_finite() || answer.width <= inner.width + 0.5 {
                choice = i;
                chosen = answer;
                break;
            }
        }
        if inner.height.is_finite() {
            let c = self.id(kids, choice);
            if self.style(c).height == INF {
                chosen = self.size(c, inner);
            } else if self.fills_fits_height(c, e) {
                chosen = size(self.size(c, inner).width, inner.height);
            } else if chosen.height > inner.height + 0.5 {
                chosen = self.size(c, inner);
            }
        }
        (choice, chosen)
    }

    fn fits(&mut self, e: u32, inner: Size, place: bool, origin: Point) -> Size {
        let kids = self.laid(e);
        if kids.is_empty() {
            if place {
                self.choose(e, 0);
            }
            return Size::default();
        }
        let (choice, chosen) = self.measure_fit(e, kids, inner);
        if place {
            self.choose(e, choice.min(u16::MAX as usize) as u16);
            for i in 0..kids.len() {
                let c = self.id(kids, i);
                let mut frame = rect(origin.x, origin.y, 0.0, 0.0);
                if i == choice {
                    let finite = inner.width.is_finite();
                    frame.width = if self.style(c).max_width == INF && finite {
                        inner.width
                    } else {
                        min(chosen.width, if finite { inner.width } else { chosen.width })
                    };
                    frame.height = chosen.height;
                }
                self.place(c, frame);
            }
        }
        chosen
    }

    pub fn first_baseline(&mut self, e: u32, area: Size, depth: usize) -> Option<f64> {
        if depth >= 16 {
            return None;
        }
        let s = *self.style(e);
        let top = s.padding.top + s.margin.top;
        let kind = self.n(e).kind;
        match kind {
            Kind::Text => return self.host.first_baseline(&self.l.tree, e).map(|b| b + top),
            Kind::TextField => {
                let height = max(0.0, area.height - s.margin.vertical());
                return self.host.field_baseline(&self.l.tree, e, height).map(|b| b + s.margin.top);
            }
            Kind::VStack
            | Kind::HStack
            | Kind::ZStack
            | Kind::Button
            | Kind::Group
            | Kind::List
            | Kind::HList
            | Kind::Fits => {}
            _ => return None,
        }
        let kids = self.laid(e);
        if kids.is_empty() {
            return None;
        }
        let aligned = s.has(flag::BASELINE);
        let row = kind.row() && aligned;
        let inner = size(
            max(0.0, area.width - s.margin.horizontal() - s.padding.horizontal()),
            max(0.0, area.height - s.margin.vertical() - s.padding.vertical()),
        );
        if row {
            if matches!(kind, Kind::HStack | Kind::Button)
                && (self.is_flexible(e, false) || self.any_flexible(kids, false))
            {
                return self.allocated_row_baseline(e, &s, kids, inner, depth).map(|b| top + b);
            }
            let lead = self.first_sharing(kids).unwrap_or(0);
            let mut has_baseline = false;
            let mut ascent = 0.0;
            for i in lead..kids.len() {
                let x = self.id(kids, i);
                if i != lead && !self.shares_baseline(x) {
                    continue;
                }
                let round = self.n(x).kind == Kind::Circle
                    && !self.style(x).height.is_finite()
                    && (kind == Kind::HList || !inner.width.is_finite() || !self.is_flexible(x, false));
                let line = if round {
                    let width =
                        if kind == Kind::HList { INF } else { self.percent_main(x, false, inner.width) };
                    self.size(x, size(width, inner.height)).height
                } else {
                    let own = self.size_height(x, inner.height);
                    match self.first_baseline(x, own, depth + 1) {
                        Some(b) => {
                            has_baseline = true;
                            b
                        }
                        None => own.height,
                    }
                };
                ascent = max(ascent, line);
            }
            return has_baseline.then_some(top + ascent);
        }
        let mut c = self.id(kids, 0);
        let mut answer = self.n(c).answer;
        match kind {
            Kind::Fits => {
                let (choice, chosen) = self.measure_fit(e, kids, inner);
                c = self.id(kids, choice);
                answer = chosen;
            }
            Kind::ZStack => answer = self.size(c, inner),
            Kind::HStack | Kind::Button | Kind::VStack => {
                if !aligned {
                    let mut range = WidthRange::Exact;
                    self.arrange(e, inner, false, false, &mut range, 0.0, 0.0);
                    answer = self.n(c).answer;
                }
            }
            _ => {}
        }
        let b = self.first_baseline(c, answer, depth + 1)?;
        if kind == Kind::VStack {
            return Some(top + self.column_start(&s, kids, inner.height) + b);
        }
        if matches!(kind, Kind::List | Kind::Fits) {
            return Some(top + b);
        }
        let a = self.style(c).align_self.own(1).unwrap_or(s.align.axis(1));
        let how = Centering { overflow: s.has(flag::OVERFLOW), ..Default::default() };
        Some(top + self.offset_for(a, inner.height - answer.height, how) + b)
    }

    pub fn first_sharing(&mut self, kids: Span) -> Option<usize> {
        (0..kids.len()).find(|&i| {
            let c = self.id(kids, i);
            self.shares_baseline(c)
        })
    }

    pub fn any_flexible(&mut self, kids: Span, vertical: bool) -> bool {
        (0..kids.len()).any(|i| {
            let c = self.id(kids, i);
            self.is_flexible(c, vertical)
        })
    }

    fn column_start(&mut self, s: &LayoutStyle, kids: Span, height: f64) -> f64 {
        if !height.is_finite() || self.any_flexible(kids, true) {
            return 0.0;
        }
        let mut used = or(s.spacing, 8.0) * (kids.len() - 1) as f64;
        for i in 0..kids.len() {
            used += self.n(self.id(kids, i)).answer.height;
        }
        self.justified_start(s, height - used)
    }
}

fn svg_size(natural: Size, inner: Size, width: f64, height: f64) -> Size {
    if natural.width.is_nan() {
        return Size::default();
    }
    let ratio = if natural.height > 0.0 { natural.width / natural.height } else { 1.0 };
    if width.is_finite() && height.is_nan() && inner.width.is_finite() {
        return size(inner.width, if ratio > 0.0 { inner.width / ratio } else { natural.height });
    }
    if height.is_finite() && width.is_nan() && inner.height.is_finite() {
        return size(inner.height * ratio, inner.height);
    }
    natural
}

fn has_fixed_size(s: &LayoutStyle, p: Size, width: f64, height: f64) -> bool {
    let fixes_width = !width.is_nan() && (width.is_finite() || p.width.is_finite());
    let fixes_height = !height.is_nan() && (height.is_finite() || p.height.is_finite());
    if fixes_width && fixes_height {
        return true;
    }
    s.aspect > 0.0 && if fixes_width { height.is_nan() } else { fixes_height && width.is_nan() }
}
