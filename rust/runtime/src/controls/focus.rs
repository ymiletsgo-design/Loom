use super::{Point, batch::{Scene, pressed}, hit::HitWalk, keyboard::reveal_delta, swift_max, swift_min};
use crate::{
    layout::tree::Kind,
    model::{Frame, SlotId, Value},
    session::{Instance, Session},
    values::{Error, Result},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FieldKind {
    Text,
    Input,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Responder<C, F> {
    Control(C),
    Field(F),
    View,
}

impl<C, F> Responder<C, F> {
    pub fn keeps_ring(&self) -> bool {
        !matches!(self, Self::Control(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Ignore,
    Clear,
    Focus(u32),
}

pub fn request(target: Option<u32>, passive: bool, disabled_input: bool) -> Request {
    match target {
        None => Request::Clear,
        Some(_) if passive || disabled_input => Request::Ignore,
        Some(id) => Request::Focus(id),
    }
}

impl FieldKind {
    pub fn responder<C, F>(
        self,
        control: impl FnOnce() -> Option<C>,
        field: impl FnOnce() -> Option<F>,
    ) -> Responder<C, F> {
        if self != Self::Other
            && let Some(c) = control()
        {
            return Responder::Control(c);
        }
        if self == Self::Text
            && let Some(f) = field()
        {
            return Responder::Field(f);
        }
        Responder::View
    }
    pub fn holds(self, id: u32, input: Option<u32>, view_responds: bool) -> bool {
        if self == Self::Other {
            view_responds
        } else {
            input == Some(id)
        }
    }
}

pub fn input(
    in_window: bool,
    responding: Option<u32>,
    focused: Option<(u32, FieldKind)>,
) -> Option<u32> {
    if in_window {
        responding
    } else {
        focused
            .filter(|(_, kind)| *kind != FieldKind::Other)
            .map(|(id, _)| id)
    }
}

pub fn published<'a>(field: Option<&'a str>, last: &str) -> Option<&'a str> {
    let id = field.unwrap_or_default();
    (id != last).then_some(id)
}

pub fn field_id<'a>(s: &'a Session<'_>, mut id: u32) -> Result<Option<&'a str>> {
    loop {
        let item = s
            .instances()
            .get(id as usize)
            .ok_or(Error::InvalidReference)?;
        let properties = item
            .properties
            .slice(s.properties())
            .ok_or(Error::InvalidReference)?;
        if let Some(p) = properties.iter().find(|p| p.key == 48)
            && let Value::String(text) = p.value
        {
            let name = s.values().string(text)?;
            if !name.is_empty() {
                return Ok(Some(name));
            }
        }
        let Some(parent) = item.parent.filter(|&p| p < id) else {
            return Ok(None);
        };
        id = parent;
    }
}

pub fn focused_slot(s: &Session<'_>) -> Result<Option<SlotId>> {
    for (index, slot) in s.document().slots.iter().enumerate() {
        if s.values().string(slot.name)? == "$focusedField" {
            return Ok(Some(SlotId(index as u32)));
        }
    }
    Ok(None)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ring {
    pub frame: Frame,
    pub radius: f64,
}

fn expanded(frame: Frame) -> Frame {
    Frame {
        x: frame.x - 3.,
        y: frame.y - 3.,
        width: frame.width + 6.,
        height: frame.height + 6.,
    }
}

fn intersection(a: Frame, b: Frame) -> Option<Frame> {
    let x = swift_max(a.x, b.x);
    let y = swift_max(a.y, b.y);
    let right = swift_min(a.x + a.width, b.x + b.width);
    let bottom = swift_min(a.y + a.height, b.y + b.height);
    (x < right && y < bottom).then_some(Frame {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

impl Scene<'_> {
    pub(crate) fn control_under(&self, point: Point) -> Option<u32> {
        pressed(&mut HitWalk::default(), self, point).map(|hit| hit.instance)
    }

    pub(crate) fn opens_field(&self, instances: &[Instance], id: u32) -> bool {
        let control = self.targets[id as usize].control;
        match Kind::from_code(instances[id as usize].kind) {
            Some(Kind::TextField | Kind::TokenField) => !control.disabled && !control.busy,
            Some(Kind::TimePicker) => !control.disabled,
            Some(Kind::KeyEntry | Kind::CodeField) => true,
            _ => false,
        }
    }

    pub(crate) fn field_near(&self, instances: &[Instance], point: Point) -> Option<u32> {
        let hit = HitWalk::default().first(&self.tree, self.root, point, |_| true)?.instance;
        let around = [Some(hit), self.tree.nodes[hit as usize].parent];
        around.into_iter().flatten().filter(|_| hit != self.root).find_map(|id| {
            self.input_within(instances, id, 2).filter(|&field| self.opens_field(instances, field))
        })
    }

    fn input_within(&self, instances: &[Instance], id: u32, depth: usize) -> Option<u32> {
        match Kind::from_code(instances[id as usize].kind) {
            Some(kind) if kind.is_input() && !matches!(kind, Kind::TimePicker | Kind::CodeField) => return Some(id),
            _ if depth == 0 => return None,
            _ => (),
        }
        let children = self.tree.nodes[id as usize].children.slice(self.tree.edges)?;
        children.iter().find_map(|edge| self.input_within(instances, edge.child, depth - 1))
    }

    pub fn focus_frame(&self, id: u32) -> Option<Frame> {
        self.placed_focus_frame(id, false)
    }

    pub(crate) fn placed_focus_frame(&self, id: u32, drawn: bool) -> Option<Frame> {
        let place = |pose: Option<u32>, frame| {
            pose.filter(|_| drawn).and_then(|i| self.tree.poses.get(i as usize))
                .map_or(frame, |pose| pose.bounds(frame))
        };
        let node = self.tree.nodes.get(id as usize)?;
        let mut frame = place(node.pose, node.frame);
        let mut parent = node.parent;
        let mut child = id;
        while let Some(id) = parent {
            if id >= child {
                return None;
            }
            let n = self.tree.nodes.get(id as usize)?;
            if let Some(edge) = n
                .pinned_children
                .slice(self.tree.edges)?
                .iter()
                .find(|e| e.child == child)
            {
                frame.y += edge.pinned_shift.unwrap_or_default();
            }
            if !n.transparent {
                let offset = n.scroll_offset.unwrap_or_default();
                frame.x += n.frame.x - offset.x;
                frame.y += n.frame.y - offset.y;
                frame = place(n.pose, frame);
            }
            child = id;
            parent = n.parent;
        }
        (child == self.root).then_some(frame)
    }

    pub fn ring(&self, id: u32, corner: f64, drawn: impl Fn(u32) -> Option<Frame>) -> Option<Ring> {
        let frame = drawn(id)?;
        let mut ring = expanded(frame);
        let radius = swift_max(4., swift_min(corner + 3., ring.height / 2.));
        let mut top = id;
        loop {
            let node = self.tree.nodes.get(top as usize)?;
            if node.hidden {
                return None;
            }
            if top == self.root {
                return Some(Ring {
                    frame: ring,
                    radius,
                });
            }
            top = node.parent.filter(|&p| p < top)?;
            if self.targets.get(top as usize)?.scroll.is_some() {
                let viewport = drawn(top)?;
                intersection(viewport, frame)?;
                ring = intersection(ring, expanded(viewport))?;
            }
        }
    }

    pub fn reveal_focus(&mut self, id: u32, mut scroll: impl FnMut(&mut Self, u32, f64)) {
        let mut child = id;
        while let Some(parent) = self
            .tree
            .nodes
            .get(child as usize)
            .and_then(|n| n.parent)
            .filter(|&p| p < child)
        {
            if let Some(target) = self.targets.get(parent as usize)
                && let Some(s) = target.scroll
                && let (Some(frame), Some(viewport)) =
                    (self.focus_frame(id), self.focus_frame(parent))
                && let Some(delta) = reveal_delta(
                    frame,
                    viewport,
                    s.horizontal,
                    target.insets[0],
                    target.insets[1],
                )
            {
                scroll(self, parent, delta);
            }
            child = parent;
        }
    }
}
