use super::{Measurements, PageHandle, bytes, find, frame, input::*, library, surface};
use loom_runtime::{
    layout::page::PageLayout,
    page::Surface,
    controls::{
        input_keys::{System, code},
        field_drag::FieldRoom,
        key_entry::Action,
        typing::{Press, Report, Rows, Segmented, Typed},
        Point,
        actions::Tap,
        batch::{Change, Input as Control, Pinch, TimedInput},
        keyboard::SHIFT,
        wheel::Phase,
    },
    display::Sign,
    model::Frame,
    session::Input,
};
use std::sync::OnceLock;

pub(super) fn scalar(value: Input<'_>) -> Option<f64> {
    let n = number(value)?;
    n.is_finite().then_some(n)
}

fn point(x: Input<'_>, y: Input<'_>) -> Option<Point> {
    Some(Point {
        x: scalar(x)?,
        y: scalar(y)?,
    })
}

fn optional_point(v: Input<'_>) -> Option<Option<Point>> {
    match v {
        Input::Null => Some(None),
        value => {
            let &[x, y] = list(value)? else {
                return None;
            };
            Some(Some(point(x, y)?))
        }
    }
}

#[derive(Clone, Copy)]
pub struct TypingHost {
    pub clusters: fn(&str) -> Vec<usize>,
    pub rows: fn(&PageLayout) -> Rows,
    pub spot: fn(&PageLayout, Point, bool) -> Option<usize>,
    pub room: fn(&PageLayout) -> Option<FieldRoom>,
}

static TYPING: OnceLock<TypingHost> = OnceLock::new();

pub fn set_typing_host(host: TypingHost) {
    let _ = TYPING.set(host);
}

fn scalar_ends(text: &str) -> Vec<usize> {
    text.char_indices().map(|(at, c)| at + c.len_utf8()).collect()
}

fn typed(v: Input<'_>) -> Option<Typed<'_>> {
    Some(match list(v)? {
        &[Input::Int(11), key, letter, flags] => Typed::Key {
            code: match key {
                Input::Text(name) => code(name).unwrap_or(u16::MAX),
                _ => integer(key)?,
            },
            letter: match letter {
                Input::Text(letter) => Some(letter),
                _ => None,
            },
            flags: integer(flags)?,
        },
        &[Input::Int(12), Input::Text(text)] => Typed::Text(text),
        &[Input::Int(13), Input::Text(text)] => Typed::Paste(text),
        &[Input::Int(14), Input::Text(text), start, end] => Typed::Marked {
            text,
            start: integer(start)?,
            end: integer(end)?,
        },
        &[Input::Int(kind @ (12 | 14)), Input::Text(text), from, to, ref selected @ ..] if kind == 14 || selected.is_empty() => {
            let marked = match *selected {
                [start, end] => Some([integer(start)?, integer(end)?]),
                _ => None,
            };
            Typed::Replace { range: [integer(from)?, integer(to)?], text, marked }
        }
        &[Input::Int(18), start, end] => Typed::Select([integer(start)?, integer(end)?]),
        &[Input::Int(15)] => Typed::Unmark,
        &[Input::Int(16), place] => Typed::Focus(integer(place), None),
        &[Input::Int(16), place, x, y, Input::Int(clicks), Input::Bool(extends)] => {
            Typed::Focus(integer(place), Some(Press { point: point(x, y)?, clicks, extends }))
        }
        &[Input::Int(21), x, y, Input::Bool(extends)] => Typed::Drag(Press { point: point(x, y)?, clicks: 1, extends }),
        _ => return None,
    })
}

fn field(live: &mut super::LivePage, question: &[Input<'_>]) -> Option<Vec<u8>> {
    let identity = live.page.focused_identity()?;
    let mut w = frame::Writer(b"LPU1".to_vec());
    let offset = match question {
        &[start, _] => Some(integer(start)?),
        _ => None,
    };
    if let Some((caret, Frame { x, y, width, height })) = live.page.code_caret(offset) {
        if question.is_empty() {
            w.put(&identity.0.to_le_bytes())?;
        }
        w.floats(&[x, y, width, height])?;
        w.count(caret)?;
        return (question.len() != 3).then_some(w.0);
    }
    if let Some(Frame { x, y, width, height }) = live.page.entry_frame() {
        if question.is_empty() {
            w.put(&identity.0.to_le_bytes())?;
        }
        w.floats(&[x, y, width, height])?;
        return Some(w.0);
    }
    let host = TYPING.get()?;
    let rows = (host.rows)(live.page.snapshot().ok()?.layout);
    let frame = |units, upstream| {
        let Frame { x, y, width, height } = rows.frame(units, upstream);
        [x, y, width, height]
    };
    match question {
        [] => {
            if live.page.types_time() {
                w.put(&identity.0.to_le_bytes())?;
                return Some(w.0);
            }
            let edit = live.page.field_edit()?;
            let marked = edit.marked().map_or([u32::MAX; 2], |marked| [marked.start as u32, marked.end as u32]);
            w.put(&identity.0.to_le_bytes())?;
            w.count(edit.text().len())?;
            w.put(edit.text().as_bytes())?;
            for number in [edit.anchor() as u32, edit.caret() as u32, marked[0], marked[1], edit.undo_depth() as u32] {
                w.u32(number)?;
            }
            w.floats(&frame(edit.selection(), edit.upstream))?;
        }
        &[start, end] => w.floats(&frame(integer(start)?..integer(end)?, false))?,
        &[x, y, Input::Null] => w.count((host.spot)(live.page.snapshot().ok()?.layout, point(x, y)?, false)?)?,
        _ => return None,
    }
    Some(w.0)
}

fn type_into(live: &mut super::LivePage, input: Typed<'_>, surface: Surface) -> Option<Vec<u8>> {
    let system = if cfg!(windows) { System::Windows } else { System::Linux };
    let press = match input {
        Typed::Focus(_, press) => press,
        _ => None,
    };
    let host = TYPING.get();
    let rules = Segmented(host.map_or(scalar_ends, |host| host.clusters));
    let rows = host
        .filter(|_| matches!(input, Typed::Key { .. }))
        .zip(live.page.snapshot().ok())
        .map(|(host, snap)| (host.rows)(snap.layout))
        .unwrap_or_default();
    let focused = live.page.focused_identity();
    let snap = live.page.snapshot().ok()?;
    let (prior, room) = (snap.revision, press.and(host).and_then(|host| (host.room)(snap.layout)));
    let outcome = live
        .page
        .type_into(input, &rules, &rows, system, surface, &mut live.metrics)
        .ok()?;
    if live.metrics.missing {
        return None;
    }
    if let Some(Press { point, clicks, extends }) = press.filter(|_| outcome.handled && live.page.entry_frame().is_none() && live.page.code_caret(None).is_none()) {
        let single = clicks <= 1;
        live.page.press_field(room, focused, clicks != 2, surface.now);
        if let Some(offset) = host.and_then(|host| (host.spot)(live.page.snapshot().ok()?.layout, point, !single)) {
            let input = if extends && single { Typed::Reach(offset) } else { Typed::Caret { offset, clicks } };
            live.page
                .type_into(input, &rules, &rows, system, surface, &mut live.metrics)
                .ok()?;
        }
    }
    live.surface = surface;
    let mut w = frame::Writer(b"LPU1".to_vec());
    let mut flags = outcome.handled as u8;
    flags |= if outcome.copied.is_some() { 2 } else { 0 };
    flags |= if outcome.stored.is_some() { 4 } else { 0 };
    flags |= if outcome.left { 8 } else { 0 };
    flags |= if outcome.returned { 16 } else { 0 };
    flags |= if !outcome.reports.is_empty() { 32 } else { 0 };
    flags |= if outcome.refused { 64 } else { 0 };
    w.byte(flags)?;
    if let Some(copied) = &outcome.copied {
        w.count(copied.len())?;
        w.put(copied.as_bytes())?;
    }
    if let Some((slot, typed)) = &outcome.stored {
        w.count(*slot as usize)?;
        w.count(typed.len())?;
        w.put(typed.as_bytes())?;
    }
    if !outcome.reports.is_empty() {
        w.count(outcome.reports.len())?;
        for (place, report) in outcome.reports {
            w.count(place)?;
            w.byte(match &report {
                Report::Submit(_) => 1,
                Report::Entry(Action::Focus(_)) => 2,
                Report::Code(..) => 3,
                _ => 0,
            })?;
            match report {
                Report::Time(time) => time.with_record(|value| library::input(&mut w, value))?,
                Report::Submit(text) => library::input(&mut w, Input::Text(&text))?,
                Report::Code(code, kind) => library::input(&mut w, Input::Record(&[("code", Input::Text(&code)), ("kind", Input::Text(kind))]))?,
                Report::Entry(action) => action.with_record(|value| library::input(&mut w, value)).unwrap_or_else(|| w.byte(0))?,
            }
        }
    }
    w.count(0)?;
    if prior != live.page.snapshot().ok()?.revision {
        live.page.ensure_display().ok()?;
        w.put(&frame::encode(live.page.snapshot().ok()?)?)?;
    }
    Some(w.0)
}

pub(super) fn select_to(live: &mut super::LivePage, point: Point, surface: Surface) -> Option<()> {
    let host = TYPING.get()?;
    let offset = live.page.drag_field(point, surface.now, host.room, host.spot)?;
    type_into(live, Typed::Reach(offset), surface).map(|_| ())
}

fn follow_press(live: &mut super::LivePage, event: &Control<'_>, surface: Surface) {
    match *event {
        Control::MovePress { point, .. } => {
            select_to(live, point, surface);
        }
        Control::Release { .. } | Control::CancelPress => {
            if let Some(typing) = live.page.typing() {
                typing.drag.release();
            }
        }
        _ => {}
    }
}

pub(super) fn slide(scroll: Input<'_>, distance: Input<'_>) -> Option<Option<(u32, f64)>> {
    Some(match scroll {
        Input::Null => None,
        _ => Some((integer(scroll)?, scalar(distance)?)),
    })
}

pub(super) fn control(v: Input<'_>) -> Option<Control<'_>> {
    Some(match list(v)? {
        &[Input::Int(0), x, y, clicks] => Control::ClickPress {
            point: point(x, y)?,
            clicks: integer(clicks)?,
        },
        &[Input::Int(1), x, y, local, Input::Bool(cancelled)] => Control::Release {
            point: point(x, y)?,
            window_local: optional_point(local)?,
            cancelled,
        },
        &[Input::Int(2), x, y, leave, Input::Bool(content_changed)] => Control::Hover {
            point: point(x, y)?,
            leave_local: optional_point(leave)?,
            content_changed,
        },
        &[Input::Int(2)] => Control::LeaveLook,
        &[Input::Int(2), Input::Null] => Control::HoverAction { point: None, slide: None },
        &[Input::Int(2), x, y, scroll, distance] => Control::HoverAction { point: Some(point(x, y)?), slide: slide(scroll, distance)? },
        &[
            Input::Int(3),
            x,
            y,
            dx,
            dy,
            phase,
            momentum,
            Input::Bool(precise),
            mods,
            Input::Bool(inverted),
        ] => Control::Wheel {
            point: point(x, y)?,
            dx: scalar(dx)?,
            dy: scalar(dy)?,
            phase: Phase::from_flags(integer(phase)?),
            momentum: Phase::from_flags(integer(momentum)?),
            precise,
            modifiers: integer(mods)?,
            inverted,
        },
        &[Input::Int(4), Input::Text(key)] | &[Input::Int(4), Input::Text(key), Input::Bool(_)] if key.len() <= 128 => Control::Key(key),
        &[Input::Int(5), Input::Bool(forward)] => Control::Traverse { forward },
        &[Input::Int(19)] => Control::RevealFocus,
        &[Input::Int(6), x, y, threshold] => Control::MovePress {
            point: point(x, y)?,
            threshold: scalar(threshold)?.max(0.),
        },
        &[Input::Int(7)] => Control::CancelPress,
        &[Input::Int(9), Input::Bool(rolls)] => Control::RollsWheel(rolls),
        &[Input::Int(10)] => Control::WheelFrame,
        &[Input::Int(14)] => Control::DropSwipe,
        &[Input::Int(13), Input::Bool(late), Input::Bool(trailing), Input::Bool(leading)] => Control::SwipeRules { late, refused: [trailing, leading] },
        &[Input::Int(11)] => Control::Leave,
        &[Input::Int(12), x, y] => Control::CheckHold {
            point: point(x, y)?,
            window_hit: true,
            shown: true,
        },
        &[Input::Int(15), x, y] => Control::ContextMenu {
            point: point(x, y)?,
            segments: None,
        },
        &[Input::Int(16), x, y, Input::Bool(rotate), phase, amount] => Control::Pinch {
            kind: if rotate { Pinch::Rotate } else { Pinch::Magnify },
            point: point(x, y)?,
            phase: Phase::from_flags(integer(phase)?),
            amount: scalar(amount)?,
        },
        &[Input::Int(17), x, y] => Control::DragBegin { point: point(x, y)? },
        &[Input::Int(18), x, y, threshold, modifiers] => Control::DragMove {
            point: point(x, y)?,
            threshold: scalar(threshold)?,
            modifiers: integer(modifiers)?,
        },
        &[Input::Int(21), x, y, threshold, modifiers] => Control::DragEnd {
            point: point(x, y)?,
            threshold: scalar(threshold)?,
            modifiers: integer(modifiers)?,
        },
        &[Input::Int(8), x, y, clicks] => Control::DoubleTap {
            point: point(x, y)?,
            clicks: integer(clicks)?,
        },
        _ => return None,
    })
}

fn sign(v: Input<'_>) -> Option<(&str, Sign)> {
    Some(match list(v)? {
        &[Input::Int(0), Input::Text(name), start] => (name, Sign::Pulse { start: scalar(start)? }),
        &[Input::Int(1), Input::Text(name), Input::Bool(whole)] => (name, Sign::Shake { whole }),
        &[Input::Int(2), Input::Text(name), start] => (name, Sign::Light { start: scalar(start)? }),
        &[Input::Int(3), Input::Text(name)] => (name, Sign::Dark),
        _ => return None,
    })
}

pub(crate) fn point_out(id: u64, data: Option<&[u8]>) -> super::LoomBridgeAnswer {
    let asked = (|| {
        let handle = find::<PageHandle>(id)?;
        let mut guard = handle.try_lock().ok()?;
        let live = guard.as_mut()?;
        packet(data?, |root| {
            let rows = list(root)?;
            if rows.is_empty() || rows.len() > 32 {
                return None;
            }
            let signs = rows.iter().map(|&row| sign(row)).collect::<Option<Vec<_>>>()?;
            signs.into_iter().try_for_each(|(name, sign)| live.page.point_out(name, sign)).ok()
        })
    })();
    super::LoomBridgeAnswer::empty(if asked.is_some() { crate::DONE } else { crate::REFUSED })
}

pub(crate) fn dispatch(id: u64, data: Option<&[u8]>) -> super::LoomBridgeAnswer {
    bytes(|| {
        let handle = find::<PageHandle>(id)?;
        let mut guard = handle.try_lock().ok()?;
        packet(data?, |root| {
            let [settings, measurements, context, inputs, replies @ ..] = list(root)? else {
                return None;
            };
            let &[wx, wy, mods] = list(*context)? else {
                return None;
            };
            let window = point(wx, wy)?;
            let modifiers = integer(mods)?;
            let surface = surface(*settings)?;
            let rows = list(*inputs)?;
            if rows.is_empty() || rows.len() > 32 {
                return None;
            }
            if let Some([Input::Int(17), question @ ..]) = list(rows[0]) {
                return field(guard.as_mut()?, question);
            }
            if let Some(input) = typed(rows[0]) {
                if rows.len() != 1 {
                    return None;
                }
                let updates = Measurements::new(*measurements)?;
                let live = guard.as_mut()?;
                let reset = surface.resources != live.surface.resources;
                let total = live.metrics.size_with(&updates, reset)?;
                live.library.replace(library::Replies::read(replies)?)?;
                live.metrics.install(updates, reset, total);
                let answer = type_into(live, input, surface);
                if answer.is_none() {
                    *guard = None;
                }
                return answer;
            }
            let mut pointed = None;
            let mut events = Vec::with_capacity(rows.len() + 2);
            for &row in rows {
                if let Some(&[Input::Int(20), x, y, Input::Bool(buttons)]) = list(row) {
                    pointed = point(x, y).map(|at| (at, buttons));
                    continue;
                }
                if let Some(&[Input::Int(19), way]) = list(row) {
                    if rows.len() != 1 {
                        return None;
                    }
                    let page = &mut guard.as_mut()?.page;
                    let id = super::row_ways::rows(page, &[way])?.pop()??;
                    let at = super::queries::instance(page, id.0 as i64)?;
                    for (instance, distance) in page.tab_reveal(at).ok()? {
                        events.push(TimedInput { time: surface.now, event: Control::ScrollBy { instance, distance } });
                    }
                    continue;
                }
                let event = control(row)?;
                if matches!(event, Control::ClickPress { .. } | Control::Key(_)) && modifiers & SHIFT != 0 {
                    events.push(TimedInput { time: surface.now, event: Control::HoldShift });
                }
                if let Some(&[Input::Int(4), _, Input::Bool(true)]) = list(row) {
                    events.push(TimedInput { time: surface.now, event: Control::RepeatsKey });
                }
                events.push(TimedInput { time: surface.now, event });
            }
            let updates = Measurements::new(*measurements)?;
            let live = guard.as_mut()?;
            let prior = live.page.snapshot().ok()?.revision;
            let reset = surface.resources != live.surface.resources;
            let total = live.metrics.size_with(&updates, reset)?;
            live.library.replace(library::Replies::read(replies)?)?;
            live.metrics.install(updates, reset, total);
            events.iter().for_each(|input| follow_press(live, &input.event, surface));
            let result =
                live.page
                    .step_inputs(&[], &events, surface, &mut live.metrics, |_, local, _| {
                        Tap {
                            local: local.unwrap_or_default(),
                            window,
                            modifiers,
                        }
                    });
            let Ok((snap, changes)) = result else {
                *guard = None;
                return None;
            };
            if live.metrics.missing {
                *guard = None;
                return None;
            }
            live.surface = surface;
            let consumed = changes.contains(&Change::Consumed);
            let changed = prior != snap.revision || !snap.session.effects().is_empty();
            if changed {
                super::selection::check(&mut live.selection, &snap, &live.metrics);
            }
            if live.metrics.hosted.is_some() {
                let by_key = events.iter().any(|input| matches!(input.event, Control::Key(_)));
                live.key_calls = changes.iter().filter(|_| by_key).filter_map(|change| super::swipes::key_call(snap.session, change)).collect();
                live.token_calls.extend(changes.iter().filter_map(|change| super::swipes::token_call(snap.session, change)));
                live.swipe_calls.extend(changes.iter().filter_map(|change| super::swipes::call(snap.session, change)));
            }
            let mut looks = changes
                .iter()
                .filter_map(|change| match *change {
                    Change::Focus(i) => Some((0, i)),
                    Change::PressLook(i) => Some((1, i)),
                    Change::HoverColor(i) => Some((2, i)),
                    Change::HoverContent(i) => Some((3, i)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            if let Some((at, buttons)) = pointed {
                looks.push((4, live.page.cursor_kind_at(at, buttons).ok()?));
            }
            let mut w = frame::Writer(b"LPU1".to_vec());
            w.byte(consumed as u8)?;
            w.count(looks.len())?;
            for (tag, instance) in looks {
                w.byte(tag)?;
                w.u32(instance.unwrap_or(u32::MAX))?;
            }
            live.select_text(&events, modifiers, &mut w)?;
            if changed && live.metrics.hosted.is_some() {
                w.byte(1)?;
            } else if changed {
                live.page.ensure_display().ok()?;
                w.put(&frame::encode(live.page.snapshot().ok()?)?)?;
            }
            Some(w.0)
        })
    })
}

pub(crate) fn accessibility_action(
    id: u64,
    revision: u64,
    row: u32,
    action: u32,
    data: Option<&[u8]>,
) -> super::LoomBridgeAnswer {
    use loom_runtime::page::AccessAction;
    bytes(|| {
        let (action, tap) = packet(data?, |root| match (action, list(root)?) {
            (0..=2, &[x, y, wx, wy]) => {
                let action = match action {
                    0 => AccessAction::Press,
                    1 => AccessAction::Increment,
                    _ => AccessAction::Decrement,
                };
                let tap = Tap {
                    local: point(x, y)?,
                    window: point(wx, wy)?,
                    modifiers: 0,
                };
                Some((action, tap))
            }
            (3..=7, &[index]) => {
                let action = match (action, integer(index)?) {
                    (3, index) => AccessAction::Named(index),
                    (4, place) => AccessAction::Swipe(place),
                    (5, 0) => AccessAction::MoveBack,
                    (5, 1) => AccessAction::MoveForward,
                    (6, index) => AccessAction::Link(index),
                    (7, index) => AccessAction::Segment(index),
                    _ => return None,
                };
                Some((action, Tap::default()))
            }
            (8, &[percent]) => Some((AccessAction::ScrollTo(scalar(percent)?), Tap::default())),
            (9, &[field, up]) => {
                let is_up = match integer(up)? {
                    0 => false,
                    1 => true,
                    _ => return None,
                };
                Some((AccessAction::StepField(integer(field)?, is_up), Tap::default()))
            }
            (10, &[field, value]) => Some((AccessAction::SetField(integer(field)?, scalar(value)?), Tap::default())),
            (11, &[index]) => Some((AccessAction::Token(integer(index)?), Tap::default())),
            (12, &[]) => Some((AccessAction::Reveal(None), Tap::default())),
            (12, &[index]) => Some((AccessAction::Reveal(Some(integer(index)?)), Tap::default())),
            (13, &[index]) => Some((AccessAction::Chart(integer(index)?), Tap::default())),
            _ => None,
        })?;
        let handle = find::<PageHandle>(id)?;
        let mut guard = handle.try_lock().ok()?;
        let live = guard.as_mut()?;
        match live
            .page
            .accessibility_action(revision, row, action, tap, &mut live.metrics)
        {
            Ok(true) if !live.metrics.missing => {
                if live.page.take_unhandled_link().is_some() {
                    return None;
                }
                live.page.ensure_display().ok()?;
                let snap = live.page.snapshot().ok()?;
                super::selection::check(&mut live.selection, &snap, &live.metrics);
                frame::encode(snap)
            }
            Ok(false) => None,
            _ => {
                *guard = None;
                None
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_runtime::model::Frame;
    use crate::page::{Output, accessibility, motion_tests::{test_document, test_page}, perform};
    use loom_runtime::access::Role;

    fn written(values: &[Input<'_>]) -> Vec<u8> {
        let mut bytes = vec![6];
        bytes.extend((values.len() as u32).to_le_bytes());
        for value in values {
            match *value {
                Input::Null => bytes.push(0),
                Input::Bool(yes) => bytes.push(1 + u8::from(yes)),
                Input::Int(n) => bytes.extend([&[3][..], &n.to_le_bytes()].concat()),
                Input::Double(n) => bytes.extend([&[4][..], &n.to_le_bytes()].concat()),
                Input::Text(text) => bytes.extend([&[5][..], &(text.len() as u32).to_le_bytes(), text.as_bytes()].concat()),
                Input::List(values) => bytes.extend(written(values)),
                Input::Record(_) | Input::Rows(_) => unreachable!(),
            }
        }
        bytes
    }

    #[test]
    fn wheel_packets_move_and_close_a_revealed_row_as_recorded_in_swift() {
        use Input::{Bool, Double, Int, List, Null, Text};
        let recording = include_str!("../../../runtime/tests/fixtures/row-wheels.txt").replace("\r\n", "\n");
        let (hex, rest) = recording.split_once('\n').unwrap();
        let document: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let (titles, cases) = rest.split_once("\ncase ").unwrap();
        let packet = |now, metrics: &[Input<'_>], context: &[Input<'_>], controls: &[Input<'_>]| {
            let surface = [Int(400), Int(120), Double(now), Int(1), Int(1), Int(0), Null, Int(0)];
            [b"LPI1", &written(&[List(&surface), List(metrics), List(context), List(controls)])[..]].concat()
        };
        for case in cases.split("\ncase ") {
            let (name, steps) = case.split_once('\n').unwrap();
            let page = crate::page::open(Some(&document), 2, Some(&packet(0., &[], &[], &[])));
            assert_eq!(page.state, crate::DONE, "{name}");
            let id = page.id;
            let handle = find::<PageHandle>(id).unwrap();
            let row = handle.lock().unwrap().as_ref().unwrap().page.named_instance("row").unwrap();
            let sizes: Vec<_> = titles.split(';').map(|title| {
                let mut fields = title.rsplitn(3, ' ');
                let height = fields.next().unwrap().parse().unwrap();
                let width = fields.next().unwrap().parse().unwrap();
                let text = match fields.next().unwrap() { "" => " ", title => title };
                [Int(0), Int(row.into()), Text(text), Int(1), Int(400), Double(width), Double(height), Bool(true)]
            }).collect();
            let metrics: Vec<_> = sizes.iter().map(|size| List(size)).collect();
            let (mut now, mut phase, mut x, mut y) = (0., 1, 0., 0.);
            for step in steps.lines() {
                let [action, log, place] = step.split(" | ").collect::<Vec<_>>()[..] else { panic!("{step}") };
                let mut words = action.split_whitespace();
                let kind = words.next().unwrap();
                let mut number = || words.next().unwrap().parse::<f64>().unwrap();
                now += if kind == "wait" { number() } else { 0.016 };
                if kind != "wait" {
                    if kind != "lift" {
                        (x, y) = (number(), number());
                    }
                    let (x, y) = (Double(x), Double(y));
                    let wheel = |dx, dy, flags, precise| {
                        [Int(3), x, y, Double(dx), Double(dy), Int(flags), Int(0), Bool(precise), Int(0), Bool(true)]
                    };
                    let send = |events: &[Input<'_>]| {
                        let data = packet(now, &metrics, &[x, y, Int(0)], events);
                        let answer = dispatch(id, Some(&data));
                        assert_eq!(answer.state, crate::DONE, "{name}: {step}");
                        let bytes = find::<Vec<u8>>(answer.id).unwrap();
                        let reply = bytes.strip_prefix(b"LPU1").unwrap();
                        let changes = u32::from_le_bytes(reply[1..5].try_into().unwrap());
                        assert!(reply[0] <= 1 && reply[5..].len() / 5 >= changes as usize, "{name}: {step}");
                        assert!(crate::free(answer.id));
                    };
                    match kind {
                        "wheel" => send(&[List(&wheel(number(), number(), std::mem::replace(&mut phase, 4), true))]),
                        "lift" => {
                            phase = 1;
                            send(&[List(&wheel(0., 0., 8, true))]);
                        }
                        "notch" => send(&[List(&wheel(number() / 40., number() / 40., 0, false))]),
                        "click" => send(&[List(&[Int(0), x, y, Int(1)]), List(&[Int(1), x, y, Null, Bool(false)])]),
                        _ => panic!("{step}"),
                    }
                }
                if place == "-" { continue; }
                let frame = crate::page::step(id, Some(&packet(now, &[], &[], &[])), Output::Advance);
                assert_eq!(frame.state, crate::DONE, "{name}: {step}");
                let guard = handle.lock().unwrap();
                let page = &guard.as_ref().unwrap().page;
                let session = page.snapshot().unwrap().session;
                let actual = session.values().text(session.state()[0]).unwrap();
                assert_eq!(actual, log, "{name}: {step}");
                let offset = match page.swiped_rows().as_slice() {
                    [] => 0.,
                    [swipe] => {
                        let scale = swipe.motion.parameters().display_scale;
                        swipe.direction * (swipe.motion.body().value * scale).round() / scale
                    }
                    _ => panic!("{name}: {step}"),
                };
                assert_eq!(offset, place.parse::<f64>().unwrap(), "{name}: {step}");
            }
            assert!(crate::free(id));
        }
    }

    #[test]
    fn focus_input_can_carry_a_click_point() {
        for clicks in [1, 2] {
            for extends in [false, true] {
                let point = [Input::Int(16), Input::Int(2), Input::Double(12.), Input::Double(8.)];
                let input = [&point[..], &[Input::Int(clicks), Input::Bool(extends)]].concat();
                let press = Press { point: Point { x: 12., y: 8. }, clicks, extends };
                assert!(matches!(typed(Input::List(&input)), Some(Typed::Focus(Some(2), Some(found))) if found == press));
            }
        }
    }

    fn open(source: &str) -> u64 {
        let id = test_page(source);
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        let mut surface = live.surface;
        surface.viewport = loom_runtime::layout::box_model::Size { width: 200., height: 100. };
        surface.accessibility = true;
        surface.reduces_motion = true;
        perform(live, surface, &[], &[], Output::Advance).unwrap();
        id
    }

    fn act(id: u64, action: u32, values: &[f64]) -> bool {
        let mut packet = b"LPI1\x06".to_vec();
        packet.extend((values.len() as u32).to_le_bytes());
        for value in values {
            packet.push(4);
            packet.extend(value.to_le_bytes());
        }
        send(id, action, &packet)
    }

    fn act_on(id: u64, action: u32, field: i64, value: Input<'_>) -> bool {
        let mut packet = b"LPI1\x06\x02\0\0\0\x03".to_vec();
        packet.extend(field.to_le_bytes());
        match value {
            Input::Int(n) => {
                packet.push(3);
                packet.extend(n.to_le_bytes());
            }
            Input::Double(n) => {
                packet.push(4);
                packet.extend(n.to_le_bytes());
            }
            _ => unreachable!(),
        }
        send(id, action, &packet)
    }

    fn act_on_one(id: u64, index: i64) -> bool {
        send(id, 11, &one(index))
    }

    fn one(index: i64) -> Vec<u8> {
        [&b"LPI1\x06\x01\0\0\0\x03"[..], &index.to_le_bytes()].concat()
    }

    fn send(id: u64, action: u32, packet: &[u8]) -> bool {
        send_to(id, 0, action, packet)
    }

    fn send_to(id: u64, row: u32, action: u32, packet: &[u8]) -> bool {
        let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let answer = accessibility_action(id, revision, row, action, Some(packet));
        if answer.state == crate::REFUSED {
            return false;
        }
        assert_eq!(answer.state, crate::DONE);
        assert!(find::<Vec<u8>>(answer.id).unwrap().starts_with(b"LPF1"));
        crate::free(answer.id)
    }

    #[test]
    fn scroll_bar_packets_report_page_size_and_accept_a_percentage() {
        let id = open("ScrollView(.horizontal) { Rect().frame(width: 600, height: 50) }.frame(width: 200, height: 100)");
        let check = |percent| {
            let answer = accessibility(id);
            let bytes = find::<Vec<u8>>(answer.id).unwrap();
            assert!(bytes.starts_with(b"LPX1"));
            assert_eq!(bytes[36], 16);
            let mut end = 44f64.to_le_bytes().to_vec();
            end.push(1);
            assert!(bytes.ends_with(&end), "{:?}", &bytes[bytes.len() - end.len()..]);
            assert!(crate::free(answer.id));
            crate::with_page_snapshot(id, |s| {
                assert_eq!(s.access.len(), 1);
                let position = s.access[0].scroll_bar(s.layout).unwrap();
                assert_eq!((position.viewport, position.furthest), (200., 400.));
                assert_eq!(s.access[0].number, Some(percent));
            }).unwrap();
        };
        check(0.);
        assert!(act(id, 1, &[0.; 4]));
        check(44.);
        assert!(act(id, 2, &[0.; 4]));
        check(0.);
        assert!(act(id, 8, &[25.5]));
        check(26.);
        for bad in [&[][..], &[1., 2.], &[f64::NAN], &[f64::INFINITY]] {
            assert!(!act(id, 8, bad));
        }
        check(26.);
        assert!(crate::free(id));
    }

    fn hosted(source: &str) -> u64 {
        let hex: String = test_document(source).iter().map(|b| format!("{b:02x}")).collect();
        crate::page::host::tests::hosted(&hex, 1)
    }

    fn told(id: u64, reads_sensitive: bool) -> Option<Vec<Vec<String>>> {
        let area = Frame { x: 0., y: 0., width: 200., height: 100. };
        let answer = crate::page::told(id, reads_sensitive, area);
        if answer.state != crate::DONE {
            return None;
        }
        let bytes = find::<Vec<u8>>(answer.id).unwrap();
        crate::free(answer.id);
        packet(&bytes, |root| {
            let field = |value: &Input<'_>| match value {
                Input::Double(n) => format!("{}", (n * 100.).round() / 100.),
                other => format!("{other:?}"),
            };
            list(root)?.iter().map(|&row| Some(list(row)?.iter().map(field).collect())).collect()
        })
    }

    #[test]
    fn told_rows_keep_the_destination_of_a_single_link() {
        let id = hosted(r#"VStack {
            Text("Plain")
            Text("[Terms](https://example.com/terms)").markdown()
        }"#);
        let rows = told(id, false).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].len(), 16);
        assert_eq!(rows[1].len(), 17);
        assert_eq!(rows[1][16], format!("{:?}", Input::Text("https://example.com/terms")));
        assert!(crate::free(id));
    }

    #[test]
    fn told_rows_hold_the_drawn_frames_and_follow_what_the_reader_does() {
        let frame = |row: &[String]| row[7..11].join(" ");
        let id = open("ZStack { Toggle(true).onChange { }.padding(5).rotation(30) }.rotation(30)");
        assert_eq!(frame(&told(id, false).unwrap()[0]), "78.61 24.95 42.78 50.11");
        assert!(crate::free(id));

        let titles = "VStack { Segments(titles: [\"Alpha One\", \"Beta Two\", \"Gamma Three\", \"Delta Four\"], selected: 0).frame(width: 140, height: 34) }";
        let id = hosted(titles);
        let before = told(id, false).unwrap();
        let identity = crate::with_page_snapshot(id, |s| s.session.instances().last().unwrap().identity.0).unwrap();
        assert_eq!(before.len(), 4, "{before:?}");
        assert_eq!(crate::page::follow_told(id, identity, Some(3), None), Some(true));
        assert_ne!(frame(&told(id, false).unwrap()[3]), frame(&before[3]));
        assert_eq!(crate::page::follow_told(id, identity, Some(4), None), Some(false));
        assert_eq!(crate::page::follow_told(id, identity, None, Some(0)), Some(false));
        assert_eq!(crate::page::follow_told(id, u64::MAX, Some(3), None), Some(false));
        assert!(crate::free(id));
        assert_eq!(told(id, false), None);
    }

    #[test]
    fn only_a_trusted_page_can_report_the_whole_partly_visible_frame() {
        for modifier in [".accessibilityUnclippedFrame()", ".accessibility(unclippedFrame: true)"] {
            let document = test_document(&format!(r#"ZStack(alignment: .topLeading) {{
                Rect().frame(width: 120, height: 40).offset(y: 80).accessibility("Half"){modifier}
            }}"#));
            let heights = [0, 2].map(|trust| {
                let id = crate::page::open(Some(&document), trust, Some(&crate::page::motion_tests::packet(None, None))).id;
                let rows = told(id, false).unwrap();
                assert!(crate::free(id));
                rows[0][10].clone()
            });
            assert_eq!(heights, ["20", "40"], "{modifier}");
        }
    }

    #[test]
    fn hosted_access_preserves_media_order_clipping_and_busy_ancestors() {
        let id = hosted(r#"ZStack(alignment: .topLeading) {
            Text("Start").frame(height: 20)
            VStack { Media("screen:child").frame(width: 120, height: 40) }.frame(width: 120, height: 40).offset(y: 80).busy(true)
            Media("screen:hidden").accessibility(role: "none")
            Media("screen:secret").accessibility(role: "sensitive")
            Media("picture").accessibility("Caption")
        }"#);
        let rows = told(id, false).unwrap();
        assert!(crate::free(id));
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0][12], format!("{:?}", Input::Text("Start")));
        assert_eq!(rows[1].len(), 6);
        assert_eq!(rows[1][0], format!("{:?}", Input::Text("screen:child")));
        assert_eq!(rows[1][1], format!("{:?}", Input::Bool(true)));
        assert_eq!(rows[1][2..], ["0", "80", "120", "20"]);
        assert_eq!(rows[2][12], format!("{:?}", Input::Text("Caption")));
    }

    #[test]
    fn a_reader_press_of_a_page_without_trust_does_not_join_its_views() {
        let document = test_document("VStack { VStack { Rect().accessibility(\"Night\") Toggle(true) }.onAccessibilityPress { } }");
        let rows = [0, 2].map(|trust| {
            let id = crate::page::open(Some(&document), trust, Some(&crate::page::motion_tests::packet(None, None))).id;
            let rows = told(id, false).unwrap().len();
            assert!(crate::free(id));
            rows
        });
        assert_eq!(rows, [2, 1]);
    }

    #[test]
    fn a_page_with_parts_that_only_swift_tells_is_left_to_it() {
        let shown = [("Toggle(true).accessibility(role: \"sensitive\")", 0, 1), ("Toggle(true)", 1, 1), ("Toggle(true).accessibility(role: \"none\")", 0, 0)];
        for (source, plain, sensitive) in shown {
            let id = open(source);
            assert_eq!([false, true].map(|reads| told(id, reads).unwrap().len()), [plain, sensitive], "{source}");
            assert!(crate::free(id));
        }
        for source in ["state name = \"\"\nTextField(\"Name\", text: $name)", "ScrollView { Rect().frame(width: 200, height: 1000) }.fillWidth().fillHeight()"] {
            let id = hosted(source);
            assert_eq!(told(id, false), None, "{source}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn hosted_switch_inputs_match_the_swift_recordings() {
        use Input::{Bool, Double, Int, List, Null};

        let document = include_str!("../../../runtime/tests/fixtures/switches.txt").trim();
        let recording = include_str!("../../../runtime/tests/fixtures/switches-swift.txt");
        let surface = [300, 320, 0, 1, 1, 4, 1, 1].map(Int);
        let mut count = 0;
        for case in recording.strip_prefix("# ").unwrap().split("\n# ") {
            let (name, steps) = case.split_once('\n').unwrap();
            let id = crate::page::host::tests::hosted(document, 0);
            for line in steps.lines() {
                let (step, expected) = line.split_once(" |").unwrap();
                let (kind, point) = step.split_once(' ').unwrap();
                let (x, y) = point.split_once(' ').unwrap();
                let (x, y) = (Double(x.parse().unwrap()), Double(y.parse().unwrap()));
                let event: &[Input<'_>] = match kind {
                    "down" => &[Int(0), x, y, Int(1)],
                    "drag" => &[Int(6), x, y, Double(3.)],
                    "up" => &[Int(1), x, y, Null, Bool(false)],
                    _ => panic!("{name}: {step}"),
                };
                let mut packet = b"LPI1".to_vec();
                packet.extend(written(&[List(&surface), List(&[]), List(&[x, y, Int(0)]), List(&[List(event)])]));
                let answer = dispatch(id, Some(&packet));
                assert_eq!(answer.state, crate::DONE, "{name}: {step}");
                assert!(crate::free(answer.id));

                let log = crate::with_page_snapshot(id, |s| {
                    let at = (0..s.session.instances().len())
                        .find(|&i| s.layout.element(i).is_some_and(|e| s.layout.id(s.session, e) == "log"))
                        .unwrap();
                    s.layout.content(s.session, at as u32).unwrap().0
                })
                .unwrap();
                assert_eq!(log, expected, "{name}: {step}");
                count += 1;
            }
            assert!(crate::free(id));
        }
        assert_eq!(count, 59);
    }

    #[test]
    fn tapping_a_switch_in_a_tappable_row_keeps_the_chosen_side() {
        use Input::{Bool, Int, Null};
        use loom_runtime::display::Step;
        let id = open(
            r#"
            state taps = 0
            ZStack { Toggle(false).frame(width: 44, height: 24) }.onTap { taps = taps + 1 }
        "#,
        );
        let knob = || {
            crate::with_page_snapshot(id, |s| {
                let drawing = s.display.drawing().unwrap();
                drawing
                    .commands
                    .iter()
                    .find_map(|cmd| match cmd.step {
                        Step::Shadow { shell, .. } => Some(shell.frame.x),
                        _ => None,
                    })
                    .unwrap()
            })
            .unwrap()
        };
        let start = knob();
        for n in 1..=2 {
            for event in [
                &[Int(0), Int(100), Int(50), Int(1)][..],
                &[Int(1), Int(100), Int(50), Null, Bool(false)],
            ] {
                let surface = [200, 100, 0, 1, 1, 4, 1, 1].map(Int);
                let mut packet = b"LPI1".to_vec();
                packet.extend(written(&[
                    Input::List(&surface),
                    Input::List(&[]),
                    Input::List(&[Int(100), Int(50), Int(0)]),
                    Input::List(&[Input::List(event)]),
                ]));
                let answer = dispatch(id, Some(&packet));
                assert_eq!(answer.state, crate::DONE);
                assert!(crate::free(answer.id));
            }
            crate::with_page_snapshot(id, |s| {
                assert_eq!(
                    s.session.values().text(s.session.state()[0]).unwrap(),
                    n.to_string()
                );
            })
            .unwrap();
            assert_eq!(knob() - start, if n == 1 { 14. } else { 0. });
        }
        assert!(crate::free(id));
    }

    #[test]
    fn a_press_with_shift_on_the_track_of_a_scroll_bar_jumps() {
        let press = |modifiers: u32| {
            let id = open("ScrollView { Rect().frame(width: 200, height: 1000) }.fillWidth().fillHeight()");
            let mut packet = b"LPI1\x06\x04\0\0\0".to_vec();
            let list = |values: &[i64]| {
                let mut bytes = vec![6];
                bytes.extend((values.len() as u32).to_le_bytes());
                bytes.extend(values.iter().flat_map(|value| [&[3][..], &value.to_le_bytes()].concat()));
                bytes
            };
            packet.extend(list(&[200, 100, 0, 1, 1, 0, 1, 1]));
            packet.extend(list(&[]));
            packet.extend(list(&[195, 50, modifiers.into()]));
            packet.extend(b"\x06\x01\0\0\0");
            packet.extend(list(&[0, 195, 50, 1]));
            let answer = dispatch(id, Some(&packet));
            assert_eq!(answer.state, crate::DONE);
            assert!(crate::free(answer.id));
            let offset = crate::with_page_snapshot(id, |s| s.layout.layout.offset(s.layout.root()).y).unwrap();
            assert!(crate::free(id));
            offset
        };
        assert_eq!(press(0), 76.);
        assert_eq!(press(SHIFT), 450.);
    }

    #[test]
    fn a_press_a_drag_and_shift_select_the_text_of_a_field() {
        use loom_runtime::controls::field_geometry::Placement;
        const AREA: Frame = Frame { x: 10., y: 10., width: 100., height: 28. };
        set_typing_host(TypingHost {
            clusters: scalar_ends,
            rows: |_| Rows::default(),
            spot: |_, point, _| Some((point.x / 10.) as usize),
            room: |layout| {
                let view = layout.focused_field()?.1.hold.view.unwrap_or_default();
                let placement = Placement { area: AREA, clip: AREA, left: 10., top: 16., hang: 0., text_width: 158., overflow: 0. };
                Some(FieldRoom { view, asked: Some(view), placement })
            },
        });
        let id = open("state name = \"0123456789 12345678901234567890\"\nTextField(\"Name\", text: $name).frame(width: 100)");
        let settings = |now| {
            let [width, height, one, zero] = [200, 100, 1, 0].map(Input::Int);
            [width, height, Input::Double(now), one, one, zero, one, one]
        };
        let selection = || {
            crate::with_page_snapshot(id, |s| {
                let edit = &s.layout.focused_field().unwrap().1.edit;
                (edit.anchor(), edit.caret())
            })
            .unwrap()
        };
        let send = |now, event: &[Input<'_>]| {
            let packet = [Input::List(&settings(now)), Input::List(&[]), Input::List(&[Input::Int(0); 3]), Input::List(&[Input::List(event)])];
            let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
            assert_eq!(answer.state, crate::DONE);
            assert!(crate::free(answer.id));
            selection()
        };
        let wait = |now| {
            let packet = [Input::List(&settings(now)), Input::List(&[]), Input::List(&[]), Input::List(&[])];
            let answer = crate::page::step(id, Some(&[b"LPI1", &written(&packet)[..]].concat()), Output::Advance);
            assert_eq!(answer.state, crate::DONE);
            selection()
        };
        let due = || find::<PageHandle>(id).unwrap().lock().unwrap().as_ref().unwrap().page.motion_schedule().1;
        let press = |x, clicks, shift| [Input::Int(16), Input::Int(0), Input::Double(x), Input::Double(20.), Input::Int(clicks), Input::Bool(shift)];
        let pull = |x| [Input::Int(6), Input::Double(x), Input::Double(20.), Input::Double(3.)];
        let release = [Input::Int(1), Input::Double(0.), Input::Double(0.), Input::Null, Input::Bool(false)];

        assert_eq!(send(1., &press(50., 1, false)), (5, 5));
        assert_eq!(send(1.1, &pull(80.)), (5, 8));
        assert!(due() > 1.15 + 1e-9);
        assert_eq!(send(1.2, &pull(130.)), (5, 13));
        assert!((due() - 1.25).abs() < 1e-9);
        assert_eq!(wait(1.24), (5, 13));
        assert_eq!(wait(1.25), (5, 13));
        assert_eq!(wait(1.3), (5, 13));
        assert_eq!(send(1.31, &release), (5, 13));
        assert_eq!(send(1.32, &pull(20.)), (5, 13));
        assert_eq!(send(2., &press(30., 1, true)), (5, 3));
        assert_eq!(send(2.1, &pull(90.)), (5, 9));
        assert_eq!(send(2.2, &release), (5, 9));
        assert_eq!(send(3., &press(30., 2, false)), (0, 10));
        assert_eq!(send(3.1, &pull(90.)), (0, 10));
        assert_eq!(send(3.2, &release), (0, 10));
        assert_eq!(send(4., &press(30., 3, false)), (0, 31));
        assert_eq!(send(4.1, &pull(50.)), (0, 31));
        assert_eq!(send(4.2, &release), (0, 31));
        assert_eq!(send(5., &press(30., 4, true)), (0, 31));
        assert!(crate::free(id));
    }

    #[test]
    fn keyboard_taps_report_the_center_of_the_focused_view() {
        let id = open(
            r#"
            state point = []
            ZStack { Rect().frame(width: 80, height: 30).offset(x: 12, y: -7).onTap { point = [x, y, rootX, rootY, modifiers] } }
        "#,
        );
        for event in [
            [Input::Int(5), Input::Bool(true)],
            [Input::Int(4), Input::Text("space")],
        ] {
            let surface = [200, 100, 0, 1, 1, 4, 1, 1].map(Input::Int);
            let mut packet = b"LPI1\x06\x04\0\0\0".to_vec();
            packet.extend(written(&surface));
            packet.extend(written(&[]));
            packet.extend(written(&[
                Input::Int(9),
                Input::Int(6),
                Input::Int(SHIFT.into()),
            ]));
            packet.extend(b"\x06\x01\0\0\0");
            packet.extend(written(&event));
            let answer = dispatch(id, Some(&packet));
            assert_eq!(answer.state, crate::DONE);
            assert!(crate::free(answer.id));
        }
        crate::with_page_snapshot(id, |s| {
            assert_eq!(
                s.session.values().text(s.session.state()[0]).unwrap(),
                "[40, 15, 112, 43, []]"
            );
        })
        .unwrap();
        assert!(crate::free(id));
    }

    fn count(data: &mut &[u8]) -> usize {
        u32::from_le_bytes(*data.split_off(..4).unwrap().first_chunk().unwrap()) as usize
    }

    fn text(data: &mut &[u8]) -> String {
        let length = count(data);
        String::from_utf8(data.split_off(..length).unwrap().to_vec()).unwrap()
    }

    fn value(data: &mut &[u8]) -> String {
        match data.split_off_first().unwrap() {
            0 => "none".to_owned(),
            kind @ (1 | 2) => (*kind == 2).to_string(),
            3 => i64::from_le_bytes(*data.split_off(..8).unwrap().first_chunk().unwrap()).to_string(),
            4 => f64::from_le_bytes(*data.split_off(..8).unwrap().first_chunk().unwrap()).to_string(),
            5 => text(data),
            7 => (0..count(data)).map(|_| [text(data), value(data)].join("=")).collect::<Vec<_>>().join(" "),
            other => panic!("{other}"),
        }
    }

    fn asked(id: u64, event: &[Input<'_>]) -> Vec<u8> {
        let surface = [200, 100, 0, 1, 1, 0, 1, 1].map(Input::Int);
        let packet = [Input::List(&surface), Input::List(&[]), Input::List(&[Input::Int(0); 3]), Input::List(&[Input::List(event)])];
        let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
        assert_eq!(answer.state, crate::DONE, "{event:?}");
        let data = find::<Vec<u8>>(answer.id).unwrap().to_vec();
        assert!(crate::free(answer.id));
        data
    }

    fn told_things(data: &[u8]) -> String {
        let (flags, mut rest) = (data[4], &data[5..]);
        let mut told = Vec::new();
        if flags & 2 != 0 {
            told.push(format!("copied {}", text(&mut rest)));
        }
        if flags & 32 != 0 {
            for _ in 0..count(&mut rest) {
                let (place, kind) = (count(&mut rest), *rest.split_off_first().unwrap());
                told.push(format!("{place} {kind} {}", value(&mut rest)));
            }
        }
        told.join(", ")
    }

    #[test]
    fn a_time_picker_keeps_its_first_digit_when_a_view_comes_above_it() {
        let source = |handler| {
            format!(
                "state time = [\"hours\": 1, \"minutes\": 5]
                VStack(spacing: 0, alignment: .leading) {{
                    if time.hours > 1 {{ TimePicker(time: [\"hours\": 1, \"minutes\": 2]).frame(height: 30) }}
                    TimePicker(time: time).frame(height: 30){handler}
                }}"
            )
        };
        let surface = [200, 100, 0, 1, 1, 0, 1, 1].map(Input::Int);
        for id in [open(&source(".onChange { time = newValue }")), hosted(&source(".onChange { }"))] {
            let send = |event: &[Input<'_>]| {
                let packet = [Input::List(&surface), Input::List(&[]), Input::List(&[Input::Int(0); 3]), Input::List(&[Input::List(event)])];
                let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
                assert_eq!(answer.state, crate::DONE);
                let data = find::<Vec<u8>>(answer.id).unwrap().to_vec();
                assert!(crate::free(answer.id));
                data
            };
            let typed = |text| told_things(&send(&[Input::Int(12), Input::Text(text)]));
            send(&[Input::Int(16), Input::Int(0)]);
            assert_eq!(typed("2"), "0 0 hours=2 minutes=5 seconds=none");
            let mut packet = frame::Writer(b"LPI1\x06\x04\0\0\0".to_vec());
            let time = Input::Record(&[("hours", Input::Int(2)), ("minutes", Input::Int(5))]);
            let set = [Input::List(&[Input::Int(0), Input::Int(0), time])];
            for part in [Input::List(&surface), Input::List(&[]), Input::List(&set), Input::List(&[])] {
                library::input(&mut packet, part).unwrap();
            }
            assert_eq!(crate::page::step(id, Some(&packet.0), Output::Advance).state, crate::DONE);
            assert_eq!(typed("3"), "1 0 hours=23 minutes=5 seconds=none");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_key_entry_reports_its_text_separately_from_its_spoken_description() {
        let id = hosted(r#"VStack {
            KeyEntry(text: "Ann", selection: [0, 0]).accessibility("Name", value: "typed")
            KeyEntry(text: "Bob", selection: [0, 0]).accessibility("Name", value: "", help: "Type it")
            KeyEntry(text: "hidden", selection: [0, 0]).secure().accessibility("Code", value: "private")
            KeyEntry(text: "hidden", selection: [0, 0]).accessibility(role: "sensitive")
        }"#);
        let rows = told(id, false).unwrap();
        assert!(crate::free(id));
        assert_eq!(rows.len(), 3);
        for (row, (text, help)) in rows.iter().zip([("Ann", "typed"), ("Bob", "Type it"), ("", "")]) {
            assert_eq!(row[2], format!("{:?}", Input::Int(10)));
            assert_eq!(row[13], format!("{:?}", Input::Text(text)));
            assert_eq!(row[14], format!("{:?}", Input::Text(help)));
        }
    }

    #[test]
    fn a_key_entry_tells_its_document_what_was_done() {
        let id = open(
            "state on = true
            VStack(spacing: 0, alignment: .leading) {
                TextField(\"Name\").frame(width: 100, height: 20)
                KeyEntry(text: \"12.5\", selection: [1, 3]).frame(width: 100, height: 20).onChange { }
                KeyEntry(text: \"\", selection: [0, 0]).disabled(on).frame(width: 100, height: 20).onChange { }
            }",
        );
        let ask = |event: &[Input<'_>]| asked(id, event);
        let send = |event: &[Input<'_>]| told_things(&ask(event));
        let key = |code, letter, flags: u32| send(&[Input::Int(11), Input::Int(code), letter, Input::Int(flags.into())]);
        let press = |y, clicks| send(&[Input::Int(16), Input::Null, Input::Double(30.), Input::Double(y), Input::Int(clicks), Input::Bool(false)]);
        let drag = |x, shift| send(&[Input::Int(21), Input::Double(x), Input::Double(55.), Input::Bool(shift)]);
        let command = |name, shift| format!("0 0 kind=command name={name} shift={shift}");
        let focus = |place, on| format!("{place} 2 kind=focus focused={on}");
        let point = |kind, x, clicks, shift, was| format!("0 0 kind={kind} x={x} y=15 clicks={clicks} shift={shift} wasFocused={was}");

        assert_eq!(press(55., 1), [focus(0, true), point("click", 30, 1, false, false)].join(", "));
        assert_eq!(ask(&[Input::Int(17)])[12..], [0f64, 40., 100., 20.].map(f64::to_le_bytes).concat());
        assert_eq!(press(55., 2), point("click", 30, 2, false, true));
        assert_eq!(drag(80., true), point("drag", 80, 2, true, true));
        for (code, name) in [(51, "deleteBackward"), (117, "deleteForward"), (123, "left"), (124, "right"), (126, "home"), (125, "end"), (115, "home"), (119, "end")] {
            assert_eq!(key(code, Input::Null, 0), command(name, false));
        }
        for (code, name, shift) in [(51, "deleteToStart", false), (117, "deleteToEnd", false), (123, "home", true), (124, "end", true)] {
            assert_eq!(key(code, Input::Null, (1 << 20) | SHIFT), command(name, shift));
        }
        assert_eq!(key(0, Input::Text("a"), 1 << 20), command("selectAll", false));
        assert_eq!(key(8, Input::Text("c"), 1 << 20), "copied 2.");
        assert_eq!(key(7, Input::Text("x"), 1 << 20), format!("copied 2., {}", command("cut", false)));
        assert_eq!(key(6, Input::Text("z"), 1 << 20), "");
        assert_eq!(send(&[Input::Int(12), Input::Text("7")]), "0 0 kind=insert text=7");
        assert_eq!(send(&[Input::Int(12), Input::Text("")]), "");
        assert_eq!(send(&[Input::Int(13), Input::Text("40 000")]), "0 0 kind=paste text=40 000");
        assert_eq!(key(36, Input::Null, 0), "0 1 12.5");
        ask(&[Input::Int(5), Input::Bool(true)]);
        assert_eq!(send(&[Input::Int(15)]), focus(0, false));
        assert_eq!(send(&[Input::Int(12), Input::Text("7")]), "");
        assert_eq!(press(55., 1), [focus(0, true), point("click", 30, 1, false, false)].join(", "));
        assert_eq!(key(53, Input::Null, 0), focus(0, false));
        assert_eq!(press(65., 1), focus(1, true));
        assert_eq!(send(&[Input::Int(12), Input::Text("7")]), "");
        assert_eq!(press(25., 1), focus(1, false));
        assert!(crate::free(id));
    }

    #[test]
    fn host_focus_reveals_the_addressed_control_inside_the_insets() {
        use Input::{Int, List, Null};
        let id = open(r#"ScrollView { VStack(spacing: 0) {
            Rect().frame(height: 120)
            Rect().frame(height: 20).focusable()
            Rect().frame(height: 180)
        } }.contentInsets(bottom: 10).fillWidth().fillHeight()"#);
        let way = crate::with_page_snapshot(id, |s| {
            let items = s.session.instances();
            let mut step = Some(3);
            let mut path = Vec::new();
            while let Some(i) = step {
                let item = &items[i as usize];
                path.push([Int(item.node.0 as i64), Int(0), Null]);
                step = item.parent;
            }
            path.into_iter().rev().flatten().collect::<Vec<_>>()
        }).unwrap();
        let send = |path: &[Input<'_>]| {
            let surface = [200, 100, 0, 1, 1, 4, 1, 1].map(Int);
            let mut packet = b"LPI1".to_vec();
            packet.extend(written(&[List(&surface), List(&[]), List(&[Int(0); 3]), List(&[List(&[Int(19), List(path)])])]));
            let answer = dispatch(id, Some(&packet));
            assert_eq!(answer.state, crate::DONE);
            assert!(crate::free(answer.id));
            crate::with_page_snapshot(id, |s| s.layout.layout.offset(s.layout.root()).y).unwrap()
        };
        assert_eq!(send(&way), 58.);
        assert_eq!(send(&way), 58.);
        assert!(crate::free(id));
    }

    #[test]
    fn a_code_field_tells_its_document_every_digit() {
        let id = open(
            "state code = \"12\"
            state locked = false
            VStack(spacing: 0, alignment: .leading) {
                CodeField(count: 3, code: $code).disabled(locked).frame(width: 200, height: 40).onChange { if newValue.kind == \"paste\" { locked = true } }.onTap { }
            }",
        );
        let send = |event: &[Input<'_>]| {
            let data = asked(id, event);
            format!("{}{}", told_things(&data), if data[4] & 64 != 0 { " refused" } else { "" })
        };
        let key = |code, flags: u32| send(&[Input::Int(11), Input::Int(code), Input::Null, Input::Int(flags.into())]);
        let typed = |text| send(&[Input::Int(12), Input::Text(text)]);
        let press = |cell: i64| send(&[Input::Int(16), Input::Null, Input::Int(52 + 48 * cell), Input::Int(50), Input::Int(1), Input::Bool(false)]);
        let is_typing = || find::<PageHandle>(id).unwrap().lock().unwrap().as_mut().unwrap().page.focused_identity().is_some();
        let caret = || {
            is_typing().then(|| {
                let data = asked(id, &[Input::Int(17)]);
                assert_eq!(data.len(), 48);
                ((f64::from_le_bytes(*data[12..].first_chunk().unwrap()) - 32.) / 48., data[44])
            })
        };
        let told = |kind, code| format!("0 3 code={code} kind={kind}");

        assert_eq!((typed("1"), press(1), caret()), (String::new(), String::new(), Some((1., 1))));
        assert_eq!((key(51, 0), caret()), (told("delete", "1"), Some((0., 0))));
        assert_eq!((key(124, 0), key(124, 0), caret()), (String::new(), String::new(), Some((2., 1))));
        assert_eq!((typed("9"), caret()), (told("type", "19"), Some((1., 1))));
        assert_eq!((key(36, 0), typed("x"), caret()), (String::new(), " refused".to_owned(), Some((1., 1))));
        assert_eq!((typed("5"), caret()), (told("type", "159"), Some((2., 2))));
        assert_eq!((typed("4"), caret()), ([told("type", "154"), "0 1 154".to_owned()].join(", "), Some((2., 2))));
        assert_eq!((key(48, SHIFT), key(48, 0), caret()), (String::new(), String::new(), Some((2., 2))));
        assert_eq!((key(48, 0), caret()), ("0 1 154".to_owned(), Some((0., 0))));
        assert_eq!((key(0, 1 << 20), key(126, 0)), (String::new(), " refused".to_owned()));
        assert_eq!(send(&[Input::Int(13), Input::Text("1234")]), "");
        assert_eq!(send(&[Input::Int(13), Input::Text("code 7 0 8")]), [told("paste", "708"), "0 1 708".to_owned()].join(", "));
        assert_eq!((typed("1"), key(51, 0), key(126, 0), press(0), caret()), (String::new(), String::new(), String::new(), String::new(), Some((0., 0))));
        assert_eq!((asked(id, &[Input::Int(11), Input::Int(48), Input::Null, Input::Int(0)])[4], key(53, 0), caret()), (0, String::new(), None));
        assert!(crate::free(id));
    }

    #[test]
    fn a_key_scrolls_the_page_with_its_shift_and_its_repeats() {
        let id = open("ScrollView { Rect().frame(width: 200, height: 1000) }.fillWidth().fillHeight()");
        let press = |key: &[Input<'_>], modifiers: u32, reduces: i64| {
            let surface = [200, 100, 0, 1, 1, reduces, 1, 1].map(Input::Int);
            let mut packet = b"LPI1\x06\x04\0\0\0".to_vec();
            packet.extend(written(&surface));
            packet.extend(written(&[]));
            packet.extend(written(&[Input::Int(0), Input::Int(0), Input::Int(modifiers.into())]));
            packet.extend(b"\x06\x01\0\0\0");
            packet.extend(written(&[&[Input::Int(4)], key].concat()));
            let answer = dispatch(id, Some(&packet));
            assert_eq!(answer.state, crate::DONE);
            let is_used = find::<Vec<u8>>(answer.id).unwrap()[4] == 1;
            assert!(crate::free(answer.id));
            (is_used, crate::with_page_snapshot(id, |s| s.layout.layout.offset(s.layout.root()).y).unwrap())
        };
        let space = Input::Text("space");
        let (held, reduces) = (Input::Bool(true), 4);
        assert_eq!(press(&[space, held], 0, 0), (true, 76.));
        assert_eq!(press(&[space, held], 0, 0), (true, 152.));
        assert_eq!(press(&[space, held], SHIFT, 0), (true, 76.));
        assert_eq!(press(&[space], 0, 0), (true, 76.));
        assert_eq!(press(&[space, Input::Bool(false)], 0, reduces), (true, 228.));
        assert_eq!(press(&[Input::Text("left")], 0, 0), (false, 228.));
        assert!(crate::free(id));
    }

    #[test]
    fn a_hosted_page_tells_its_app_what_a_key_does_to_the_focused_control() {
        use Input::{Bool, Int, List, Text};
        let read = |source: &str, tabs: usize, events: &[&[Input<'_>]]| {
            let id = hosted(source);
            for event in std::iter::repeat_n(&[Int(5), Bool(true)][..], tabs).chain(events.iter().copied()) {
                let packet = [&b"LPI1"[..], &written(&[
                    List(&[200, 100, 0, 1, 1, 4, 1, 1].map(Int)),
                    List(&[]),
                    List(&[Int(10), Int(10), Int(0)]),
                    List(&[List(event)]),
                ])].concat();
                let answer = dispatch(id, Some(&packet));
                assert_eq!(answer.state, crate::DONE);
                assert!(crate::free(answer.id));
            }
            let ask = || crate::page::queries::query(id, &[Text("keys")]).unwrap();
            let told = ask();
            assert_eq!(ask(), [0; 4]);
            let view = crate::with_page_snapshot(id, |s| {
                let view = &s.session.instances()[2];
                written(&[Int(view.identity.0 as i64), Int(view.node.0.into())])
            });
            assert!(crate::free(id));
            (told[..4] != [0; 4]).then(|| {
                assert_eq!(told[..9], [1, 0, 0, 0, 6, 3, 0, 0, 0]);
                assert_eq!(told[9..27], view.unwrap()[5..]);
                told[27..].to_vec()
            })
        };
        let value = |value: Input<'_>| Some(written(&[value])[5..].to_vec());
        let source = |view: &str| format!("state at = 1\nstate level = 0.5\nVStack {{ Rect().frame(width: 20, height: 20).onTap {{ at = 9 }} {view} }}");
        let key = |view: &str, name| read(&source(view), 2, &[&[Int(4), Text(name), Bool(false)]]);
        let steps = r#"StepSlider(value: at, steps: ["a", "b", "c", "d"]).onChange { at = newValue }.frame(width: 90, height: 30)"#;
        let titles = r#"Segments(titles: ["a", "b", "c"], selected: at).onChange { at = newValue }.frame(width: 90, height: 30)"#;
        let tap = "Rect().frame(width: 20, height: 20).onTap { at = 2 }";
        let slider = "Slider(value: $level).frame(width: 90, height: 20)";
        for (view, name, expected) in [
            (tap, "space", value(Input::Null)),
            (tap, "enter", value(Input::Null)),
            (tap, "right", None),
            (tap, "escape", None),
            (slider, "right", value(Bool(true))),
            (slider, "left", value(Bool(false))),
            (steps, "right", value(Bool(true))),
            (steps, "left", value(Bool(false))),
            (titles, "right", value(Int(2))),
            (titles, "left", value(Int(0))),
            (titles, "space", None),
        ] {
            assert_eq!(key(view, name), expected, "{name} {view}");
        }
        assert_eq!(key(&format!("{titles}.busy(true)"), "right"), None);
        assert_eq!(read(&source(tap), 0, &[&[Int(4), Text("space"), Bool(false)]]), None);
        assert_eq!(read(&source(tap), 2, &[&[Int(0), Int(10), Int(30), Int(1)], &[Int(1), Int(10), Int(30), Input::Null, Bool(false)]]), None);
    }

    #[test]
    fn a_typed_key_is_known_by_its_name() {
        use loom_runtime::controls::input_keys::code;
        let read = |name, letter: Input<'_>, flags| {
            match typed(Input::List(&[Input::Int(11), name, letter, Input::Int(flags)])) {
                Some(Typed::Key { code, letter, flags }) => (code, letter.map(str::to_owned), flags),
                _ => panic!("{name:?}"),
            }
        };
        for (name, flags) in [("left", 0), ("enter", 1 << 17), ("a", 1 << 18), ("z", 1 << 20), ("backspace", 1 << 19)] {
            let letter = if name.len() == 1 { Input::Text(name) } else { Input::Null };
            let numbered = read(Input::Int(code(name).unwrap().into()), letter, flags);
            assert_eq!(read(Input::Text(name), letter, flags), numbered);
            assert_eq!(numbered.2 as i64, flags);
        }
        assert_eq!(read(Input::Text("f13"), Input::Null, 0), (u16::MAX, None, 0));
        assert!(typed(Input::List(&[Input::Int(11), Input::Text("left"), Input::Int(0)])).is_none());
    }

    #[test]
    fn a_pointer_press_releases_keyboard_focus_unless_the_view_declines_it() {
        use Input::{Bool, Int, Null, Text};
        for (modifier, expected) in [("", "B"), (".takesFocus(false)", "BA")] {
            let id = open(&format!(
                r#"
                state taps = ""
                HStack(spacing: 0) {{
                    Rect().frame(width: 100, height: 100).onTap {{ taps = taps + "A" }}
                    Rect().frame(width: 100, height: 100).onTap {{ taps = taps + "B" }}{modifier}
                }}
            "#
            ));
            let send = |event: &[Input<'_>]| {
                let surface = [200, 100, 0, 1, 1, 4, 1, 1].map(Int);
                let mut packet = b"LPI1".to_vec();
                packet.extend(written(&[
                    Input::List(&surface),
                    Input::List(&[]),
                    Input::List(&[Int(150), Int(50), Int(0)]),
                    Input::List(&[Input::List(event)]),
                ]));
                let answer = dispatch(id, Some(&packet));
                assert_eq!(answer.state, crate::DONE);
                assert!(crate::free(answer.id));
            };
            send(&[Int(5), Bool(true)]);
            send(&[Int(0), Int(150), Int(50), Int(1)]);
            send(&[Int(1), Int(150), Int(50), Null, Bool(false)]);
            send(&[Int(4), Text("space")]);
            crate::with_page_snapshot(id, |s| {
                assert_eq!(
                    s.session.values().text(s.session.state()[0]).unwrap(),
                    expected
                );
            })
            .unwrap();
            assert!(crate::free(id));
        }
    }

    #[test]
    fn only_scrollable_views_without_an_explicit_role_add_a_bar() {
        let id = open(r#"
            state page = 0
            VStack {
                ScrollView { Rect().frame(height: 40) }.frame(height: 100)
                ScrollView { Rect().frame(height: 600) }.frame(height: 100).accessibility(role: "group")
                ScrollView { Rect().frame(height: 600) }.frame(height: 100).accessibility(role: "none")
                Pager(selection: $page) { Rect(); Rect() }.frame(width: 200, height: 100)
            }
        "#);
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.access.len(), 1);
            assert_eq!(s.access[0].role, Role::Group);
        }).unwrap();
        assert!(!act(id, 8, &[50.]));
        assert!(crate::free(id));

        let id = open(r#"
            ScrollView { Rect().frame(width: 100, height: 600).accessibility(role: "image") }
                .frame(width: 200, height: 100).accessibility("List", help: "Read").disabled(true)
        "#);
        crate::with_page_snapshot(id, |s| {
            let bar = &s.access[0];
            assert_eq!((bar.role, bar.label.as_str(), bar.help.as_str()), (Role::ScrollBar, "List", "Read"));
            assert!(!bar.enabled);
            assert_eq!(s.access[1].role, Role::Image);
        }).unwrap();
        assert!(!act(id, 1, &[0.; 4]));
        assert!(!act(id, 8, &[50.]));
        assert!(crate::free(id));
    }

    #[test]
    fn a_row_or_a_part_of_it_scrolls_into_sight() {
        for (index, y) in [(None, Some(60.)), (Some(1), Some(60.)), (Some(2), None), (Some(-1), None)] {
            let id = open("state code = \"\"\nScrollView { VStack(spacing: 0) { Rect().frame(width: 100, height: 500); CodeField(count: 2, code: $code).frame(width: 100, height: 40) } }.frame(width: 100, height: 100)");
            let stands_at = || {
                let handle = find::<PageHandle>(id).unwrap();
                let mut guard = handle.lock().unwrap();
                let page = &mut guard.as_mut().unwrap().page;
                let view = page.snapshot().unwrap();
                let instance = view.access[1].instance;
                let identity = view.session.instances()[instance as usize].identity;
                let window = Frame { x: 0., y: 0., width: 1000., height: 1000. };
                let frame = page.spoken_frame(instance, identity, (u32::MAX, 0.), window, false).unwrap();
                frame.map(|frame| frame.y)
            };
            assert_eq!(stands_at(), None);
            let packet = index.map_or(b"LPI1\x06\0\0\0\0".to_vec(), one);
            assert_eq!(send_to(id, 1, 12, &packet), y.is_some());
            assert_eq!(stands_at(), y);
            assert!(!act(id, 12, &[1., 2.]));
            assert!(crate::free(id));
        }
    }

    #[test]
    fn the_steps_of_a_legend_come_before_its_named_actions() {
        let id = open("state shown = [\"a\", \"b\"]\nChartLegend(series: [[\"id\": \"a\", \"name\": \"Ann\"], [\"id\": \"b\", \"name\": \"Bob\"]], visible: $shown).accessibilityAction(\"Reset\") { shown = [\"a\", \"b\"] }");
        let shown = || crate::with_page_snapshot(id, |s| s.access[0].value.clone().unwrap()).unwrap();
        let answer = accessibility(id);
        let bytes = find::<Vec<u8>>(answer.id).unwrap();
        let mut list = 3u32.to_le_bytes().to_vec();
        for (action, index, name) in [(13, 0u32, "Ann"), (13, 1, "Bob"), (3, 0, "Reset")] {
            list.push(action);
            list.extend(index.to_le_bytes());
            list.extend((name.len() as u32).to_le_bytes());
            list.extend(name.as_bytes());
        }
        assert!(bytes.windows(list.len()).any(|part| part == list));
        assert!(crate::free(answer.id));
        assert!(send(id, 13, &one(1)));
        assert_eq!(shown(), "Ann");
        for bad in [0, 2, -1] {
            assert!(!send(id, 13, &one(bad)));
        }
        assert!(!act(id, 13, &[]));
        assert!(send(id, 3, &one(0)));
        assert_eq!(shown(), "Ann, Bob");
        assert!(crate::free(id));
    }

    #[test]
    fn the_cells_of_a_code_field_follow_its_segments() {
        let id = open("state code = \"5\"\nCodeField(count: 2, code: $code)");
        let answer = accessibility(id);
        let bytes = find::<Vec<u8>>(answer.id).unwrap();
        assert_eq!(bytes[36], Role::CodeField as u8);
        let mut end = [0u32, 0, 1 << 9 | 1 << 12, 2].map(u32::to_le_bytes).concat();
        for (name, digit, x) in [("Digit 1 of 2", "5", 56f64), ("Digit 2 of 2", "", 104.)] {
            for text in [name, digit] {
                end.extend((text.len() as u32).to_le_bytes());
                end.extend(text.as_bytes());
            }
            end.push(0);
            end.extend([x, 30., 40., 40.].map(f64::to_le_bytes).concat());
        }
        assert!(bytes.ends_with(&end), "{:?}", &bytes[36..]);
        assert!(crate::free(answer.id));
        assert!(!act(id, 0, &[0.; 4]));
        assert!(crate::free(id));
    }

    #[test]
    fn a_host_reads_what_its_page_says_by_itself() {
        let id = open("Rect().busy(true)");
        let told = |frame, time| {
            let answer = crate::page::speech(id, frame, time, false);
            let bytes = find::<Vec<u8>>(answer.id).unwrap().to_vec();
            assert!(crate::free(answer.id));
            bytes
        };
        let packet = |lines: &[(u32, &str)], next: Option<f64>| {
            let mut bytes = [b"LPA1".as_slice(), &(lines.len() as u32).to_le_bytes()].concat();
            for (part, text) in lines {
                bytes.extend(part.to_le_bytes());
                bytes.extend((text.len() as u32).to_le_bytes());
                bytes.extend(text.as_bytes());
            }
            bytes.push(u8::from(next.is_some()));
            bytes.extend(next.map_or(Vec::new(), |next| next.to_le_bytes().to_vec()));
            bytes
        };
        assert_eq!(told(1, 1.), packet(&[], Some(1.25)));
        assert_eq!(told(2, 1.25), packet(&[(u32::MAX, "Loading")], None));
        assert_eq!(crate::page::announce(id, "Отправлено"), Some(()));
        assert_eq!(told(3, 2.), packet(&[(u32::MAX, "Loading"), (u32::MAX - 1, "Отправлено")], Some(4.)));
        assert_eq!(told(4, 4.), packet(&[(u32::MAX, "Loading")], None));
        assert!(crate::free(id));
        assert_eq!(crate::page::announce(id, "Late"), None);
    }

    #[test]
    fn the_tokens_of_a_field_are_told_and_pressed() {
        let id = open("state shown = false\nstate q = \"\"\nif shown { TokenField(\"\", text: $q, tokens: [[\"id\": 1, \"title\": \"A\"], [\"id\": 1, \"title\": \"B\"]]).frame(width: 150, height: 40) }");
        {
            let handle = find::<PageHandle>(id).unwrap();
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            let size = loom_runtime::layout::box_model::Size { width: 10., height: 16. };
            for title in ["A", "B"] {
                let answers = (0..4).map(|instance| ((instance, 1, 150f64.to_bits()), loom_runtime::layout::engine::TextAnswer { size, reusable: true }));
                live.metrics.texts.insert(title.into(), answers.collect());
            }
            let shown = loom_runtime::session::Event::Set(loom_runtime::model::SlotId(0), Input::Bool(true));
            perform(live, live.surface, &[shown], &[], Output::Advance).unwrap();
            assert!(!live.metrics.missing);
        }
        let told = |chosen: Option<usize>| {
            let answer = accessibility(id);
            let bytes = find::<Vec<u8>>(answer.id).unwrap();
            assert_eq!(bytes[36], Role::Tokens as u8);
            let mut part = [1u32 << 5 | 1 << 12, 2].map(u32::to_le_bytes).concat();
            for (index, title) in [b'A', b'B'].into_iter().enumerate() {
                part.extend(1u32.to_le_bytes());
                part.extend([title, u8::from(chosen == Some(index))]);
            }
            assert_eq!(bytes.windows(part.len()).filter(|window| *window == part).count(), 1, "{:?}", &bytes[36..]);
            assert!(crate::free(answer.id));
        };
        told(None);
        assert!(act_on_one(id, 1));
        told(Some(1));
        for index in [2, -1] {
            assert!(!act_on_one(id, index));
        }
        assert!(!act(id, 0, &[0.; 4]));
        told(Some(1));
        assert!(crate::free(id));
    }

    #[test]
    fn the_fields_of_a_time_picker_step_and_take_values() {
        let id = open("state t = [\"hours\": 23, \"minutes\": 5]\nTimePicker(time: t).onChange { t = newValue }");
        let told = |hours: f64, minutes: f64| {
            let answer = accessibility(id);
            let bytes = find::<Vec<u8>>(answer.id).unwrap();
            assert_eq!(bytes[36], Role::TimePicker as u8);
            let mut end = [0u32, 0, 1 << 7 | 1 << 9 | 1 << 11 | 1 << 12, 2].map(u32::to_le_bytes).concat();
            for (name, value, limit) in [("Hours", hours, 23f64), ("Minutes", minutes, 59.)] {
                end.extend((name.len() as u32).to_le_bytes());
                end.extend(name.as_bytes());
                end.extend([value, limit].map(f64::to_le_bytes).concat());
                end.push(0);
            }
            assert!(bytes.ends_with(&end), "{:?}", &bytes[36..]);
            assert!(crate::free(answer.id));
        };
        told(23., 5.);
        assert!(act_on(id, 9, 0, Input::Int(1)));
        told(0., 5.);
        assert!(act_on(id, 10, 1, Input::Double(80.)));
        told(0., 59.);
        for (field, up) in [(0, 2), (2, 1), (-1, 1)] {
            assert!(!act_on(id, 9, field, Input::Int(up)));
        }
        for (field, value) in [(1, 59.), (0, f64::NAN), (2, 1.)] {
            assert!(!act_on(id, 10, field, Input::Double(value)));
        }
        told(0., 59.);
        assert!(crate::free(id));
    }

    #[test]
    fn hosted_token_field_clicks_keys_removes_once_and_tells_live_selection() {
        let source = r#"
        state people = [["id": 1, "title": "P1"], ["id": 2, "title": "P2"], ["id": 3, "title": "P3"]]
        state query = "abc"
        VStack(spacing: 0, alignment: .leading) {
            TokenField("Find", text: $query, tokens: people).id("t").frame(width: 300, height: 60)
                .onRemove { people = filter(people, p => p.id != id) }
            Spacer()
        }
        "#;
        let send_flags = |id, flags: i64, event: &[Input<'_>]| {
            let surface = [320, 480, 0, 1, 1, flags, 1, 1].map(Input::Int);
            let mut packet = b"LPI1".to_vec();
            packet.extend(written(&[
                Input::List(&surface),
                Input::List(&[]),
                Input::List(&[Input::Int(0), Input::Int(0), Input::Int(0)]),
                Input::List(&[Input::List(event)]),
            ]));
            let answer = dispatch(id, Some(&packet));
            assert_eq!(answer.state, crate::DONE);
            let bytes = find::<Vec<u8>>(answer.id).unwrap().to_vec();
            assert!(crate::free(answer.id));
            bytes
        };
        let send = |id, event: &[Input<'_>]| send_flags(id, 4, event);
        let query_byte = |id, name| crate::page::queries::query(id, &[Input::Text(name)]).unwrap()[0];
        let token_calls = |id| {
            let bytes = [&b"LPI1\x06"[..], &crate::page::queries::query(id, &[Input::Text("tokenCalls")]).unwrap()].concat();
            packet(&bytes, |root| {
                list(root)?
                    .iter()
                    .map(|&row| match list(row)? {
                        &[_, _, Input::Int(token)] => Some(Some(token)),
                        &[_, _, Input::Null] => Some(None),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()
            })
            .unwrap()
        };
        let told_tokens = |id| {
            let area = Frame { x: 0., y: 0., width: 300., height: 200. };
            let answer = crate::page::told(id, false, area);
            assert_eq!(answer.state, crate::DONE);
            let bytes = find::<Vec<u8>>(answer.id).unwrap().to_vec();
            assert!(crate::free(answer.id));
            packet(&bytes, |root| {
                let mut found = Vec::new();
                for &row in list(root)? {
                    let fields = list(row)?;
                    if matches!(fields[2], Input::Int(1)) {
                        let selected = matches!(fields[6], Input::Bool(true));
                        let label = match fields[12] {
                            Input::Text(text) => text.to_owned(),
                            _ => return None,
                        };
                        let x = scalar(fields[7])?;
                        let y = scalar(fields[8])?;
                        let w = scalar(fields[9])?;
                        let h = scalar(fields[10])?;
                        found.push((label, selected, x, y, w, h));
                    }
                }
                Some(found)
            })
            .unwrap()
        };
        let caret = |id| {
            let handle = find::<PageHandle>(id).unwrap();
            let guard = handle.lock().unwrap();
            let edit = guard.as_ref().unwrap().page.field_edit().unwrap();
            (edit.anchor(), edit.caret(), edit.text().to_owned())
        };
        let set_people = |id, items: &[(i64, &str)]| {
            let rows: Vec<_> = items.iter().map(|&(k, t)| [("id", Input::Int(k)), ("title", Input::Text(t))]).collect();
            let list_rows: Vec<_> = rows.iter().map(|r| Input::Record(r)).collect();
            let handle = find::<PageHandle>(id).unwrap();
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            let surface = loom_runtime::page::Surface {
                viewport: loom_runtime::layout::box_model::Size { width: 320., height: 480. },
                ..live.surface
            };
            super::super::perform(
                live,
                surface,
                &[loom_runtime::session::Event::Set(loom_runtime::model::SlotId(0), Input::List(&list_rows))],
                &[],
                super::super::Output::Advance,
            )
            .unwrap();
        };

        let id = hosted(source);
        let tokens = told_tokens(id);
        assert_eq!(tokens.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["P1", "P2", "P3"]);
        assert!(tokens.iter().all(|t| !t.1));
        let p2 = &tokens[1];
        assert_eq!(send(id, &[Input::Int(0), Input::Double(p2.2 + 4.), Input::Double(p2.3 + p2.5 / 2.), Input::Int(1)])[4], 1);
        assert_eq!(query_byte(id, "tokenHeld"), 1);
        assert_eq!(query_byte(id, "tokenFocus"), 0);
        send(id, &[Input::Int(1), Input::Double(p2.2 + 4.), Input::Double(p2.3 + p2.5 / 2.), Input::Null, Input::Bool(false)]);
        assert_eq!(query_byte(id, "tokenHeld"), 0);
        assert_eq!(query_byte(id, "tokenFocus"), 1);
        assert_eq!(caret(id), (0, 0, "abc".into()));
        assert_eq!(told_tokens(id).iter().filter(|t| t.1).map(|t| t.0.as_str()).collect::<Vec<_>>(), ["P2"]);

        assert_eq!(send(id, &[Input::Int(4), Input::Text("left"), Input::Bool(false)])[4], 1);
        assert_eq!(told_tokens(id).iter().filter(|t| t.1).map(|t| t.0.as_str()).collect::<Vec<_>>(), ["P1"]);
        assert_eq!(send(id, &[Input::Int(4), Input::Text("right"), Input::Bool(false)])[4], 1);
        assert_eq!(told_tokens(id).iter().filter(|t| t.1).map(|t| t.0.as_str()).collect::<Vec<_>>(), ["P2"]);

        assert_eq!(send(id, &[Input::Int(4), Input::Text("backspace"), Input::Bool(false)])[4], 1);
        assert_eq!(token_calls(id), [Some(2)]);
        assert!(token_calls(id).is_empty());
        set_people(id, &[(1, "P1"), (3, "P3")]);
        assert_eq!(told_tokens(id).iter().map(|t| (t.0.as_str(), t.1)).collect::<Vec<_>>(), [("P1", false), ("P3", true)]);
        assert_eq!(caret(id), (0, 0, "abc".into()));

        let p1 = told_tokens(id)[0].clone();
        let clear_x = p1.2 + p1.4 - 14.5;
        assert_eq!(send(id, &[Input::Int(0), Input::Double(clear_x), Input::Double(p1.3 + p1.5 / 2.), Input::Int(1)])[4], 1);
        assert_eq!(query_byte(id, "tokenHeld"), 1);
        send(id, &[Input::Int(1), Input::Double(clear_x), Input::Double(p1.3 + p1.5 / 2.), Input::Null, Input::Bool(false)]);
        assert_eq!(token_calls(id), [Some(1)]);
        assert!(token_calls(id).is_empty());
        set_people(id, &[(3, "P3")]);
        assert_eq!(told_tokens(id).iter().map(|t| (t.0.as_str(), t.1)).collect::<Vec<_>>(), [("P3", true)]);

        let press_empty = send(id, &[Input::Int(16), Input::Null, Input::Int(150), Input::Int(150), Input::Int(1), Input::Bool(false)]);
        assert_eq!(press_empty[4], 8);
        assert_eq!(query_byte(id, "tokenFocus"), 0);
        assert_eq!(told_tokens(id).iter().map(|t| (t.0.as_str(), t.1)).collect::<Vec<_>>(), [("P3", false)]);
        assert!(crate::free(id));

        let rtl_id = crate::page::host::tests::hosted_surface(&test_document(source), 1, 6);
        let rtl_tokens = told_tokens(rtl_id);
        assert!(rtl_tokens[0].2 > rtl_tokens[1].2 && rtl_tokens[1].2 > rtl_tokens[2].2, "{rtl_tokens:?}");
        let p2_rtl = &rtl_tokens[1];
        assert_eq!(send_flags(rtl_id, 6, &[Input::Int(0), Input::Double(p2_rtl.2 + p2_rtl.4 - 4.), Input::Double(p2_rtl.3 + p2_rtl.5 / 2.), Input::Int(1)])[4], 1);
        send_flags(rtl_id, 6, &[Input::Int(1), Input::Double(p2_rtl.2 + p2_rtl.4 - 4.), Input::Double(p2_rtl.3 + p2_rtl.5 / 2.), Input::Null, Input::Bool(false)]);
        assert_eq!(query_byte(rtl_id, "tokenFocus"), 1);
        assert_eq!(send_flags(rtl_id, 6, &[Input::Int(4), Input::Text("right"), Input::Bool(false)])[4], 1);
        assert_eq!(told_tokens(rtl_id).iter().filter(|t| t.1).map(|t| t.0.as_str()).collect::<Vec<_>>(), ["P1"]);
        assert_eq!(send_flags(rtl_id, 6, &[Input::Int(4), Input::Text("left"), Input::Bool(false)])[4], 1);
        assert_eq!(told_tokens(rtl_id).iter().filter(|t| t.1).map(|t| t.0.as_str()).collect::<Vec<_>>(), ["P2"]);
        assert!(crate::free(rtl_id));

        let empty_source = r#"
        state people = []
        state query = ""
        TokenField("Find", text: $query, tokens: people).frame(width: 200, height: 32)
            .onRemove { }
        "#;
        let empty_id = hosted(empty_source);
        send(empty_id, &[Input::Int(16), Input::Null, Input::Int(20), Input::Int(16), Input::Int(1), Input::Bool(false)]);
        assert_eq!(query_byte(empty_id, "tokenFocus"), 1);
        assert_eq!(send(empty_id, &[Input::Int(4), Input::Text("backspace"), Input::Bool(false)])[4], 1);
        assert_eq!(token_calls(empty_id), [None]);
        assert!(token_calls(empty_id).is_empty());
        assert!(crate::free(empty_id));
    }
}
