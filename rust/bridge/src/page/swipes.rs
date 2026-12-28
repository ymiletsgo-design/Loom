use super::{find, frame::Writer, input::*, interaction::scalar};
use loom_motion::SwipeMotion;
use loom_runtime::{
    controls::{
        batch::Change,
        reveal::{RowIcon, RowState},
        swipe::{Held, HeldKind, Report},
    },
    identity::InstanceId,
    session::{Input, Session},
};
use std::sync::Mutex;

pub(super) struct Call {
    row: (InstanceId, u32),
    reply: Reply,
}

enum Reply {
    Drag(Report),
    Swipe(i32),
}

fn place(session: &Session<'_>, instance: u32) -> Option<(InstanceId, u32)> {
    session.instances().get(instance as usize).map(|i| (i.identity, i.node.0))
}

pub(super) fn call(session: &Session<'_>, change: &Change) -> Option<Call> {
    let (instance, reply) = match *change {
        Change::SwipeDrag { instance, report } => (instance, Reply::Drag(report)),
        Change::Swipe { instance, direction, .. } => (instance, Reply::Swipe(direction)),
        _ => return None,
    };
    Some(Call { row: place(session, instance)?, reply })
}

pub(super) struct KeyCall {
    control: (InstanceId, u32),
    does: KeyAct,
}

enum KeyAct {
    Press,
    Pick(i64),
    Adjust(bool),
}

pub(super) fn key_call(session: &Session<'_>, change: &Change) -> Option<KeyCall> {
    let (instance, does) = match *change {
        Change::Activate { instance, .. } => (instance, KeyAct::Press),
        Change::Pick { instance, index } => (instance, KeyAct::Pick(index.try_into().ok()?)),
        Change::Adjust { instance, direction } => (instance, KeyAct::Adjust(direction > 0)),
        _ => return None,
    };
    Some(KeyCall { control: place(session, instance)?, does })
}

pub(super) struct TokenCall {
    field: (InstanceId, u32),
    id: Option<i64>,
}

pub(super) fn token_call(session: &Session<'_>, change: &Change) -> Option<TokenCall> {
    let Change::RemoveToken { instance, id } = *change else { return None };
    Some(TokenCall { field: place(session, instance)?, id })
}

pub(super) fn write_tokens(w: &mut Writer, calls: Vec<TokenCall>) -> Option<()> {
    w.count(calls.len())?;
    for TokenCall { field, id } in calls {
        w.open(3)?;
        w.place(field)?;
        match id {
            Some(id) => w.whole(id)?,
            None => w.byte(0)?,
        }
    }
    Some(())
}

pub(super) fn write_keys(w: &mut Writer, calls: Vec<KeyCall>) -> Option<()> {
    w.count(calls.len())?;
    for KeyCall { control, does } in calls {
        w.open(3)?;
        w.place(control)?;
        match does {
            KeyAct::Press => w.byte(0)?,
            KeyAct::Pick(index) => w.whole(index)?,
            KeyAct::Adjust(up) => w.flag(up)?,
        }
    }
    Some(())
}

impl Writer {
    fn open(&mut self, count: usize) -> Option<()> {
        self.byte(6)?;
        self.count(count)
    }

    fn whole(&mut self, n: i64) -> Option<()> {
        self.byte(3)?;
        self.put(&n.to_le_bytes())
    }

    fn real(&mut self, n: f64) -> Option<()> {
        self.byte(4)?;
        self.floats(&[n])
    }

    fn flag(&mut self, on: bool) -> Option<()> {
        self.byte(if on { 2 } else { 1 })
    }

    fn place(&mut self, (identity, node): (InstanceId, u32)) -> Option<()> {
        self.whole(identity.0 as i64)?;
        self.whole(node.into())
    }

    fn samples(&mut self, samples: &[(f64, f64)]) -> Option<()> {
        self.open(samples.len() * 2)?;
        samples.iter().try_for_each(|&(time, x)| {
            self.real(time)?;
            self.real(x)
        })
    }
}

pub(super) fn write(w: &mut Writer, session: &Session<'_>, rows: Vec<RowState>, held: Option<Held>, calls: Vec<Call>) -> Option<()> {
    let rows = rows
        .into_iter()
        .filter_map(|row| {
            let instance = session.instances().iter().find(|i| i.identity == row.identity)?;
            Some((instance.node.0, row))
        })
        .collect::<Vec<_>>();
    w.count(3)?;
    w.open(rows.len())?;
    for (node, row) in rows {
        w.open(15)?;
        w.place((row.identity, node))?;
        w.flag(row.active)?;
        w.flag(row.rtl)?;
        w.real(row.direction)?;
        w.real(row.time)?;
        let motion = crate::keep(|_| 0, || Some(Mutex::new(row.motion)));
        w.whole(motion.id as i64)?;
        w.flag(row.awaits_update)?;
        w.flag(row.delivered)?;
        w.flag(row.tracking)?;
        w.whole(row.pressed.map_or(-1, |index| index as i64))?;
        w.flag(row.highlighted)?;
        match row.deadline {
            Some(time) => w.real(time)?,
            None => w.byte(0)?,
        }
        w.samples(&row.samples)?;
        w.flag(row.needs_icons)?;
    }
    match held.and_then(|held| Some((place(session, held.instance)?, held))) {
        Some((at, held)) => {
            w.open(5)?;
            w.whole(match held.kind {
                HeldKind::Row => 0,
                HeldKind::Drag => 1,
                HeldKind::View => 2,
            })?;
            w.place(at)?;
            w.real(held.moved)?;
            w.samples(&held.samples)?;
        }
        None => w.open(0)?,
    }
    w.open(calls.len())?;
    for Call { row, reply } in calls {
        w.open(3)?;
        w.place(row)?;
        match reply {
            Reply::Drag(report) => {
                w.open(4)?;
                w.byte(5)?;
                w.string(report.phase)?;
                w.real(report.progress)?;
                w.real(report.translation)?;
                w.real(report.velocity)?;
            }
            Reply::Swipe(direction) => w.whole(direction.into())?,
        }
    }
    Some(())
}

pub(super) fn rows(w: &mut Writer, session: &Session<'_>, node: i64) -> Option<()> {
    let same = session.instances().iter().enumerate().filter(|(_, i)| i64::from(i.node.0) == node).collect::<Vec<_>>();
    w.count(same.len())?;
    for (at, item) in same {
        let locals = session.instance_locals(at.try_into().ok()?)?;
        w.open(2)?;
        w.whole(item.identity.0 as i64)?;
        w.open(locals.len())?;
        for &value in locals {
            w.value(session.values(), value, 1)?;
        }
    }
    Some(())
}

pub(super) fn read(row: Input<'_>) -> Option<RowState> {
    let &[
        Input::Int(identity),
        Input::Int(_),
        Input::Bool(active),
        Input::Bool(rtl),
        direction,
        time,
        Input::Int(motion),
        Input::Bool(awaits_update),
        Input::Bool(delivered),
        Input::Bool(tracking),
        Input::Int(pressed),
        Input::Bool(highlighted),
        deadline,
        Input::List(samples),
        Input::List(icons),
    ] = list(row)?
    else {
        return None;
    };
    let motion = find::<Mutex<SwipeMotion>>(motion as u64)?.lock().ok()?.clone();
    Some(RowState {
        identity: InstanceId(identity as u64),
        active,
        rtl,
        direction: scalar(direction)?,
        time: scalar(time)?,
        motion,
        awaits_update,
        delivered,
        tracking,
        pressed: usize::try_from(pressed).ok(),
        highlighted,
        deadline: match deadline {
            Input::Null => None,
            time => Some(scalar(time)?),
        },
        samples: samples
            .chunks_exact(2)
            .map(|pair| Some((scalar(pair[0])?, scalar(pair[1])?)))
            .collect::<Option<Vec<_>>>()?,
        icons: icons.iter().map(|&row| icon(row)).collect::<Option<Vec<_>>>()?,
        needs_icons: false,
    })
}

fn icon(row: Input<'_>) -> Option<Option<RowIcon>> {
    if matches!(row, Input::Null) {
        return Some(None);
    }
    let &[Input::Text(name), width, height, offset, Input::Bool(flipped)] = list(row)? else {
        return None;
    };
    let size = loom_motion::Size { width: scalar(width)?, height: scalar(height)? };
    Some(Some(RowIcon { name: name.into(), size, offset: scalar(offset)?, flipped }))
}
