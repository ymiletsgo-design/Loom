use super::{Page, Surface};
use crate::{
    access::{self, AccessHost, key},
    controls::{
        Point,
        actions::Tap,
        batch::{CapturedInstances, Change, Input, TimedInput},
        hit::{HitWalk, stops_click},
        reorder::{self, Drag, Fate, Mode, Phase},
        text_drag::{LONGEST_SCROLL, SCROLL_INTERVAL},
    },
    display::{Affine, Ink, RowSlide, Shell},
    identity::InstanceId,
    layout::{
        page::{PageLayout, TextHost},
        rows::known,
        style::flag,
        tree::{Kind, NIL, Tree, bit},
    },
    model::Frame,
    session::Event,
    values::{Error, Result},
};
use loom_motion::{Curve, slide_curve};
use std::{
    cmp::Ordering,
    panic::{AssertUnwindSafe, catch_unwind},
};

const HOLD: f64 = 0.35;

#[derive(Clone, Copy)]
pub(crate) struct Slide {
    pub from: Point,
    pub curve: Curve,
    pub start: f64,
}

impl Slide {
    fn new(from: Point, to: Point, curve: Curve, start: f64) -> Option<Self> {
        (from != to).then(|| Self { from: Point { x: from.x - to.x, y: from.y - to.y }, curve, start })
    }

    pub fn moves(&self, now: f64) -> bool {
        now - self.start < self.curve.duration
    }

    fn left(slide: Option<&Self>, now: f64) -> Point {
        slide.map_or(Point::default(), |slide| {
            let left = 1. - slide.curve.progress(now - slide.start);
            Point { x: slide.from.x * left, y: slide.from.y * left }
        })
    }
}

#[derive(Clone, Copy)]
struct Place {
    list: u32,
    row: u32,
    container: u32,
    slot: Frame,
}

impl Place {
    fn origin(&self) -> Point {
        Point { x: self.slot.x, y: self.slot.y }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ShownDrag {
    pub list: u32,
    pub row: u32,
    pub container: u32,
    pub slot: Frame,
    pub at: Point,
    pub gap: Point,
    pub corners: Point,
    pub has_plate: bool,
    pub moves: bool,
    now: f64,
}

#[derive(Clone, Copy)]
pub(crate) struct RowCanvas {
    pub origin: [f64; 2],
    pub ink: Ink,
    pub turn: Affine,
    pub viewport: Option<(u32, Shell, Affine)>,
    pub opacity: f64,
}

pub(crate) struct RowDrag {
    row: reorder::Row,
    mode: Mode,
    list: InstanceId,
    id: InstanceId,
    pressed: Affine,
    pointer: Option<Point>,
    down: Point,
    scrolled: Point,
    origin: Point,
    due: Option<f64>,
    pub hosted: bool,
    pub settling: Option<Slide>,
    pub gap: Option<Slide>,
    pub corners: Option<Slide>,
    slides: Vec<(InstanceId, Slide)>,
    shown: Option<ShownDrag>,
    pub canvas: Option<RowCanvas>,
}

impl RowDrag {
    fn is_lifted(&self) -> bool {
        self.row.drag.phase() != Phase::Waiting
    }

    fn curve(&self) -> Curve {
        if self.mode.hold { Curve::named("easeOut", 0.2, 0.) } else { Curve::named("default", 0.25, 0.) }
    }

    fn has_plate(&self) -> bool {
        !self.mode.hold && !self.mode.horizontal
    }

    pub fn id(&self) -> InstanceId {
        self.id
    }

    pub fn shown(&self) -> Option<&ShownDrag> {
        self.shown.as_ref()
    }

    pub fn slide(&self, row: InstanceId, now: f64) -> Point {
        Slide::left(
            self.slides
                .binary_search_by_key(&row.0, |&(id, _)| id.0)
                .ok()
                .map(|at| &self.slides[at].1),
            now,
        )
    }

    pub fn moves(&self, now: f64) -> bool {
        if self.hosted { return false }
        let own = [&self.settling, &self.gap, &self.corners].into_iter().flatten();
        own.chain(self.slides.iter().map(|(_, slide)| slide)).any(|slide| slide.moves(now))
    }

    pub fn due(&self) -> Option<f64> {
        self.due
    }
}

impl PageLayout {
    pub fn lifted_offset(&self, e: u32) -> Option<Point> {
        let drag = self.row_drag.as_deref()?.shown()?;
        self.is_inside(e, drag.row).then(|| self.dragged_offset(drag.row))
    }

    pub fn is_held_row(&self, e: u32) -> bool {
        self.row_drag.as_deref().and_then(RowDrag::shown).is_some_and(|drag| drag.row == e)
    }

    pub fn dragged_offset(&self, row: u32) -> Point {
        let Some(drag) = self.row_drag.as_deref() else { return Point::default() };
        match drag.shown() {
            Some(shown) if shown.row == row => Point { x: shown.at.x - shown.slot.x, y: shown.at.y - shown.slot.y },
            Some(shown) => drag.slide(self.identity(row), shown.now),
            None => Point::default(),
        }
    }
}

impl ShownDrag {
    pub fn time(&self) -> f64 {
        self.now
    }
}

fn apply(map: Affine, p: Point) -> Point {
    Point { x: map.a * p.x + map.c * p.y + map.tx, y: map.b * p.x + map.d * p.y + map.ty }
}

fn joined(a: Option<Frame>, b: Frame) -> Option<Frame> {
    let Some(a) = a else { return Some(b) };
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let (right, bottom) = ((a.x + a.width).max(b.x + b.width), (a.y + a.height).max(b.y + b.height));
    Some(Frame { x, y, width: right - x, height: bottom - y })
}

fn views(tree: &Tree, row: u32, see: &mut impl FnMut(u32)) {
    for &child in tree.children(row) {
        if tree.style(child).has(flag::HIDDEN) {
            continue;
        }
        if tree.n(child).kind.transparent() { views(tree, child, see) } else { see(child) }
    }
}

pub(crate) fn slot(tree: &Tree, row: u32) -> Frame {
    let mut slot = None;
    let mut dividers = None;
    views(tree, row, &mut |view| {
        let node = tree.n(view);
        let rect = if node.kind == Kind::Divider { &mut dividers } else { &mut slot };
        *rect = joined(*rect, node.frame);
    });
    let slot = slot.or(dividers);
    slot.unwrap_or_default()
}

fn mirror(page: &PageLayout, row: u32, container: u32) -> Option<f64> {
    let mut first = None;
    views(&page.layout.tree, row, &mut |view| first = first.or(Some(view)));
    first.filter(|&view| page.layout.tree.n(view).has(bit::MIRRORED)).map(|_| page.layout.mirror_width(container))
}

fn row_frame(mut frame: Frame, mirror: Option<f64>) -> Frame {
    if let Some(width) = mirror {
        frame.x = width - (frame.x + frame.width);
    }
    frame
}

fn empty_slot(end: f64, horizontal: bool) -> Frame {
    if horizontal { Frame { x: end, ..Frame::default() } } else { Frame { y: end, ..Frame::default() } }
}

fn slots(page: &PageLayout, list: u32, container: u32) -> Vec<Frame> {
    let tree = &page.layout.tree;
    let horizontal = reorder::horizontal(tree.n(container).kind);
    let mut end = 0.;
    let rows = tree.children(list).iter().map(|&row| {
        let mut slot = None;
        views(tree, row, &mut |view| {
            let node = tree.n(view);
            let width = node.has(bit::MIRRORED).then(|| page.layout.mirror_width(container));
            slot = joined(slot, row_frame(node.frame, width));
        });
        let slot = slot.unwrap_or_else(|| empty_slot(end, horizontal));
        end = if horizontal { slot.x + slot.width } else { slot.y + slot.height };
        slot
    });
    rows.collect()
}

fn resized(kept: &[Frame], shown: &[Frame], from: usize, hole: usize, horizontal: bool) -> Vec<Frame> {
    let mut slots = kept.to_vec();
    let start = |slot: &Frame| if horizontal { slot.x } else { slot.y };
    let size = |slot: &Frame| if horizontal { slot.width } else { slot.height };
    let is_same = kept.len() != shown.len()
        || shown.iter().enumerate().all(|(index, slot)| size(slot) == size(&kept[earlier(index, from, hole)]));
    let Some(mut next) = shown.first().map(start).filter(|_| !is_same) else { return slots };
    for (index, slot) in shown.iter().enumerate() {
        let kept = &mut slots[earlier(index, from, hole)];
        (kept.width, kept.height) = (slot.width, slot.height);
    }
    for (index, slot) in slots.iter_mut().enumerate() {
        if horizontal { slot.x = next } else { slot.y = next }
        let gap = shown.get(index + 1).map_or(0., |after| start(after) - start(&shown[index]) - size(&shown[index]));
        next += size(slot) + gap;
    }
    slots
}

fn leaves_press(kind: Option<Kind>) -> bool {
    kind.is_some_and(|kind| {
        kind.is_input() || matches!(kind, Kind::Toggle | Kind::Slider | Kind::StepSlider | Kind::Segments | Kind::ColorPicker)
    })
}

enum RowPress {
    Outside,
    Disabled,
    Move(access::Move),
}

fn earlier(index: usize, from: usize, to: usize) -> usize {
    if index == to {
        from
    } else if (from..to).contains(&index) {
        index + 1
    } else if to < index && index <= from {
        index - 1
    } else {
        index
    }
}

impl Page<'_> {
    pub fn row_hold(&self) -> Option<(f64, f64)> {
        let drag = self.layout.row_drag.as_deref()?;
        if drag.is_lifted() { return None; }
        Some((drag.due?, HOLD))
    }

    pub fn is_reordering(&self) -> bool {
        self.layout.row_drag.is_some()
    }

    pub fn drags_rows_of(&self, list: InstanceId) -> bool {
        self.layout.row_drag.as_ref().is_some_and(|drag| drag.list == list && drag.is_lifted())
    }

    pub fn lifted_row_hole(&self) -> Option<usize> {
        self.layout.row_drag.as_ref().filter(|drag| drag.is_lifted()).map(|drag| drag.row.drag.hole())
    }

    pub(super) fn takes_rows(&self, inputs: &[TimedInput<'_>]) -> bool {
        self.is_reordering()
            || inputs.iter().any(|input| matches!(input.event, Input::Press { .. } | Input::ClickPress { .. }))
                && self.has_row_moves()
    }

    fn has_row_moves(&self) -> bool {
        self.session.properties().iter().any(|property| property.key == key::ON_MOVE)
    }

    pub(super) fn control_rows(
        &mut self,
        inputs: &[TimedInput<'_>],
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
        mut tap: impl FnMut(u32, Option<Point>, bool) -> Tap,
    ) -> Result<()> {
        let mut changes = Vec::new();
        for batch in inputs.split_inclusive(|input| !matches!(input.event, Input::HoldShift | Input::KeepPage | Input::RepeatsKey)) {
            let input = &batch[batch.len() - 1];
            match input.event {
                Input::Press { .. } | Input::ClickPress { .. } => self.safely(|page| page.finish_row(surface, host))?,
                Input::Hover { content_changed: false, .. } => self.safely(|page| page.cancel_row(surface, host).map(|_| ()))?,
                Input::Key("escape") => {
                    let mut cancelled = self.cancel_text_drag();
                    if !cancelled {
                        self.safely(|page| {
                            let tabs = page.cancel_tabs(input.time, surface, host)?;
                            let row = page.cancel_row(surface, host)?;
                            cancelled = tabs || row;
                            Ok(())
                        })?;
                    }
                    if cancelled {
                        changes.push(Change::Consumed);
                        continue;
                    }
                }
                _ => {}
            }
            self.control(batch, surface, host, &mut tap)?;
            let before = changes.len();
            changes.extend_from_slice(self.changes());
            let time = input.time;
            self.safely(|page| match input.event {
                Input::Press { point } | Input::ClickPress { point, .. } => {
                    if changes[before..].contains(&Change::Consumed) { Ok(()) } else { page.press_row(point, time) }
                }
                Input::MovePress { point, .. } => page.drag_row(point, time, surface, host, &mut changes),
                Input::Release { cancelled: false, .. } => page.drop_row(time, surface, host),
                Input::Release { .. } => page.cancel_row(surface, host).map(|_| ()),
                Input::DragMove { .. } if page.lifted_row_hole().is_none() && changes[before..].iter().any(|change| matches!(change, Change::Drag { .. })) => page.cancel_row(surface, host).map(|_| ()),
                Input::CancelPress => page.finish_row(surface, host),
                _ => Ok(()),
            })?;
        }
        if let Some(state) = &mut self.interaction {
            state.controls.report(changes);
        }
        Ok(())
    }

    pub(super) fn safely(&mut self, act: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let result = catch_unwind(AssertUnwindSafe(|| act(self))).unwrap_or(Err(Error::PageFault));
        self.settle(&result);
        result
    }

    fn changes(&self) -> &[Change] {
        self.interaction.as_ref().map_or(&[], |state| state.controls.changes())
    }

    pub(super) fn captured(&mut self) -> Result<CapturedInstances> {
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        Ok(state.controls.capture(&mut self.session))
    }

    pub(super) fn show_rows(
        &mut self,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
        captured: CapturedInstances,
    ) -> Result<()> {
        self.layout.redraw();
        self.present_with_field(surface, host, false, None, Some(captured))
    }

    fn content_map(&mut self, element: u32) -> Result<Option<Affine>> {
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        state.view.sync_drawn(&self.session, &mut self.layout, self.display.drawing())?;
        let scene = state.view.scene().ok_or(Error::PageFault)?;
        let instance = self.layout.instance_of(element);
        let offset = self.layout.layout.tree.offset(element);
        let mut walk = HitWalk::default();
        let mut at = |x, y| walk.point_inside(&scene.tree, scene.root, instance, Point { x, y });
        let (Some(o), Some(x), Some(y)) = (at(0., 0.), at(1., 0.), at(0., 1.)) else { return Ok(None) };
        let plain = |v: f64| if (v - v.round()).abs() < 1e-9 { v.round() } else { v };
        Ok(Some(Affine {
            a: plain(x.x - o.x),
            b: plain(x.y - o.y),
            c: plain(y.x - o.x),
            d: plain(y.y - o.y),
            tx: o.x + offset.x,
            ty: o.y + offset.y,
        }))
    }

    fn place(&self, drag: &RowDrag) -> Option<Place> {
        let (list, row) = (self.layout.live(drag.list)?, self.layout.live(drag.id)?);
        let tree = &self.layout.layout.tree;
        (tree.n(row).parent == list).then_some(())?;
        Some(Place { list, row, container: tree.host(row)?, slot: slot(tree, row) })
    }

    fn is_current(&self, drag: &RowDrag) -> bool {
        let row = self.layout.live(drag.id).map(|row| self.layout.instance_of(row) as usize);
        let index = row.and_then(|row| self.session.instances().get(row)?.row_index);
        self.place(drag).is_some()
            && drag.row.current(index.map(|index| index as usize), self.session.display_order(drag.list))
    }

    fn row_scroll(&self, drag: &RowDrag, container: u32) -> Option<u32> {
        let tree = &self.layout.layout.tree;
        let kind = if drag.mode.horizontal { Kind::HScroll } else { Kind::Scroll };
        let mut at = container;
        while at != NIL && (tree.n(at).kind != kind || tree.is_pager(at)) {
            at = tree.n(at).parent;
        }
        (at != NIL).then_some(at)
    }

    fn scrolled(&self, container: u32) -> Point {
        let tree = &self.layout.layout.tree;
        let (mut at, mut scrolled) = (container, Point::default());
        while at != NIL {
            if matches!(tree.n(at).kind, Kind::Scroll | Kind::HScroll) {
                let offset = tree.offset(at);
                (scrolled.x, scrolled.y) = (scrolled.x + offset.x, scrolled.y + offset.y);
            }
            at = tree.n(at).parent;
        }
        scrolled
    }

    fn has_scrolled(&self, drag: &RowDrag) -> bool {
        self.place(drag).is_some_and(|place| {
            let now = self.scrolled(place.container);
            (now.x - drag.scrolled.x).abs() > 2. || (now.y - drag.scrolled.y).abs() > 2.
        })
    }

    fn row_press_at(&mut self, point: Point) -> Result<RowPress> {
        if !self.layout.follows(&self.session) {
            return Ok(RowPress::Outside);
        }
        self.sync_controls()?;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        if state.controls.holds_link() {
            return Ok(RowPress::Outside);
        }
        let scene = state.view.scene().ok_or(Error::PageFault)?;
        let mut walk = HitWalk::default();
        if scene.bar_at(&mut walk, point).is_some() {
            return Ok(RowPress::Outside);
        }
        let instances = self.session.instances();
        let kind = |at: u32| Kind::from_code(instances[at as usize].kind);
        let control = walk.first(&scene.tree, scene.root, point, |hit| {
            leaves_press(kind(hit.instance)) || scene.targets[hit.instance as usize].control.interactive()
        });
        if let Some(control) = control
            && leaves_press(kind(control.instance))
            && !access::waits(&self.session, control.instance)?
        {
            return Ok(RowPress::Outside);
        }
        let hit = walk.first(&scene.tree, scene.root, point, |hit| {
            !matches!(access::list_and_row(&self.session, hit.instance), Ok(None))
                || scene.targets[hit.instance as usize].control.interactive()
                || stops_click(&scene.tree, scene.targets, hit.instance)
        });
        let Some(hit) = hit else { return Ok(RowPress::Outside) };
        if access::waits(&self.session, hit.instance)? {
            return Ok(RowPress::Outside);
        }
        if access::list_and_row(&self.session, hit.instance)?.is_none() {
            return Ok(RowPress::Outside);
        }
        if scene.targets[hit.instance as usize].control.disabled {
            return Ok(RowPress::Disabled);
        }
        Ok(access::moving(&self.session, &self.layout, hit.instance, 0)?.map_or(RowPress::Disabled, RowPress::Move))
    }

    pub fn row_keeps_focus(&mut self, point: Point) -> Result<bool> {
        Ok(self.has_row_moves() && matches!(self.row_press_at(point)?, RowPress::Move(_)))
    }

    pub fn takes_row_press(&mut self, point: Point, surface: Surface, host: &mut (impl TextHost + AccessHost)) -> Result<bool> {
        if self.has_row_moves() {
            self.follow_session(surface, host)?;
        }
        self.row_keeps_focus(point)
    }

    pub(super) fn row_preserves_editor(&mut self, point: Point) -> Result<bool> {
        Ok(self.is_reordering() || self.has_row_moves() && !matches!(self.row_press_at(point)?, RowPress::Outside))
    }

    pub fn finger_reach(&mut self, point: Point, in_scroll: bool) -> Result<crate::controls::gesture::Reach> {
        if !self.layout.follows(&self.session) {
            return Ok(crate::controls::gesture::Reach::Scroll);
        }
        let mut targets = self.after_slide(None, |controls, scene, session| controls.finger_targets(scene, point, in_scroll, session))?;
        let row = if self.has_row_moves() { self.row_press_at(point)? } else { RowPress::Outside };
        targets.movable_row = matches!(row, RowPress::Move(_));
        Ok(targets.reach())
    }

    fn press_row(&mut self, point: Point, time: f64) -> Result<()> {
        let RowPress::Move(found) = self.row_press_at(point)? else { return Ok(()) };
        let instances = self.session.instances();
        let (list, id) = (instances[found.list as usize].identity, instances[found.row as usize].identity);
        let (Some(row), Some(loops)) = (self.layout.element(found.row as usize), self.layout.element(found.list as usize)) else {
            return Ok(());
        };
        let tree = &self.layout.layout.tree;
        let Some(container) = tree.host(row) else { return Ok(()) };
        let mut count = 0;
        views(tree, row, &mut |_| count += 1);
        if count == 0 {
            return Ok(());
        }
        let is_grid = tree.n(container).kind == Kind::Grid;
        let lazy = tree.is_lazy(loops);
        let mode = Mode {
            horizontal: reorder::horizontal(tree.n(container).kind),
            hold: access::holds(&self.session, found.list, key::HOLD)?,
            grid: if lazy { tree.rows(loops).has_cells() } else { is_grid && count == 1 },
            lazy,
        };
        let slot = slot(tree, row);
        let Some(pressed) = self.content_map(container)? else { return Ok(()) };
        let Some(drag) = Drag::new(found.from as usize, found.range, apply(pressed, point), slot, mode) else {
            return Ok(());
        };
        let scrolled = self.scrolled(container);
        self.layout.row_drag = Some(Box::new(RowDrag {
            row: reorder::Row::new(drag),
            mode,
            list,
            id,
            pressed,
            pointer: None,
            down: point,
            scrolled,
            origin: Point { x: slot.x, y: slot.y },
            due: mode.hold.then_some(time + HOLD),
            hosted: self.surface.host_row_tracks && self.layout.native_loops,
            settling: None,
            gap: None,
            corners: None,
            slides: Vec::new(),
            shown: None,
            canvas: None,
        }));
        Ok(())
    }

    fn lift(&mut self, drag: &mut RowDrag) -> Result<bool> {
        let Some(place) = self.place(drag) else { return Ok(false) };
        let row = self.layout.instance_of(place.row);
        let Some(found) = access::moving(&self.session, &self.layout, row, usize::MAX)? else { return Ok(false) };
        drag.row.drag.range = found.range;
        let slots = if drag.mode.lazy { Vec::new() } else { slots(&self.layout, place.list, place.container) };
        drag.origin = place.origin();
        let order = self.session.display_order(drag.list);
        Ok(drag.row.lift(Some(found.from as usize), order, drag.origin, &slots))
    }

    fn let_press_go(
        &mut self,
        time: f64,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<()> {
        let inputs = [Input::CancelPress, Input::PressHandlerEnd { point: None }].map(|event| TimedInput { time, event });
        self.control(&inputs, surface, host, |_, _, _| Tap::default())?;
        self.interaction.as_mut().ok_or(Error::PageFault)?.controls.forget_drag();
        Ok(())
    }

    fn target(&mut self, drag: &RowDrag, place: &Place) -> Result<Point> {
        let Some(pointer) = drag.pointer else { return Ok(place.origin()) };
        let Some(map) = self.content_map(place.container)? else { return Ok(place.origin()) };
        let edge = match self.row_scroll(drag, place.container) {
            Some(scroll) if scroll == place.container => Some(Point::default()),
            Some(scroll) => self.content_map(scroll)?.and_then(Affine::inverse).map(|back| apply(map, apply(back, Point::default()))),
            None => None,
        };
        let start = if drag.mode.horizontal {
            edge.map(|edge| edge.x)
        } else {
            Some(edge.unwrap_or_else(|| apply(map, Point::default())).y)
        };
        Ok(drag.row.drag.position(apply(map, pointer), drag.origin, start))
    }

    fn position(&mut self, drag: &RowDrag, place: &Place, now: f64) -> Result<Point> {
        let base = if drag.row.drag.phase() == Phase::Dragging { self.target(drag, place)? } else { place.origin() };
        let left = Slide::left(drag.settling.as_ref(), now);
        Ok(Point { x: base.x + left.x, y: base.y + left.y })
    }

    fn drag_row(
        &mut self,
        point: Point,
        time: f64,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
        changes: &mut Vec<Change>,
    ) -> Result<()> {
        if self.interaction.as_ref().is_some_and(|state| state.controls.drags()) {
            return Ok(());
        }
        let Some(drag) = &mut self.layout.row_drag else { return Ok(()) };
        if !drag.is_lifted() {
            let pressed = apply(drag.pressed, point);
            if !drag.row.drag.starts_lift(pressed) || !self.raise_row(time, surface, host)? {
                return Ok(());
            }
            changes.extend_from_slice(self.changes());
        }
        self.carry_row(point, Some(false), time, surface, host)
    }

    fn carry_row(
        &mut self,
        point: Point,
        edge: Option<bool>,
        time: f64,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<()> {
        let Some(mut drag) = self.layout.row_drag.take_if(|drag| drag.row.drag.phase() == Phase::Dragging) else {
            return Ok(());
        };
        let captured = self.captured()?;
        if !self.is_current(&drag) {
            self.session.release_order();
            return self.show_rows(surface, host, captured);
        }
        if let Some(is_resting) = edge {
            let scrolls = self.scroll_near_edge(&drag, point, is_resting, time)?;
            drag.due = scrolls.then_some(time + SCROLL_INTERVAL);
        }
        if let Some(place) = self.place(&drag) {
            let start = self.position(&drag, &place, time)?;
            drag.pointer = Some(point);
            let end = self.target(&drag, &place)?;
            if start != end && drag.row.drag.springs() && !surface.reduces_motion {
                drag.settling = Slide::new(start, end, slide_curve(0.2), time);
            }
            if let Some(index) = self.hole(&drag, &place, point)? {
                self.move_hole(&mut drag, &place, index, time, surface, host)?;
            }
            drag.scrolled = self.scrolled(place.container);
        }
        self.layout.row_drag = Some(drag);
        self.show_rows(surface, host, captured)
    }

    fn raise_row(&mut self, time: f64, surface: Surface, host: &mut (impl TextHost + AccessHost)) -> Result<bool> {
        let Some(mut drag) = self.layout.row_drag.take() else { return Ok(false) };
        if !self.lift(&mut drag)? {
            return Ok(false);
        }
        drag.due = None;
        self.layout.row_drag = Some(drag);
        self.let_press_go(time, surface, host)?;
        Ok(true)
    }

    fn scroll_near_edge(&mut self, drag: &RowDrag, point: Point, is_resting: bool, time: f64) -> Result<bool> {
        let container = self.place(drag).map(|place| place.container);
        let Some(scroll) = container.and_then(|container| self.row_scroll(drag, container)) else { return Ok(false) };
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        state.view.sync_drawn(&self.session, &mut self.layout, self.display.drawing())?;
        let Some(frame) = state.view.drawn_frame(self.layout.instance_of(scroll)) else { return Ok(false) };
        let past = drag.row.drag.autoscroll(point, frame);
        let past = if is_resting { past.clamp(-LONGEST_SCROLL, LONGEST_SCROLL) } else { past };
        let scrolls = past != 0. && self.layout.scroll_by(scroll, past);
        if scrolls {
            let id = self.layout.identity(scroll);
            self.layout.cancel_scroll(scroll);
            self.slides.stop(id);
            if !drag.mode.horizontal {
                state.controls.bars.scrolled = Some((id, time));
            }
        }
        Ok(scrolls)
    }

    fn hole(&mut self, drag: &RowDrag, place: &Place, point: Point) -> Result<Option<usize>> {
        let Some(map) = self.content_map(place.container)? else { return Ok(None) };
        let tree = &self.layout.layout.tree;
        let padding = tree.style(place.container).padding;
        let padding = Point { x: padding.leading, y: padding.top };
        let mirror = mirror(&self.layout, place.row, place.container);
        let hole = drag.row.drag.hole();
        let shown = if drag.mode.lazy || drag.mode.grid { Vec::new() } else { slots(&self.layout, place.list, place.container) };
        let from = drag.row.drag.from();
        let slots = resized(&drag.row.slots, &shown, from, hole, drag.mode.horizontal);
        let found = drag.mode.target(apply(map, point), mirror, padding, &slots, hole, |point| {
            let rows = tree.rows(place.list);
            if drag.mode.grid {
                rows.cell_at(crate::layout::tree::Point { x: point.x, y: point.y })
            } else {
                let at = if drag.mode.horizontal { point.x } else { point.y };
                rows.index_at(at).map(|found| {
                    let height = |i: usize| rows.heights.get(i).map(|&h| known(h, rows.resolved_estimate())).unwrap_or_default();
                    let (held, spare) = (height(hole), height(found) - height(hole));
                    let into = at - rows.offsets[found];
                    match found.cmp(&hole) {
                        Ordering::Greater if into < spare => found - 1,
                        Ordering::Less if spare > 0. && into >= held => found + 1,
                        _ => found,
                    }
                })
            }
        });
        let Some(found) = found else { return Ok(None) };
        let mut failure = None;
        let index = drag.row.drag.destination(found as isize, |index| {
            self.is_movable_at(drag.list, index).unwrap_or_else(|error| {
                failure = Some(error);
                false
            })
        });
        match failure {
            Some(error) => Err(error),
            None => Ok((index != hole && index < self.row_count(place.list)).then_some(index)),
        }
    }

    fn is_movable_at(&mut self, list: InstanceId, index: usize) -> Result<bool> {
        self.layout.build_row_at(&mut self.session, list, index as u32)?;
        let Some(list) = self.layout.live(list) else { return Ok(false) };
        let row = self.layout.layout.tree.rows(list).elements.get(index).copied();
        row.filter(|&row| row != NIL).map_or(Ok(false), |row| access::is_movable(&self.session, &self.layout, row))
    }

    fn row_count(&self, list: u32) -> usize {
        let tree = &self.layout.layout.tree;
        if tree.is_lazy(list) { tree.rows(list).elements.len() } else { tree.children(list).len() }
    }

    fn built_rows(&self, list: u32) -> Vec<(usize, u32)> {
        let tree = &self.layout.layout.tree;
        let rows = if tree.is_lazy(list) { &tree.rows(list).elements } else { tree.children(list) };
        rows.iter().copied().enumerate().filter(|&(_, row)| row != NIL).collect()
    }

    fn shift(
        &mut self,
        drag: &mut RowDrag,
        place: &Place,
        to: usize,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<()> {
        let mut scrolls = Vec::new();
        let mut at = place.container;
        while at != NIL {
            let tree = &self.layout.layout.tree;
            if matches!(tree.n(at).kind, Kind::Scroll | Kind::HScroll) {
                scrolls.push((self.layout.identity(at), tree.offset(at), tree.sticks_to_bottom(at)));
            }
            at = tree.n(at).parent;
        }
        let instance = self.layout.instance_of(place.list);
        self.session.step(&[Event::Reorder { instance, from: drag.row.drag.hole() as u32, to: to as u32 }])?;
        self.session.show(&mut self.layout, host, surface.viewport)?;
        for (scroll, offset, sticks) in scrolls {
            if let Some(scroll) = self.layout.live(scroll) {
                let state = self.layout.layout.tree.own_scroll(scroll);
                (state.offset, state.sticks_to_bottom) = (offset, sticks);
            }
        }
        drag.row.moved_to(to, self.session.display_order(drag.list));
        if let Some(list) = self.layout.live(drag.list)
            && let Some((_, row)) = self.built_rows(list).into_iter().find(|&(index, _)| index == to)
        {
            drag.id = self.layout.identity(row);
        }
        Ok(())
    }

    fn slide_row_views(&mut self, row: u32, slide: Slide, corners: Option<Option<Slide>>) {
        let corners = corners.or_else(|| self.layout.carried_plate(row).map(|plate| plate.corners));
        let mut parts = Vec::new();
        views(&self.layout.layout.tree, row, &mut |e| parts.push(self.layout.identity(e)));
        self.layout.slide_rows(parts.iter().map(|&id| (id, RowSlide {
            offset: Some([slide.from.x, slide.from.y]), start: slide.start, curve: slide.curve, fades: false, height: None,
        })));
        if let (Some(corners), Some(&part)) = (corners, parts.first()) {
            self.layout.carry_plate(row, part, corners);
        }
    }

    fn move_hole(
        &mut self,
        drag: &mut RowDrag,
        place: &Place,
        to: usize,
        now: f64,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<()> {
        let from = drag.row.drag.hole();
        let origin = |page: &PageLayout, row| {
            let slot = slot(&page.layout.tree, row);
            Point { x: slot.x, y: slot.y }
        };
        let moved = |at: Point, by: Point| Point { x: at.x + by.x, y: at.y + by.y };
        let before: Vec<_> = self.built_rows(place.list).into_iter().filter(|&(_, row)| row != place.row).map(|(index, row)| {
            (index, moved(origin(&self.layout, row), drag.slide(self.layout.identity(row), now)))
        }).collect();
        let (gap, corners) = (Slide::left(drag.gap.as_ref(), now), Slide::left(drag.corners.as_ref(), now));
        self.shift(drag, place, to, surface, host)?;
        drag.slides.clear();
        if surface.reduces_motion {
            drag.gap = None;
            drag.corners = None;
            return Ok(());
        }
        let Some(new) = self.place(drag) else { return Ok(()) };
        let curve = drag.curve();
        for (index, row) in self.built_rows(new.list) {
            let old = earlier(index, from, to);
            if let Ok(at) = before.binary_search_by_key(&old, |&(index, _)| index)
                && let Some(slide) = Slide::new(before[at].1, origin(&self.layout, row), curve, now)
            {
                if drag.hosted { self.slide_row_views(row, slide, None); }
                else { drag.slides.push((self.layout.identity(row), slide)); }
            }
        }
        drag.slides.sort_unstable_by_key(|&(id, _)| id.0);
        drag.gap = Slide::new(moved(place.origin(), gap), new.origin(), curve, now);
        drag.corners = Slide::new(moved(new.origin(), corners), place.origin(), Curve::named("easeOut", 0.18, 0.), now);
        Ok(())
    }

    fn drop_row(&mut self, time: f64, surface: Surface, host: &mut (impl TextHost + AccessHost)) -> Result<()> {
        let Some(mut drag) = self.layout.row_drag.take_if(|drag| drag.row.drag.phase() == Phase::Dragging) else {
            return self.cancel_row(surface, host).map(|_| ());
        };
        let captured = self.captured()?;
        let mut lands = false;
        if drag.row.drag.moved() && self.is_current(&drag) && let Some(place) = self.place(&drag) {
            let tree = &self.layout.layout.tree;
            let rows = if tree.is_lazy(place.list) { &tree.rows(place.list).elements } else { tree.children(place.list) };
            let hole = drag.row.drag.hole();
            let mut to = drag.row.drag.from();
            if to >= rows.len() || hole >= rows.len() {
                self.session.release_order();
                return self.show_rows(surface, host, captured);
            }
            while to != hole {
                let row = rows[to];
                if row != NIL && !access::is_movable(&self.session, &self.layout, row)? {
                    break;
                }
                to = if to < hole { to + 1 } else { to - 1 };
            }
            if to != hole {
                self.move_hole(&mut drag, &place, to, time, surface, host)?;
            }
        }
        if let Some(place) = self.place(&drag) {
            let at = self.position(&drag, &place, time)?;
            drag.row.drag.land();
            let curve = drag.curve();
            drag.settling = Slide::new(at, place.origin(), curve, time);
            if let Some(slide) = drag.settling && !surface.reduces_motion {
                if drag.hosted {
                    self.slide_row_views(place.row, slide, drag.has_plate().then_some(drag.corners));
                } else {
                    drag.due = Some(time + curve.duration);
                    lands = true;
                }
            }
        }
        self.tell_move(&drag)?;
        self.layout.row_drag = lands.then_some(drag);
        self.show_rows(surface, host, captured)
    }

    fn tell_move(&mut self, drag: &RowDrag) -> Result<()> {
        let (list, is_current) = (self.layout.live(drag.list), self.is_current(drag));
        self.session.release_order();
        if let Some((from, to)) = drag.row.finish(true, is_current)
            && let Some(list) = list
        {
            let instance = self.layout.instance_of(list);
            self.session.step(&[Event::Moved { instance, from: from as u32, to: to as u32 }])?;
        }
        Ok(())
    }

    pub(super) fn cancel_row(&mut self, surface: Surface, host: &mut (impl TextHost + AccessHost)) -> Result<bool> {
        let Some(mut drag) = self.layout.row_drag.take_if(|drag| drag.row.drag.phase() != Phase::Landing) else {
            return Ok(false);
        };
        if !drag.is_lifted() {
            return Ok(false);
        }
        let captured = self.captured()?;
        if drag.row.drag.moved()
            && self.is_current(&drag)
            && let Some(place) = self.place(&drag)
            && drag.row.drag.from() < self.row_count(place.list)
        {
            let (from, hole) = (drag.row.drag.from(), drag.row.drag.hole());
            let identity = self.layout.identity(place.list);
            self.shift(&mut drag, &place, from, surface, host)?;
            self.cancelled_row_move = Some((identity, hole as u32, from as u32));
        }
        self.session.release_order();
        self.show_rows(surface, host, captured)?;
        Ok(true)
    }

    fn finish_row(&mut self, surface: Surface, host: &mut (impl TextHost + AccessHost)) -> Result<()> {
        match self.layout.row_drag.take_if(|drag| drag.row.drag.phase() == Phase::Landing) {
            None => self.cancel_row(surface, host).map(|_| ()),
            Some(_) => {
                let captured = self.captured()?;
                self.show_rows(surface, host, captured)
            }
        }
    }

    pub(super) fn time_row(&mut self, surface: Surface, host: &mut (impl TextHost + AccessHost)) -> Result<()> {
        if self.layout.row_drag.is_none() {
            return Ok(());
        }
        self.safely(|page| {
            page.check_row(surface, host)?;
            page.follow_row(surface, host)?;
            page.follow_content(surface, host)
        })
    }

    fn follow_row(&mut self, surface: Surface, host: &mut (impl TextHost + AccessHost)) -> Result<()> {
        let Some(drag) = self.layout.row_drag.as_mut() else { return Ok(()) };
        let Some(due) = drag.due.take_if(|due| surface.now >= *due) else { return Ok(()) };
        match drag.row.drag.phase() {
            Phase::Waiting => {}
            Phase::Landing => return self.finish_row(surface, host),
            Phase::Dragging => {
                let Some(point) = drag.pointer else { return Ok(()) };
                return self.carry_row(point, Some(true), surface.now, surface, host);
            }
        }
        let has_scrolled = self.layout.row_drag.as_deref().is_some_and(|drag| self.has_scrolled(drag));
        let Some(drag) = self.layout.row_drag.as_mut() else { return Ok(()) };
        if has_scrolled || !drag.row.drag.finish_hold() {
            self.layout.row_drag = None;
            return Ok(());
        }
        if self.raise_row(due, surface, host)? {
            let captured = self.captured()?;
            self.show_rows(surface, host, captured)?;
        }
        Ok(())
    }

    fn follow_content(&mut self, surface: Surface, host: &mut (impl TextHost + AccessHost)) -> Result<()> {
        let Some(drag) = self.layout.row_drag.as_deref() else { return Ok(()) };
        if drag.row.drag.phase() != Phase::Dragging || !self.has_scrolled(drag) {
            return Ok(());
        }
        let point = drag.pointer.unwrap_or(drag.down);
        self.carry_row(point, None, surface.now, surface, host)
    }

    fn check_row(&mut self, surface: Surface, host: &mut (impl TextHost + AccessHost)) -> Result<()> {
        let Some(drag) = self.layout.row_drag.as_deref() else { return Ok(()) };
        let is_landing = drag.row.drag.phase() == Phase::Landing;
        let blocked = if !is_landing && let Some(row) = self.layout.live(drag.id) {
            access::waits(&self.session, self.layout.instance_of(row))?
                || !access::is_movable(&self.session, &self.layout, row)?
        } else {
            false
        };
        let is_current = if is_landing { self.place(drag).is_some() } else { self.is_current(drag) };
        match drag.row.drag.fate(blocked, is_current) {
            Fate::Continue => Ok(()),
            Fate::Revert => self.cancel_row(surface, host).map(|_| ()),
            Fate::End => {
                self.layout.row_drag = None;
                self.session.release_order();
                let captured = self.captured()?;
                self.show_rows(surface, host, captured)
            }
        }
    }

    pub(super) fn place_row(&mut self, now: f64) -> Result<()> {
        let Some(mut drag) = self.layout.row_drag.take() else { return Ok(()) };
        (drag.shown, drag.canvas) = (None, None);
        if drag.is_lifted()
            && let Some(place) = self.place(&drag)
        {
            drag.shown = Some(ShownDrag {
                list: place.list,
                row: place.row,
                container: place.container,
                slot: place.slot,
                at: if drag.hosted { self.target(&drag, &place)? } else { self.position(&drag, &place, now)? },
                gap: if drag.hosted { Point::default() } else { Slide::left(drag.gap.as_ref(), now) },
                corners: if drag.hosted { Point::default() } else { Slide::left(drag.corners.as_ref(), now) },
                has_plate: drag.has_plate(),
                moves: drag.moves(now),
                now,
            });
        }
        self.layout.row_drag = Some(drag);
        Ok(())
    }
}

#[test]
fn horizontal_rows_and_mirrored_empty_slots() {
    assert!(reorder::horizontal(Kind::HList));
    assert!(!reorder::horizontal(Kind::VStack));
    assert!(reorder::descends(Kind::Group));
    assert_eq!(empty_slot(18., true).x, 18.);
    let frame = Frame { x: 5., y: 3., width: 9., height: 15. };
    let slot = row_frame(frame, Some(55.));
    assert_eq!((slot.x, slot.width), (41., 9.));
    let union = joined(Some(slot), row_frame(frame, None)).unwrap();
    assert_eq!((union.x, union.width), (5., 45.));
}

#[test]
fn row_follow_progress_at_mac_frame_times() {
    let curve = slide_curve(0.2);
    for (time, share) in [(0., 0.), (0.025, 0.316), (0.05, 0.665), (0.07, 0.828), (0.1, 0.942), (0.15, 0.992), (0.2, 1.), (1., 1.)] {
        assert!((curve.progress(time) - share).abs() <= 0.001, "{time}");
    }
}

#[test]
fn the_lift_covers_both_slots_and_keeps_the_grab_offset() {
    let a = Frame { x: 10., y: 20., width: 30., height: 10. };
    let b = Frame { x: 25., y: 5., width: 40., height: 50. };
    let rect = joined(joined(None, a), b).unwrap();
    assert_eq!((rect.x, rect.y, rect.width, rect.height), (10., 5., 55., 50.));
    let grabbed = Slide::new(Point { x: 40., y: 120. }, Point { x: 15., y: 90. }, slide_curve(0.2), 0.).unwrap();
    assert_eq!((grabbed.from.x, grabbed.from.y), (25., 30.));
    let origin = Slide::new(Point { x: 100., y: 200. }, grabbed.from, slide_curve(0.2), 0.).unwrap();
    assert_eq!((origin.from.x, origin.from.y), (75., 170.));
}
