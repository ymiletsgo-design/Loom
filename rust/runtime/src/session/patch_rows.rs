use super::kept_rows::{ChecksTable, ORDINAL, RowPlan};
use super::list_ops::{Extractor, Keys, same_item};
use super::row_edit::edit_from_touched;
use super::*;
use crate::dependencies::Source;
use crate::document::Instruction;
use crate::values::COLLECTION_LIMIT;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum SlotUse {
    Outside,
    OnlyList {
        inside_reads_slot: bool,
        exclusive_list: bool,
        key_reads_ordinal: bool,
    },
}

#[derive(Clone, Copy)]
enum AppliedOp {
    Replace(usize),
    Insert(usize),
    Remove(usize),
    Move { from: usize, to: usize },
    Splice { at: usize, removed: usize, added: usize },
}

pub(super) struct ListRevision {
    slot: SlotId,
    before: u64,
    after: u64,
    edit: Edit,
}

impl Session<'_> {
    pub fn list_edit_since(&self, slot: SlotId, before: u64) -> Option<Edit> {
        let last = self.last_list_edit.as_ref()?;
        (last.slot == slot && last.before == before && self.slot_revision(slot)? == last.after)
            .then_some(last.edit)
    }

    fn commit_list_revision(
        &mut self,
        slot: SlotId,
        revision: u64,
        field: Option<&str>,
        ops: &[AppliedOp],
    ) {
        if let Some(positions) = &mut self.frame.edit_positions {
            for op in ops {
                match *op {
                    AppliedOp::Replace(i) | AppliedOp::Insert(i) | AppliedOp::Remove(i) => positions.push(i),
                    AppliedOp::Move { from, to } => positions.extend([from, to]),
                    _ => { positions.clear(); break; }
                }
            }
        }
        let current = &mut self.slot_revisions[slot.0 as usize];
        self.last_list_edit = match (field, ops) {
            (None, [AppliedOp::Replace(i)]) => Some((*i, 1, 1)),
            (None, [AppliedOp::Insert(i)]) => Some((*i, 0, 1)),
            (None, [AppliedOp::Remove(i)]) => Some((*i, 1, 0)),
            (None, [AppliedOp::Splice { at, removed, added }]) if *added <= 1 => {
                Some((*at, *removed, *added))
            }
            _ => None,
        }
        .map(|(start, removed, added)| ListRevision {
            slot,
            before: *current,
            after: revision,
            edit: Edit { start, old_end: start + removed, new_end: start + added },
        });
        *current = revision;
        self.accept_revision(revision);
    }
}

#[derive(Clone, Copy)]
enum UndoOp {
    Replace { at: usize, old: Value },
    Move { from: usize, to: usize },
    Append(usize),
}

struct TrackedRow {
    cur_idx: usize,
    old_idx: usize,
    old_start: u32,
    old_end: u32,
    dirty: bool,
}

pub(super) fn reads_local(doc: &Document<'_>, value: PropertyValue, local: usize) -> Result<bool> {
    let PropertyValue::Expression(expr) = value else {
        return Ok(false);
    };
    let mut stack = vec![expr];
    let mut seen = Vec::new();
    while let Some(id) = stack.pop() {
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        let code = doc
            .program
            .expressions
            .get(id.0 as usize)
            .and_then(|r| r.slice(&doc.program.instructions))
            .ok_or(Error::InvalidReference)?;
        for op in code {
            match *op {
                Instruction::Local(at) if at as usize == local => return Ok(true),
                Instruction::Each(_, next, _) => stack.push(next),
                _ => {}
            }
        }
    }
    Ok(false)
}

fn is_other_field(
    doc: &Document<'_>,
    value: PropertyValue,
    slot: SlotId,
    field: Option<&str>,
) -> Result<bool> {
    let Some(target) = field else {
        return Ok(false);
    };
    let PropertyValue::Expression(expr) = value else {
        return Ok(false);
    };
    let code = doc
        .program
        .expressions
        .get(expr.0 as usize)
        .and_then(|r| r.slice(&doc.program.instructions))
        .ok_or(Error::InvalidReference)?;
    Ok(matches!(
        code,
        [Instruction::Slot(s), Instruction::Field(name)]
            if *s == slot && doc.constants.string(*name).is_some_and(|n| n != target)
    ))
}

fn is_prev_field_neq(doc: &Document<'_>, item_local: u8, value: PropertyValue, slot: SlotId) -> bool {
    let PropertyValue::Expression(expr) = value else {
        return false;
    };
    let Some(code) = doc
        .program
        .expressions
        .get(expr.0 as usize)
        .and_then(|r| r.slice(&doc.program.instructions))
    else {
        return false;
    };
    let Some(ord_local) = item_local.checked_add(1) else {
        return false;
    };
    matches!(
        code,
        [
            Instruction::Local(o1),
            Instruction::Push(Value::Int(0)),
            Instruction::Binary(5),
            Instruction::ShortCircuit(12, 13),
            Instruction::Local(m1),
            Instruction::Field(f1),
            Instruction::Slot(s),
            Instruction::Local(o2),
            Instruction::Push(Value::Int(1)),
            Instruction::Binary(1),
            Instruction::Index,
            Instruction::Field(f2),
            Instruction::Binary(6),
        ] if *o1 == ord_local && *o2 == ord_local && *m1 == item_local && *f1 == *f2 && *s == slot
    )
}

fn op_reads(
    doc: &Document<'_>,
    op: &ActionOp,
    slot: Option<SlotId>,
    mut reads: impl FnMut(ExprId) -> Result<bool>,
) -> Result<bool> {
    let mut arguments = |args: TableRange| -> Result<bool> {
        for &expr in args.slice(&doc.program.arguments).ok_or(Error::InvalidReference)? {
            if reads(expr)? { return Ok(true); }
        }
        Ok(false)
    };
    match *op {
        ActionOp::Set(s, expr) | ActionOp::Append(s, expr) | ActionOp::Remove(s, expr) => {
            Ok(Some(s) == slot || reads(expr)?)
        }
        ActionOp::SetField(s, idx, _, expr) | ActionOp::SetIndex(s, idx, expr) => {
            Ok(Some(s) == slot || reads(idx)? || reads(expr)?)
        }
        ActionOp::Timer(_, delay, key, _, _) => Ok(reads(delay)? || key.map(reads).transpose()?.unwrap_or(false)),
        ActionOp::CancelTimer(expr) | ActionOp::SetLocal(_, expr)
        | ActionOp::Bind(expr) | ActionOp::If(expr, _, _) => reads(expr),
        ActionOp::AwaitHost(ref call, _) | ActionOp::Host(ref call) => arguments(call.arguments),
        ActionOp::AwaitGroup(_, branches, _) => {
            for call in branches.slice(&doc.program.branches).ok_or(Error::InvalidReference)? {
                if arguments(call.arguments)? { return Ok(true); }
            }
            Ok(false)
        }
        ActionOp::Emit(_, args) => arguments(args),
        ActionOp::Toggle(s) => Ok(Some(s) == slot),
        ActionOp::Animate(..) | ActionOp::Jump(_) => Ok(false),
    }
}

fn actions_read_slot(doc: &Document<'_>, reads: &mut SlotReads<'_>) -> Result<bool> {
    for op in &doc.program.operations {
        if op_reads(doc, op, Some(reads.slot), |expr| reads.expression(expr))? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn action_reads_index(doc: &Document<'_>, root: ActionId, index: usize) -> Result<bool> {
    let reads = |x| reads_local(doc, PropertyValue::Expression(x), index);
    let mut visited = std::collections::HashSet::new();
    let mut actions = vec![root];
    let mut blocks = Vec::new();
    while let Some(id) = actions.pop() {
        if !visited.insert(id) { continue; }
        blocks.push(doc.program.actions.get(id.0 as usize).ok_or(Error::InvalidReference)?.ops);
        while let Some(block) = blocks.pop() {
            for op in block.slice(&doc.program.operations).ok_or(Error::InvalidReference)? {
                if op_reads(doc, op, None, reads)? { return Ok(true); }
                match *op {
                    ActionOp::SetLocal(at, _) if at as usize == index => return Ok(true),
                    ActionOp::Animate(_, body) | ActionOp::Timer(_, _, _, _, body) => blocks.push(body),
                    ActionOp::If(_, yes, no) => blocks.extend([yes, no]),
                    ActionOp::AwaitHost(_, site) | ActionOp::AwaitGroup(_, _, site) => {
                        if site.timeout.map(reads).transpose()?.unwrap_or(false) { return Ok(true); }
                        actions.extend(site.resume);
                        actions.extend(site.on_error);
                    }
                    ActionOp::Jump(next) => actions.push(next),
                    _ => (),
                }
            }
        }
    }
    Ok(false)
}

impl Session<'_> {
    pub fn action_reads(&self, action: ActionId, local: usize) -> bool {
        action_reads_index(&self.document, action, local).unwrap_or(true)
    }

    pub fn row_reads_index(&self, node: u32, actions: bool) -> Result<bool> {
        let doc = &self.document;
        let root = NodeId(node);
        let index = doc.tree.node(root).ok_or(Error::InvalidReference)?.locals as usize + 1;
        Ok(doc.tree.finds(root, |child| {
            child.properties.slice(&doc.tree.properties).is_none_or(|props| props.iter().any(|prop| {
                match prop.value {
                    PropertyValue::Action(id) if actions => action_reads_index(doc, id, index).unwrap_or(true),
                    value @ PropertyValue::Expression(_) if !actions => reads_local(doc, value, index).unwrap_or(true),
                    _ => false,
                }
            }))
        }))
    }
}

#[cfg(test)]
thread_local! {
    static SLOT_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct SlotReads<'a> {
    program: &'a crate::document::Program,
    slot: SlotId,
    answers: Vec<Option<bool>>,
    pending: Vec<ExprId>,
    visited: Vec<ExprId>,
}

impl<'a> SlotReads<'a> {
    fn new(doc: &'a Document<'_>, slot: SlotId) -> Self {
        Self {
            program: &doc.program,
            slot,
            answers: vec![None; doc.program.expressions.len()],
            pending: Vec::new(),
            visited: Vec::new(),
        }
    }

    fn property(&mut self, value: PropertyValue) -> Result<bool> {
        match value {
            PropertyValue::Binding(id) => Ok(id == self.slot),
            PropertyValue::Expression(expr) => self.expression(expr),
            _ => Ok(false),
        }
    }

    fn expression(&mut self, root: ExprId) -> Result<bool> {
        let index = root.0 as usize;
        if let Some(answer) = *self.answers.get(index).ok_or(Error::InvalidReference)? {
            return Ok(answer);
        }
        self.pending.clear();
        self.visited.clear();
        self.pending.push(root);
        let result = self.search();
        if !matches!(result, Ok(false)) {
            for id in &self.visited {
                self.answers[id.0 as usize] = None;
            }
            self.answers[index] = result.as_ref().ok().copied();
        }
        result
    }

    fn search(&mut self) -> Result<bool> {
        while let Some(current) = self.pending.pop() {
            let at = current.0 as usize;
            let answer = self.answers.get_mut(at).ok_or(Error::InvalidReference)?;
            if *answer == Some(false) {
                continue;
            }
            *answer = Some(false);
            self.visited.push(current);
            #[cfg(test)]
            SLOT_VISITS.set(SLOT_VISITS.get() + 1);
            let code = self.program.expressions[at]
                .slice(&self.program.instructions)
                .ok_or(Error::InvalidReference)?;
            for op in code {
                match *op {
                    Instruction::Slot(s) if s == self.slot => return Ok(true),
                    Instruction::Apply(next, _) | Instruction::Each(_, next, _) => {
                        self.pending.push(next);
                    }
                    _ => {}
                }
            }
        }
        Ok(false)
    }
}

fn analyze_slot_use(
    doc: &Document<'_>,
    list_node: NodeId,
    slot: SlotId,
    field: Option<&str>,
) -> Result<SlotUse> {
    let node = doc.tree.node(list_node).ok_or(Error::InvalidReference)?;
    if node.kind != 16 {
        return Ok(SlotUse::Outside);
    }
    let props = node
        .properties
        .slice(&doc.tree.properties)
        .ok_or(Error::InvalidReference)?;
    let mut reads = SlotReads::new(doc, slot);
    let mut direct_items = false;
    let mut key_reads_ordinal = false;
    let ordinal = node.locals as usize + 1;
    for prop in props {
        if prop.key == 39 {
            direct_items = match prop.value {
                PropertyValue::Binding(id) => id == slot && field.is_none(),
                PropertyValue::Expression(expr) => {
                    let code = doc
                        .program
                        .expressions
                        .get(expr.0 as usize)
                        .and_then(|r| r.slice(&doc.program.instructions))
                        .ok_or(Error::InvalidReference)?;
                    match code {
                        [Instruction::Slot(id)] => *id == slot && field.is_none(),
                        [Instruction::Slot(id), Instruction::Field(name)] => {
                            *id == slot && field.is_some() && doc.constants.string(*name) == field
                        }
                        _ => false,
                    }
                }
                _ => false,
            };
        } else if prop.key == 40 {
            if reads.property(prop.value)? {
                return Ok(SlotUse::Outside);
            }
            key_reads_ordinal = reads_local(doc, prop.value, ordinal)?;
        } else if !is_other_field(doc, prop.value, slot, field)? && reads.property(prop.value)? {
            return Ok(SlotUse::Outside);
        }
    }
    if !direct_items {
        return Ok(SlotUse::Outside);
    }
    let count = doc.tree.nodes.len();
    let mut in_row = vec![false; count];
    let mut stack = node
        .children
        .slice(&doc.tree.children)
        .ok_or(Error::InvalidReference)?
        .to_vec();
    while let Some(id) = stack.pop() {
        let Some(flag) = in_row.get_mut(id.0 as usize) else {
            return Err(Error::InvalidReference);
        };
        if std::mem::replace(flag, true) {
            continue;
        }
        let child = doc.tree.node(id).ok_or(Error::InvalidReference)?;
        stack.extend_from_slice(
            child
                .children
                .slice(&doc.tree.children)
                .ok_or(Error::InvalidReference)?,
        );
    }
    let item_local = node.locals;
    let mut inside_reads_slot = false;
    let mut exclusive_list = true;
    for (index, current) in doc.tree.nodes.iter().enumerate() {
        let id = NodeId(index as u32);
        if id == list_node {
            continue;
        }
        let current_props = current
            .properties
            .slice(&doc.tree.properties)
            .ok_or(Error::InvalidReference)?;
        for prop in current_props {
            if is_other_field(doc, prop.value, slot, field)? {
                continue;
            }
            if !reads.property(prop.value)? {
                continue;
            }
            if !in_row[index]
                || matches!(current.kind, 16 | 28)
                || matches!(prop.key, 39 | 40 | 276 | 290)
            {
                return Ok(SlotUse::Outside);
            }
            inside_reads_slot = true;
            if field.is_some() || !is_prev_field_neq(doc, item_local, prop.value, slot) {
                exclusive_list = false;
            }
        }
    }
    if exclusive_list && actions_read_slot(doc, &mut reads)? {
        exclusive_list = false;
    }
    Ok(SlotUse::OnlyList {
        inside_reads_slot,
        exclusive_list,
        key_reads_ordinal,
    })
}

fn rollback_in_place(arena: &mut Arena, range: TableRange, undo: &[UndoOp]) {
    if undo.is_empty() || range.start < crate::values::DYNAMIC || range.start >= crate::values::LAZY_BASE {
        return;
    }
    let list_start = (range.start - crate::values::DYNAMIC) as usize;
    for &op in undo.iter().rev() {
        match op {
            UndoOp::Replace { at, old } => {
                if at < range.count as usize {
                    arena.set_list_item(list_start, at, old);
                }
            }
            UndoOp::Move { from, to } => {
                if let Some(slice) = arena.list_mut(range) {
                    if from < to && to < slice.len() {
                        slice[from..=to].rotate_right(1);
                    } else if to < from && from < slice.len() {
                        slice[to..=from].rotate_left(1);
                    }
                }
            }
            UndoOp::Append(at) => {
                arena.set_list_item(list_start, at, Value::Null);
            }
        }
    }
}

fn apply_ops_to_tracked(tracked: &mut Vec<TrackedRow>, ops: &[AppliedOp]) -> bool {
    let mut removed_realized = false;
    for &op in ops {
        match op {
            AppliedOp::Replace(at) => {
                for row in tracked.iter_mut() {
                    if row.cur_idx == at {
                        row.dirty = true;
                    }
                }
            }
            AppliedOp::Insert(at) => {
                for row in tracked.iter_mut() {
                    if row.cur_idx >= at {
                        row.cur_idx += 1;
                    }
                }
            }
            AppliedOp::Remove(at) => {
                let before = tracked.len();
                tracked.retain(|row| row.cur_idx != at);
                removed_realized |= tracked.len() != before;
                for row in tracked.iter_mut() {
                    if row.cur_idx > at {
                        row.cur_idx -= 1;
                    }
                }
            }
            AppliedOp::Move { from, to } => {
                if from != to {
                    for row in tracked.iter_mut() {
                        if row.cur_idx == from {
                            row.cur_idx = to;
                        } else if from < to && row.cur_idx > from && row.cur_idx <= to {
                            row.cur_idx -= 1;
                        } else if to < from && row.cur_idx >= to && row.cur_idx < from {
                            row.cur_idx += 1;
                        }
                    }
                }
            }
            AppliedOp::Splice { at, removed, added } => {
                let end = at + removed;
                if removed > 0 {
                    let before = tracked.len();
                    tracked.retain(|row| !(at..end).contains(&row.cur_idx));
                    removed_realized |= tracked.len() != before;
                }
                if added != removed {
                    for row in tracked.iter_mut() {
                        if row.cur_idx >= end {
                            row.cur_idx = row.cur_idx - removed + added;
                        }
                    }
                }
            }
        }
    }
    removed_realized
}

fn prev_field_unchanged(
    in_place_list: bool,
    has_move: bool,
    touched: &[u32],
    old_range: TableRange,
    new_list: Value,
    row: &TrackedRow,
    values: Values<'_>,
) -> Result<bool> {
    if row.old_idx == 0 && row.cur_idx == 0 {
        return Ok(true);
    }
    if in_place_list {
        if !has_move && row.cur_idx == row.old_idx && row.cur_idx > 0 {
            return Ok(touched.binary_search(&((row.cur_idx - 1) as u32)).is_err());
        }
        return Ok(false);
    }
    if row.old_idx > 0
        && row.cur_idx > 0
        && let Value::List(new_r) = new_list
    {
        return Ok(values.list(old_range)?[row.old_idx - 1] == values.list(new_r)?[row.cur_idx - 1]);
    }
    Ok(false)
}

fn patched_range(ranges: &[Range<u32>], instance: u32) -> Option<usize> {
    if instance < ranges.first()?.start || instance >= ranges.last()?.end {
        return None;
    }
    let at = ranges.partition_point(|range| range.end <= instance);
    (ranges[at].start <= instance).then_some(at)
}

fn prop_span(instances: &[Instance], range: &Range<u32>) -> Range<usize> {
    let items = &instances[range.start as usize..range.end as usize];
    let mut used = items.iter().map(|i| i.properties).filter(|r| r.count > 0);
    let Some(first) = used.next() else {
        return 0..0;
    };
    let last = used.next_back().unwrap_or(first);
    first.start as usize..(last.start + last.count) as usize
}

fn overwrite_same_shape_row(
    frame: &mut FrameState,
    constants: &crate::binary::Constants<'_>,
    old_r: &Range<u32>,
    new_r: &Range<u32>,
    kept_new: &[Range<u32>],
    kept_cursor: &mut usize,
    remaining: &mut usize,
    out_dirty: &mut Vec<u32>,
) {
    let len = old_r.end - old_r.start;
    for off in 0..len {
        let new_idx = new_r.start + off;
        let old_inst = frame.instances[(old_r.start + off) as usize];
        let new_inst = frame.instances[new_idx as usize];
        let place = &mut frame.instances[(old_r.start + off) as usize];
        (place.row_key, place.row_index) = (new_inst.row_key, new_inst.row_index);
        if old_inst.kind == 16
            && let Some(list) = frame.lists.get_mut(&old_inst.identity)
        {
            list.instance = old_r.start + off;
        }
        if old_inst.locals.count > 0 {
            let old_l = old_inst.locals.start as usize;
            let new_l = new_inst.locals.start as usize;
            let cnt = old_inst.locals.count as usize;
            for j in 0..cnt {
                frame.locals[old_l + j] = frame.locals[new_l + j];
            }
        }
        while *kept_cursor < kept_new.len() && kept_new[*kept_cursor].end <= new_idx {
            *kept_cursor += 1;
        }
        if *kept_cursor < kept_new.len() && kept_new[*kept_cursor].contains(&new_idx) {
            continue;
        }
        if old_inst.properties.count > 0 {
            let old_p = old_inst.properties.start as usize;
            let new_p = new_inst.properties.start as usize;
            let cnt = old_inst.properties.count as usize;
            let mut diff = false;
            for j in 0..cnt {
                let new_val = frame.properties[new_p + j];
                let old_val = frame.properties[old_p + j];
                if !diff {
                    let vals = Values {
                        constants,
                        arena: &frame.arena,
                    };
                    if !changes::same_property(vals, &new_val, &old_val, remaining) {
                        diff = true;
                    }
                }
                frame.properties[old_p + j] = new_val;
            }
            if diff {
                out_dirty.push(old_r.start + off);
            }
        }
    }
}

fn push_order(order: &mut Vec<Range<u32>>, seg: Range<u32>, old_count: u32) {
    if seg.is_empty() {
        return;
    }
    if let Some(last) = order.last_mut()
        && last.end == seg.start
        && (last.start < old_count) == (seg.start < old_count)
    {
        last.end = seg.end;
    } else {
        order.push(seg);
    }
}

fn merge_pending_edit(
    prev: (Edit, Edit),
    prev_touched: Option<Vec<u32>>,
    next: (Edit, Edit),
    next_touched: Option<Vec<u32>>,
    mid_len: usize,
    next_pure_patch: bool,
) -> ((Edit, Edit), Option<Vec<u32>>) {
    let cov = prev.1.compose(next.1);
    let edit = if next_pure_patch
        && prev.0.start == prev.0.old_end
        && prev.0.new_end == mid_len
        && prev.0.new_end > prev.0.old_end
        && next.1.start > 0
        && next.1.old_end < prev.0.old_end
    {
        prev.0
    } else if prev.1.old_end == prev.1.new_end
        && next.0.start == next.0.old_end
        && next.0.old_end == mid_len
        && next.0.new_end > mid_len
        && prev.1.start > 0
        && prev.1.old_end < next.0.old_end
    {
        next.0
    } else {
        prev.0.compose(next.0)
    };
    let touched = if let (Some(mut a), Some(b)) = (prev_touched, next_touched) {
        a.extend(b);
        a.sort_unstable();
        a.dedup();
        Some(a)
    } else {
        None
    };
    ((edit, cov), touched)
}

fn record_list_edit(
    list: &mut rows::List,
    old_list_val: Value,
    new_list: Value,
    old_len: u32,
    new_len: u32,
    in_place_list: bool,
    pending_edit_hint: Option<(Edit, Edit)>,
    pending_touched_hint: Option<Vec<u32>>,
    same_len_range: Option<Range<usize>>,
    edited_in_place: bool,
) {
    let prev_pending = list.pending_edit.take();
    let prev_touched = list.pending_touched.take();
    if let Some(prev) = prev_pending {
        if let Some(next) = pending_edit_hint {
            let (merged, touched) = merge_pending_edit(
                prev,
                prev_touched,
                next,
                pending_touched_hint,
                old_len as usize,
                same_len_range.is_some(),
            );
            list.pending_edit = Some(merged);
            list.pending_touched = touched;
            if list.seen == Some((old_list_val, old_len)) {
                list.seen = Some((new_list, new_len));
            }
        } else {
            list.seen = None;
        }
        list.patched = None;
    } else if in_place_list {
        if list.seen.is_some() && pending_edit_hint.is_some() {
            list.pending_edit = pending_edit_hint;
            list.pending_touched = pending_touched_hint;
            list.seen = Some((new_list, new_len));
        } else {
            list.seen = None;
        }
        list.patched = None;
    } else if list.seen == Some((old_list_val, old_len)) && list.patched.is_none() {
        list.pending_edit = pending_edit_hint;
        list.pending_touched = pending_touched_hint;
        list.patched = None;
    } else if let Some(range) = same_len_range
        && old_len == new_len
    {
        let seen_base = match list.seen {
            Some((base, count)) if count == new_len => Some(base),
            _ => None,
        };
        list.patched = match (seen_base, list.patched.take()) {
            (Some(base), None) if base == old_list_val => Some((base, range)),
            (Some(base), Some((prev_base, prev_range))) if prev_base == base => Some((
                base,
                prev_range.start.min(range.start)..prev_range.end.max(range.end),
            )),
            _ => None,
        };
    } else {
        list.patched = None;
    }
    list.count = new_len;
    list.items = new_list;
    list.is_edited_in_place = edited_in_place;
}

fn find_in_list(
    keys: &mut Keys,
    turn: &mut Turn<'_, '_>,
    list_start: usize,
    list_len: usize,
    key: Value,
    hint: Option<usize>,
    batch: bool,
) -> Result<Option<usize>> {
    if let Some(i) = hint
        && i < list_len
        && keys.matches(turn, turn.state.arena.list_item(list_start, i), i, key)?
    {
        return Ok(Some(i));
    }
    if batch {
        let hash = match key {
            Value::Int(n) => Some(n as u64),
            Value::String(s) => {
                let hashes = keys.hashes.get_or_insert_with(std::hash::RandomState::new);
                Some(std::hash::BuildHasher::hash_one(
                    hashes,
                    turn.values().key(s)?,
                ))
            }
            _ => None,
        };
        if let Some(hash) = hash {
            if keys.index.is_none() {
                let mut index = crate::hashing::Map::with_capacity_and_hasher(list_len, Default::default());
                for i in 0..list_len {
                    let row = turn.state.arena.list_item(list_start, i);
                    let item = keys.key(turn, row, i)?;
                    let item_hash = match item {
                        Value::Int(n) => Some(n as u64),
                        Value::String(s) => {
                            let hashes = keys
                                .hashes
                                .get_or_insert_with(std::hash::RandomState::new);
                            Some(std::hash::BuildHasher::hash_one(
                                hashes,
                                turn.values().key(s)?,
                            ))
                        }
                        _ => None,
                    };
                    if let Some(h) = item_hash {
                        index.entry(h).or_insert(i);
                    }
                }
                keys.index = Some(index);
            }
            let Some(&i) = keys.index.as_ref().and_then(|index| index.get(&hash)) else {
                return Ok(None);
            };
            if keys.matches(turn, turn.state.arena.list_item(list_start, i), i, key)? {
                return Ok(Some(i));
            }
        }
    }
    for i in 0..list_len {
        let row = turn.state.arena.list_item(list_start, i);
        if keys.matches(turn, row, i, key)? {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

fn shifted_row_needs_rebuild(
    doc: &Document<'_>,
    plan: &mut RowPlan,
    instances: &[Instance],
    row: &TrackedRow,
    item_local: u8,
    slot: SlotId,
    field_is_none: bool,
    prev_unchanged: bool,
) -> Result<bool> {
    if matches!(plan.checks, ChecksTable::Empty) {
        return Ok(false);
    }
    for inst in &instances[row.old_start as usize..row.old_end as usize] {
        let checks = match &mut plan.checks {
            ChecksTable::Empty => &[][..],
            ChecksTable::Ready { ranges, items } => {
                let r = ranges[inst.node.0 as usize];
                r.slice(items).unwrap_or(&[])
            }
            ChecksTable::Lazy(lazy) => lazy.of(doc, inst.node)?,
        };
        if checks.is_empty() {
            continue;
        }
        let node = doc.tree.node(inst.node).ok_or(Error::InvalidReference)?;
        let props = node
            .properties
            .slice(&doc.tree.properties)
            .ok_or(Error::InvalidReference)?;
        for &(prop_at, mask) in checks {
            if mask & ORDINAL == 0 {
                continue;
            }
            let prop = &props[prop_at as usize];
            if field_is_none
                && prev_unchanged
                && is_prev_field_neq(doc, item_local, prop.value, slot)
            {
                continue;
            }
            return Ok(true);
        }
    }
    Ok(false)
}

impl Session<'_> {
    fn slot_use(
        &self,
        list_node: NodeId,
        slot: SlotId,
        field: Option<&str>,
    ) -> Result<SlotUse> {
        let key = (list_node, slot, field.map(Box::from));
        if let Some(&cached) = self.plans.slot_uses.borrow().get(&key) {
            return Ok(cached);
        }
        let use_kind = analyze_slot_use(&self.document, list_node, slot, field)?;
        self.plans
            .slot_uses
            .borrow_mut()
            .insert(key, use_kind);
        Ok(use_kind)
    }

    pub(super) fn patch_lazy_list(&mut self, events: &[Event<'_>]) -> Result<bool> {
        let &[
            Event::ListOps {
                slot,
                field,
                generation,
                ops,
            },
        ] = events
        else {
            return Ok(false);
        };
        if ops.is_empty() {
            return Ok(false);
        }
        if !self.frame.orders.is_empty()
            || !self.frame.watches.is_empty()
            || !self.frame.views.is_empty()
            || self.frame.lists.is_empty()
        {
            return Ok(false);
        }
        if let Some(expected) = generation {
            if !self.accepts_source(slot, expected) {
                if !self.projecting {
                    self.frame.effects.clear();
                    self.frame.animation_ms = 0;
                }
                return Ok(true);
            }
            if self
                .document
                .handlers
                .iter()
                .any(|h| self.document.constants.string(h.name) == Some("change"))
            {
                return Ok(false);
            }
        }
        if self
            .frame
            .subscriptions
            .iter()
            .any(|sub| sub.reads.binary_search_by_key(&slot.0, |id| id.0).is_ok())
        {
            return Ok(false);
        }
        let Some(&current) = self.frame.slots.get(slot.0 as usize) else {
            return Ok(false);
        };
        let (old_range, parent_rec) = match (current, field) {
            (Value::List(range), None) => (range, None),
            (Value::Record(id), Some(name)) => {
                let values = self.values();
                let (names, fields) = values.record(id)?;
                let Some(i) = values.field_position(names, name)? else {
                    return Ok(false);
                };
                let Value::List(range) = fields[i] else {
                    return Ok(false);
                };
                (range, Some((id, names[i])))
            }
            _ => return Ok(false),
        };
        let old_list_val = Value::List(old_range);
        let mut found_list = None;
        for (&id, l) in &self.frame.lists {
            if l.items == old_list_val {
                if found_list.is_some() {
                    return Ok(false);
                }
                found_list = Some(id);
            }
        }
        let Some(list_id) = found_list else {
            return Ok(false);
        };
        let list = &self.frame.lists[&list_id];
        if list.count != old_range.count {
            return Ok(false);
        }
        let patch_base = match self.rearranged() {
            Some(previous) if list.pending_edit.is_some()
                && previous.from_list_ops
                && previous.lists == [list_id]
                && previous.dirty.is_empty()
                && matches!(previous.order.as_slice(), [range] if *range == (0..previous.before)) => self.list_patch_base,
            _ => self.revision,
        };
        let list_instance = list.instance;
        let list_node = self.frame.instances[list_instance as usize].node;
        let SlotUse::OnlyList {
            inside_reads_slot,
            exclusive_list,
            key_reads_ordinal,
        } = self.slot_use(list_node, slot, field)?
        else {
            return Ok(false);
        };
        let extractor = Extractor::for_slot(&self.document, slot, field)?;
        if !extractor.reads_only_the_row(&self.document) {
            return Ok(false);
        }
        let (row_plan_keeps, row_plan_shifts, row_ordinal) = {
            let mut rows_plans = self.plans.rows.borrow_mut();
            let rp = if let Some(rp) = rows_plans.get(&list_node) {
                rp
            } else {
                let node = self
                    .document
                    .tree
                    .node(list_node)
                    .ok_or(Error::InvalidReference)?;
                let built = RowPlan::new(&self.document, node)?;
                rows_plans.entry(list_node).or_insert(built)
            };
            (rp.keeps, rp.shifts, rp.ordinal)
        };
        if !row_plan_keeps {
            return Ok(false);
        }
        let revision = self
            .revision
            .checked_add(1)
            .ok_or(Error::Limit("revision"))?;

        let old_len = old_range.count as usize;
        let has_structural_ops = !ops.iter().all(|op| match op {
            ListOp::Patch { .. } | ListOp::Update { .. } => true,
            ListOp::Splice { count, records, .. } => *count == records.len(),
            _ => false,
        });
        let mut append_count = 0usize;
        let mut append_and_replace_only = true;
        let mut sim_len = old_len;
        for op in ops {
            match op {
                ListOp::Insert { at, .. } if *at >= sim_len as i64 && sim_len < COLLECTION_LIMIT => {
                    append_count += 1;
                    sim_len += 1;
                }
                ListOp::Splice { at, count: 0, records }
                    if *at == sim_len && sim_len + records.len() <= COLLECTION_LIMIT =>
                {
                    append_count += records.len();
                    sim_len += records.len();
                }
                ListOp::Patch { .. } | ListOp::Update { .. } => {}
                ListOp::Splice { at, count, records }
                    if *count == records.len() && at.checked_add(*count).is_some_and(|e| e <= sim_len) => {}
                _ => {
                    append_and_replace_only = false;
                    break;
                }
            }
        }
        let single_move = ops.len() == 1 && matches!(ops[0], ListOp::Move { .. });
        let can_in_place_ops = !has_structural_ops
            || single_move
            || (append_and_replace_only
                && self.frame.arena.list_append_room(old_range) >= append_count);
        let frame_quiet = !self.projecting
            && self.frame.views.is_empty()
            && self.frame.hovered.is_empty()
            && self.frame.dragged.is_empty()
            && self.frame.pressed.is_empty()
            && self.frame.pinched.iter().all(Option::is_none)
            && self.frame.pending.is_empty()
            && self.frame.timers.is_empty()
            && self.frame.effects.is_empty();
        let aliased_slot = self.frame.slots.iter().enumerate().any(|(i, &v)| {
            i != slot.0 as usize && (v == current || v == old_list_val)
        });
        let in_place_list = can_in_place_ops
            && frame_quiet
            && exclusive_list
            && !aliased_slot
            && self.frame.arena.is_in_place_list(old_range, self.settled.mark())
            && list.patched.is_none()
            && list.seen.is_none_or(|(s, c)| match s {
                Value::List(r) if r.start == old_range.start => c == list.count,
                _ => list.pending_edit.is_some(),
            });

        let old_lists_len = self.frame.lists.len();
        let marks = self.frame.marks();
        let old_moved = self.frame.moved.clone();
        let follows = !self.frame.moved.is_replaced(slot)
            && (ops.len() <= 64 || ops.len() * 2 <= old_len);
        let mut moved_places = self.frame.moved.take_places(slot, field);

        let mut budget = Budget::for_trust(self.trust);
        budget.swap_calls_with(&mut self.calls);
        let mut keys = Keys {
            extractor,
            scope: Vec::new(),
            hashes: None,
            index: None,
        };
        let mut touched: Vec<u32> = Vec::new();
        let mut applied_ops: Vec<AppliedOp> = Vec::with_capacity(ops.len());
        let mut undo: Vec<UndoOp> = Vec::new();
        let mut key_changed = false;
        let mut inserted_any = false;
        let mut replaced_any = false;
        let mut has_move = false;
        let mut move_lo = usize::MAX;
        let mut move_hi = 0usize;
        let mut removed_op = false;
        let mut min_insert_at = usize::MAX;
        let mut new_list = old_list_val;
        let mut new_slot_val = current;
        let mut new_len = old_len;
        let mut changed_any = false;

        let applied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
            let mut turn = Turn {
                ids: Identities::new(self.next_identity),
                windows: HashMap::new(),
                budget,
                animation_ms: 0,
                action_steps: 0,
                handler_depth: 0,
                exclusive: None,
                prior: None,
                target: None,
                observed: None,
                before: None,
                patched: None,
                doc: &self.document,
                hosts: &self.hosts,
                trust: self.trust,
                state: &mut self.frame,
            };
            let result = (|| -> Result<()> {
                turn.budget.charge(ops.len())?;
                turn.budget.charge(old_len)?;
                if in_place_list || append_and_replace_only {
                    let (built_start, list_start) = if in_place_list {
                        (old_range.start, (old_range.start - crate::values::DYNAMIC) as usize)
                    } else {
                        let slack = append_count + if old_len >= 64 { 128 } else { 16 };
                        let (built_list, start) = turn.state.arena.clone_list_with_slack(
                            &turn.doc.constants,
                            old_range,
                            slack,
                        )?;
                        let Value::List(r) = built_list else {
                            return Err(Error::InvalidReference);
                        };
                        (r.start, start)
                    };
                    let mut cur_len = old_len;
                    for &op in ops {
                        if let ListOp::Move { key, to, from } = op {
                            let key = key.value(&turn.doc.constants, &mut turn.state.arena)?;
                            let Some(i) =
                                find_in_list(&mut keys, &mut turn, list_start, cur_len, key, from, false)?
                            else {
                                continue;
                            };
                            let dest = to.clamp(0, cur_len as i64 - 1) as usize;
                            if i != dest {
                                turn.budget.charge(i.abs_diff(dest))?;
                                let lo = i.min(dest);
                                let hi = i.max(dest);
                                let moved_val = turn.state.arena.list_item(list_start, i);
                                let mut differs = false;
                                for k in lo..=hi {
                                    let other = turn.state.arena.list_item(list_start, k);
                                    if !same_item(turn.values(), moved_val, other)? {
                                        differs = true;
                                        break;
                                    }
                                }
                                if differs {
                                    let slice = turn
                                        .state
                                        .arena
                                        .list_mut(old_range)
                                        .ok_or(Error::InvalidReference)?;
                                    if i < dest {
                                        slice[i..=dest].rotate_left(1);
                                    } else {
                                        slice[dest..=i].rotate_right(1);
                                    }
                                    undo.push(UndoOp::Move { from: i, to: dest });
                                    has_move = true;
                                    move_lo = move_lo.min(lo);
                                    move_hi = move_hi.max(hi);
                                    changed_any = true;
                                }
                                moved_places.retain(|&at| at != i);
                                for at in &mut moved_places {
                                    *at -= usize::from(*at > i);
                                    *at += usize::from(*at >= dest);
                                }
                                if follows {
                                    moved_places.push(dest);
                                }
                                applied_ops.push(AppliedOp::Move { from: i, to: dest });
                            }
                            continue;
                        }
                        if let ListOp::Insert { record, .. } = op {
                            turn.state.arena.charge(size_of::<Value>())?;
                            let val = record.value(&turn.doc.constants, &mut turn.state.arena)?;
                            turn.state.arena.set_list_item(list_start, cur_len, val);
                            if in_place_list {
                                undo.push(UndoOp::Append(cur_len));
                            }
                            applied_ops.push(AppliedOp::Insert(cur_len));
                            min_insert_at = min_insert_at.min(cur_len);
                            cur_len += 1;
                            inserted_any = true;
                            changed_any = true;
                            keys.index = None;
                            continue;
                        }
                        if let ListOp::Splice { at, count, records } = op {
                            if count == 0 && !records.is_empty() && at == cur_len {
                                turn.state.arena.charge(records.len() * size_of::<Value>())?;
                                let start_at = cur_len;
                                for record in records {
                                    let val = record.value(&turn.doc.constants, &mut turn.state.arena)?;
                                    turn.state.arena.set_list_item(list_start, cur_len, val);
                                    if in_place_list {
                                        undo.push(UndoOp::Append(cur_len));
                                    }
                                    cur_len += 1;
                                }
                                applied_ops.push(AppliedOp::Splice {
                                    at: start_at,
                                    removed: 0,
                                    added: records.len(),
                                });
                                min_insert_at = min_insert_at.min(start_at);
                                inserted_any = true;
                                changed_any = true;
                                keys.index = None;
                                continue;
                            }
                            let end = at
                                .checked_add(count)
                                .filter(|&end| end <= cur_len)
                                .ok_or(Error::InvalidReference)?;
                            moved_places.retain(|row| !(at..end).contains(row));
                            for (offset, record) in records.iter().enumerate() {
                                let i = at + offset;
                                let before = turn.state.arena.list_item(list_start, i);
                                let after = record.value(&turn.doc.constants, &mut turn.state.arena)?;
                                if !same_item(turn.values(), before, after)? {
                                    let old_key = keys.key(&mut turn, before, i)?;
                                    let new_key = keys.key(&mut turn, after, i)?;
                                    if std::mem::discriminant(&old_key) != std::mem::discriminant(&new_key)
                                        || !turn.values().equivalent(old_key, new_key)?
                                    {
                                        key_changed = true;
                                        break;
                                    }
                                    if in_place_list && i < old_len {
                                        undo.push(UndoOp::Replace { at: i, old: before });
                                    }
                                    turn.state.arena.set_list_item(list_start, i, after);
                                    touched.push(i as u32);
                                    applied_ops.push(AppliedOp::Replace(i));
                                    replaced_any = true;
                                    changed_any = true;
                                }
                            }
                            if key_changed {
                                break;
                            }
                            continue;
                        }
                        let (key, hint) = match op {
                            ListOp::Patch { key, at, .. } | ListOp::Update { key, at, .. } => {
                                (key, at)
                            }
                            _ => return Err(Error::InvalidReference),
                        };
                        let key = key.value(&turn.doc.constants, &mut turn.state.arena)?;
                        let Some(i) =
                            find_in_list(&mut keys, &mut turn, list_start, cur_len, key, hint, ops.len() > 1)?
                        else {
                            continue;
                        };
                        let before = turn.state.arena.list_item(list_start, i);
                        let after = match op {
                            ListOp::Update { record, .. } => {
                                record.value(&turn.doc.constants, &mut turn.state.arena)?
                            }
                            ListOp::Patch { fields, .. } => turn.write_fields(before, fields)?,
                            _ => return Err(Error::InvalidReference),
                        };
                        if !same_item(turn.values(), before, after)? {
                            if !keys.matches(&mut turn, after, i, key)? {
                                key_changed = true;
                                break;
                            }
                            if in_place_list && i < old_len {
                                undo.push(UndoOp::Replace { at: i, old: before });
                            }
                            turn.state.arena.set_list_item(list_start, i, after);
                            touched.push(i as u32);
                            applied_ops.push(AppliedOp::Replace(i));
                            replaced_any = true;
                            changed_any = true;
                        }
                    }
                    new_len = cur_len;
                    new_list = Value::List(TableRange {
                        start: built_start,
                        count: cur_len as u32,
                    });
                    if !key_changed && changed_any && (!in_place_list || new_list != old_list_val) {
                        new_slot_val = match parent_rec {
                            Some((rec_id, name)) => turn.write_record(rec_id, name, new_list)?,
                            None => new_list,
                        };
                    }
                } else {
                    let front = ops
                        .iter()
                        .take(COLLECTION_LIMIT.saturating_sub(old_len))
                        .enumerate()
                        .take_while(|(i, op)| matches!(op, ListOp::Insert { at, .. } if *at == *i as i64))
                        .count();
                    let (prefix, rest_ops) = ops.split_at(front);
                    moved_places.iter_mut().for_each(|at| *at += front);
                    let mut rows = Vec::with_capacity(old_len + front);
                    for (idx, op) in prefix.iter().enumerate() {
                        if let ListOp::Insert { record, .. } = op {
                            turn.budget.charge(old_len)?;
                            rows.push(record.value(&turn.doc.constants, &mut turn.state.arena)?);
                            applied_ops.push(AppliedOp::Insert(idx));
                            inserted_any = true;
                            min_insert_at = min_insert_at.min(idx);
                        }
                    }
                    rows.extend_from_slice(turn.values().list(old_range)?);
                    for &op in rest_ops {
                        let (key, hint) = match op {
                            ListOp::Insert { at, record } => {
                                if rows.len() < COLLECTION_LIMIT {
                                    let i = at.clamp(0, rows.len() as i64) as usize;
                                    turn.budget.charge(rows.len() - i)?;
                                    rows.insert(i, record.value(&turn.doc.constants, &mut turn.state.arena)?);
                                    moved_places.iter_mut().filter(|at| **at >= i).for_each(|at| *at += 1);
                                    keys.index = None;
                                    applied_ops.push(AppliedOp::Insert(i));
                                    inserted_any = true;
                                    min_insert_at = min_insert_at.min(i);
                                }
                                continue;
                            }
                            ListOp::Splice { at, count, records } => {
                                let end = at
                                    .checked_add(count)
                                    .filter(|&end| end <= rows.len())
                                    .ok_or(Error::InvalidReference)?;
                                if rows.len() - count + records.len() > COLLECTION_LIMIT {
                                    return Err(Error::Limit("list"));
                                }
                                if count != records.len() {
                                    turn.budget.charge(rows.len() - at)?;
                                }
                                let decoded = records
                                    .iter()
                                    .map(|record| record.value(&turn.doc.constants, &mut turn.state.arena))
                                    .collect::<Result<Vec<_>>>()?;
                                let added = decoded.len();
                                let common = count.min(added);
                                for k in 0..common {
                                    let idx = at + k;
                                    let before = rows[idx];
                                    let after = decoded[k];
                                    if !same_item(turn.values(), before, after)? {
                                        let old_key = keys.key(&mut turn, before, idx)?;
                                        let new_key = keys.key(&mut turn, after, idx)?;
                                        if std::mem::discriminant(&old_key) != std::mem::discriminant(&new_key)
                                            || !turn.values().equivalent(old_key, new_key)?
                                        {
                                            key_changed = true;
                                            break;
                                        }
                                        touched.push(idx as u32);
                                        applied_ops.push(AppliedOp::Replace(idx));
                                        replaced_any = true;
                                    }
                                }
                                if key_changed {
                                    break;
                                }
                                if added > count {
                                    applied_ops.push(AppliedOp::Splice {
                                        at: at + count,
                                        removed: 0,
                                        added: added - count,
                                    });
                                    inserted_any = true;
                                    min_insert_at = min_insert_at.min(at + count);
                                } else if count > added {
                                    applied_ops.push(AppliedOp::Splice {
                                        at: at + added,
                                        removed: count - added,
                                        added: 0,
                                    });
                                    removed_op = true;
                                }
                                rows.splice(at..end, decoded);
                                moved_places.retain(|row| !(at..end).contains(row));
                                moved_places
                                    .iter_mut()
                                    .filter(|row| **row >= end)
                                    .for_each(|row| *row = *row - count + added);
                                keys.index = None;
                                continue;
                            }
                            ListOp::Patch { key, at, .. }
                            | ListOp::Update { key, at, .. }
                            | ListOp::Remove { key, at } => (key, at),
                            ListOp::Move { key, from, .. } => (key, from),
                        };
                        let key = key.value(&turn.doc.constants, &mut turn.state.arena)?;
                        let Some(i) = keys.find(&mut turn, &rows, key, hint, rest_ops.len() > 1)? else {
                            continue;
                        };
                        match op {
                            ListOp::Remove { .. } => {
                                turn.budget.charge(rows.len() - i)?;
                                rows.remove(i);
                                moved_places.retain(|&at| at != i);
                                moved_places.iter_mut().filter(|at| **at > i).for_each(|at| *at -= 1);
                                keys.index = None;
                                applied_ops.push(AppliedOp::Remove(i));
                                removed_op = true;
                            }
                            ListOp::Move { to, .. } => {
                                let dest = to.clamp(0, rows.len() as i64 - 1) as usize;
                                if i != dest {
                                    turn.budget.charge(i.abs_diff(dest))?;
                                    if i < dest {
                                        rows[i..=dest].rotate_left(1);
                                    } else {
                                        rows[dest..=i].rotate_right(1);
                                    }
                                    moved_places.retain(|&at| at != i);
                                    for at in &mut moved_places {
                                        *at -= usize::from(*at > i);
                                        *at += usize::from(*at >= dest);
                                    }
                                    if follows {
                                        moved_places.push(dest);
                                    }
                                    keys.index = None;
                                    applied_ops.push(AppliedOp::Move { from: i, to: dest });
                                    has_move = true;
                                }
                            }
                            ListOp::Update { .. } | ListOp::Patch { .. } => {
                                let before = rows[i];
                                let after = match op {
                                    ListOp::Update { record, .. } => {
                                        record.value(&turn.doc.constants, &mut turn.state.arena)?
                                    }
                                    ListOp::Patch { fields, .. } => turn.write_fields(before, fields)?,
                                    _ => return Err(Error::InvalidReference),
                                };
                                if !same_item(turn.values(), before, after)? {
                                    if !keys.matches(&mut turn, after, i, key)? {
                                        key_changed = true;
                                        break;
                                    }
                                    rows[i] = after;
                                    touched.push(i as u32);
                                    applied_ops.push(AppliedOp::Replace(i));
                                    replaced_any = true;
                                }
                            }
                            ListOp::Insert { .. } | ListOp::Splice { .. } => {
                                return Err(Error::InvalidReference);
                            }
                        }
                    }
                    if !key_changed {
                        let old_rows = turn.values().list(old_range)?;
                        changed_any = old_rows.len() != rows.len();
                        if !changed_any {
                            let values = turn.values();
                            for (&a, &b) in old_rows.iter().zip(&rows) {
                                if !same_item(values, a, b)? {
                                    changed_any = true;
                                    break;
                                }
                            }
                        }
                        if changed_any {
                            new_len = rows.len();
                            new_list = turn.state.arena.list(&rows)?;
                            new_slot_val = match parent_rec {
                                Some((rec_id, name)) => turn.write_record(rec_id, name, new_list)?,
                                None => new_list,
                            };
                        }
                    }
                }
                Ok(())
            })();
            turn.budget.swap_calls_with(&mut self.calls);
            result
        }))
        .unwrap_or(Err(Error::PageFault));

        if let Err(error) = applied {
            self.calls.clear();
            rollback_in_place(&mut self.frame.arena, old_range, &undo);
            self.frame.return_to(marks);
            self.frame.moved = old_moved;
            return Err(error);
        }
        if key_changed {
            rollback_in_place(&mut self.frame.arena, old_range, &undo);
            self.frame.return_to(marks);
            self.frame.moved = old_moved;
            return Ok(false);
        }
        touched.sort_unstable();
        touched.dedup();
        if !has_structural_ops && !has_move && ops.len() > 1 && !touched.is_empty() {
            let mut truly_changed = Vec::with_capacity(touched.len());
            let values = self.values();
            let list_start = match new_list {
                Value::List(r) => (r.start - crate::values::DYNAMIC) as usize,
                _ => 0,
            };
            for &idx in &touched {
                let i = idx as usize;
                let orig = if in_place_list {
                    undo.iter().find_map(|&u| match u {
                        UndoOp::Replace { at, old } if at == i => Some(old),
                        _ => None,
                    })
                } else {
                    values.list(old_range).ok().and_then(|s| s.get(i).copied())
                };
                if let Some(old) = orig
                    && !same_item(values, old, self.frame.arena.list_item(list_start, i))?
                {
                    truly_changed.push(idx);
                }
            }
            touched = truly_changed;
            changed_any = !touched.is_empty();
        }
        if !changed_any {
            rollback_in_place(&mut self.frame.arena, old_range, &undo);
            self.frame.return_to(marks);
            self.frame.moved = old_moved;
            if !self.projecting {
                self.frame.effects.clear();
                self.frame.animation_ms = 0;
            }
            return Ok(true);
        }

        let list_rows_start = list_instance + 1;
        let mut tracked: Vec<TrackedRow> = Vec::new();
        let mut at = list_rows_start as usize;
        while let Some(row) = self
            .frame
            .instances
            .get(at)
            .filter(|row| row.parent == Some(list_instance))
        {
            let index = row.row_index.unwrap_or_default() as usize;
            let start = at as u32;
            at += 1;
            while self
                .frame
                .instances
                .get(at)
                .is_some_and(|i| i.parent.is_some_and(|p| p > list_instance))
            {
                at += 1;
            }
            tracked.push(TrackedRow {
                cur_idx: index,
                old_idx: index,
                old_start: start,
                old_end: at as u32,
                dirty: false,
            });
        }
        let list_rows_end = at as u32;

        let removed_realized = apply_ops_to_tracked(&mut tracked, &applied_ops);
        if removed_realized && (inserted_any || replaced_any) {
            rollback_in_place(&mut self.frame.arena, old_range, &undo);
            self.frame.return_to(marks);
            self.frame.moved = old_moved;
            return Ok(false);
        }
        let shifted_any = tracked.iter().any(|r| r.cur_idx != r.old_idx);
        if shifted_any && (!row_plan_shifts || key_reads_ordinal) {
            rollback_in_place(&mut self.frame.arena, old_range, &undo);
            self.frame.return_to(marks);
            self.frame.moved = old_moved;
            return Ok(false);
        }
        if has_move {
            tracked.sort_unstable_by_key(|r| r.cur_idx);
        }
        let reordered = tracked.windows(2).any(|w| w[0].old_start >= w[1].old_start);

        let item_local = self
            .document
            .tree
            .node(list_node)
            .ok_or(Error::InvalidReference)?
            .locals;

        if shifted_any {
            let mut rows_plans = self.plans.rows.borrow_mut();
            let rp = rows_plans
                .get_mut(&list_node)
                .ok_or(Error::InvalidReference)?;
            let values = Values {
                constants: &self.document.constants,
                arena: &self.frame.arena,
            };
            for row in &mut tracked {
                if row.dirty || row.cur_idx == row.old_idx {
                    continue;
                }
                let prev_same = prev_field_unchanged(
                    in_place_list,
                    has_move,
                    &touched,
                    old_range,
                    new_list,
                    row,
                    values,
                )?;
                if shifted_row_needs_rebuild(
                    &self.document,
                    rp,
                    &self.frame.instances,
                    row,
                    item_local,
                    slot,
                    field.is_none(),
                    prev_same,
                )? {
                    row.dirty = true;
                }
            }
        }

        if inside_reads_slot
            && has_move
            && ops.iter().filter(|op| matches!(op, ListOp::Move { .. })).count() > 1
        {
            rollback_in_place(&mut self.frame.arena, old_range, &undo);
            self.frame.return_to(marks);
            self.frame.moved = old_moved;
            return Ok(false);
        }
        if inside_reads_slot {
            let consumers: Vec<usize> = self.frame.dependencies.affected_by(&[slot]).to_vec();
            if !consumers.is_empty() {
                self.frame.slots[slot.0 as usize] = new_slot_val;
                let mut extra_rows: Vec<usize> = Vec::new();
                let mut outside_row = false;
                let mut eval_budget = Budget::for_trust(self.trust);
                eval_budget.swap_calls_with(&mut self.calls);
                let by_start = reordered.then(|| {
                    let mut index: Vec<(u32, usize)> = tracked
                        .iter()
                        .enumerate()
                        .map(|(idx, row)| (row.old_start, idx))
                        .collect();
                    index.sort_unstable_by_key(|&(start, _)| start);
                    index
                });
                let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
                    let mut turn = Turn {
                        ids: Identities::new(self.next_identity),
                        windows: HashMap::new(),
                        budget: eval_budget,
                        animation_ms: 0,
                        action_steps: 0,
                        handler_depth: 0,
                        exclusive: None,
                        prior: None,
                        target: None,
                        observed: None,
                        before: None,
                        patched: None,
                        doc: &self.document,
                        hosts: &self.hosts,
                        trust: self.trust,
                        state: &mut self.frame,
                    };
                    let mut remaining = crate::values::STRING_BYTES;
                    let mut scope_buf: Vec<Value> = Vec::new();
                    let mut last_row: Option<(u32, Option<usize>)> = None;
                    let result = (|| -> Result<()> {
                        for id in consumers {
                            let (inst_idx, prop_idx, source) = {
                                let c = turn.state.dependencies.consumer(id);
                                (c.instance, c.property, c.source)
                            };
                            if inst_idx == list_instance {
                                continue;
                            }
                            let mut row_at = inst_idx;
                            let mut found_row_start = None;
                            while let Some(parent) = turn.state.instances[row_at as usize].parent {
                                if parent == list_instance {
                                    found_row_start = Some(row_at);
                                    break;
                                }
                                row_at = parent;
                            }
                            let Some(row_start) = found_row_start else {
                                outside_row = true;
                                break;
                            };
                            let t_idx = match last_row {
                                Some((prev, found)) if prev == row_start => found,
                                _ => {
                                    let found = match &by_start {
                                        Some(index) => index
                                            .binary_search_by_key(&row_start, |&(start, _)| start)
                                            .ok()
                                            .map(|pos| index[pos].1),
                                        None => tracked
                                            .binary_search_by_key(&row_start, |r| r.old_start)
                                            .ok(),
                                    };
                                    last_row = Some((row_start, found));
                                    found
                                }
                            };
                            let Some(t_idx) = t_idx else {
                                continue;
                            };
                            let row = &tracked[t_idx];
                            if row.dirty {
                                continue;
                            }
                            if field.is_none()
                                && let Source::Expression(expr) = source
                                && is_prev_field_neq(turn.doc, item_local, PropertyValue::Expression(expr), slot)
                                && prev_field_unchanged(
                                    in_place_list,
                                    has_move,
                                    &touched,
                                    old_range,
                                    new_list,
                                    row,
                                    turn.values(),
                                )?
                            {
                                continue;
                            }
                            let locals_range = turn.state.instances[inst_idx as usize].locals;
                            turn.state.reads.clear();
                            let eval_mark = turn.state.arena.mark();
                            let value = match source {
                                Source::Expression(expr) => {
                                    if row.cur_idx != row.old_idx {
                                        scope_buf.clear();
                                        scope_buf.extend_from_slice(
                                            locals_range
                                                .slice(&turn.state.locals)
                                                .ok_or(Error::InvalidReference)?,
                                        );
                                        if let Some(ord) = scope_buf.get_mut(row_ordinal) {
                                            *ord = Value::Int(row.cur_idx as i64);
                                        }
                                        turn.eval(expr, &scope_buf)?
                                    } else {
                                        turn.eval_scope(expr, &[], Some(locals_range))?
                                    }
                                }
                                Source::Binding(s) => {
                                    turn.state.reads.push(s);
                                    turn.state.slots[s.0 as usize]
                                }
                                Source::Fixed => return Err(Error::InvalidReference),
                            };
                            let prior = turn.state.properties[prop_idx].value;
                            let same =
                                changes::identical(turn.values(), prior, value, &mut remaining)
                                    == Some(true);
                            let reads_changed = turn
                                .state
                                .dependencies
                                .consumer(id)
                                .updated_reads(&mut turn.state.reads)
                                .is_some();
                            if same && !reads_changed {
                                turn.state.arena.rewind(eval_mark);
                            } else {
                                extra_rows.push(t_idx);
                            }
                        }
                        Ok(())
                    })();
                    turn.budget.swap_calls_with(&mut self.calls);
                    result
                }))
                .unwrap_or(Err(Error::PageFault));
                self.frame.slots[slot.0 as usize] = current;
                if let Err(error) = checked {
                    self.calls.clear();
                    rollback_in_place(&mut self.frame.arena, old_range, &undo);
                    self.frame.return_to(marks);
                    self.frame.moved = old_moved;
                    return Err(error);
                }
                if outside_row {
                    rollback_in_place(&mut self.frame.arena, old_range, &undo);
                    self.frame.return_to(marks);
                    self.frame.moved = old_moved;
                    return Ok(false);
                }
                for t_idx in extra_rows {
                    tracked[t_idx].dirty = true;
                }
            }
        }

        let update_list_prop =
            |instances: &[Instance], properties: &mut [EvaluatedProperty], list_inst: u32, value: Value| {
                let range = instances[list_inst as usize].properties;
                let start = range.start as usize;
                let end = start + range.count as usize;
                for prop in &mut properties[start..end] {
                    if prop.key == 39 {
                        prop.value = value;
                        break;
                    }
                }
            };

        let (pending_edit_hint, pending_touched_hint, same_len_range) =
            if !has_structural_ops && !has_move && new_len == old_len && !touched.is_empty() {
                let edits = edit_from_touched(new_len, &touched);
                let range = touched[0] as usize..*touched.last().unwrap() as usize + 1;
                (Some(edits), Some(touched), Some(range))
            } else if in_place_list && has_move {
                let e = Edit {
                    start: move_lo,
                    old_end: move_hi + 1,
                    new_end: move_hi + 1,
                };
                (Some((e, e)), None, None)
            } else if !removed_op
                && !has_move
                && new_len > old_len
                && min_insert_at >= old_len
            {
                let last_differs = if old_len == 0 {
                    true
                } else if let Value::List(new_r) = new_list {
                    let values = self.values();
                    let old_last = if in_place_list {
                        undo.iter()
                            .find_map(|&u| match u {
                                UndoOp::Replace { at, old } if at == old_len - 1 => Some(old),
                                _ => None,
                            })
                            .unwrap_or(values.list(old_range)?[old_len - 1])
                    } else {
                        values.list(old_range)?[old_len - 1]
                    };
                    let new_last = values.list(new_r)?[new_len - 1];
                    !same_item(values, old_last, new_last)?
                } else {
                    false
                };
                if last_differs {
                    if !replaced_any {
                        let e = Edit {
                            start: old_len,
                            old_end: old_len,
                            new_end: new_len,
                        };
                        (Some((e, e)), Some(touched), None)
                    } else if let (Some(&first_t), Some(&last_t)) = (touched.first(), touched.last())
                        && first_t > 0
                        && (last_t as usize) + 1 < old_len
                    {
                        let e = Edit {
                            start: old_len,
                            old_end: old_len,
                            new_end: new_len,
                        };
                        let cov = Edit {
                            start: first_t as usize,
                            old_end: old_len,
                            new_end: new_len,
                        };
                        (Some((e, cov)), Some(touched), None)
                    } else if in_place_list && let Some(&first_t) = touched.first() {
                        let e = Edit {
                            start: first_t as usize,
                            old_end: old_len,
                            new_end: new_len,
                        };
                        (Some((e, e)), Some(touched), None)
                    } else {
                        (None, None, None)
                    }
                } else {
                    (None, None, None)
                }
            } else {
                (None, None, None)
            };

        let patched_indices: Vec<usize> = tracked
            .iter()
            .enumerate()
            .filter_map(|(idx, r)| r.dirty.then_some(idx))
            .collect();

        let old_count = self.frame.instances.len();
        let old_next_identity = self.next_identity;
        let patched_old_ranges: Vec<Range<u32>> = patched_indices
            .iter()
            .map(|&idx| tracked[idx].old_start..tracked[idx].old_end)
            .collect();
        let mut new_ranges: Vec<Range<u32>> = Vec::with_capacity(patched_indices.len());
        let mut kept_new: Vec<Range<u32>> = Vec::new();
        let mut new_next_identity = self.next_identity;
        let mut recycled_ids = None;

        if !patched_indices.is_empty() {
            let inner_lists: HashMap<InstanceId, rows::List> = match self.frame.lists.len() {
                1 => HashMap::new(),
                _ => {
                    let inner = self.frame.lists.iter().filter(|(id, _)| **id != list_id);
                    inner.map(|(&id, list)| (id, list.clone())).collect()
                }
            };
            let inner_windows = inner_lists.iter().map(|(&id, list)| (id, list.window.carried(list.count, list.items)));
            let inner_windows = inner_windows.collect();
            let ids = Identities::resume_ranges(
                self.next_identity,
                &self.frame.instances,
                &patched_old_ranges,
                self.values(),
                self.identities.take(),
            )?;
            let leaving: usize = patched_old_ranges.iter().map(|r| r.len()).sum();
            let owner = self.frame.instances[list_instance as usize];
            let node = *self
                .document
                .tree
                .node(owner.node)
                .ok_or(Error::InvalidReference)?;
            let mut scope = owner
                .locals
                .slice(&self.frame.locals)
                .ok_or(Error::InvalidReference)?
                .to_vec();
            let mut depth = 0;
            let mut above = owner.parent;
            while let Some(p) = above {
                let instance = &self.frame.instances[p as usize];
                depth += usize::from(instance.row_index.is_none());
                above = instance.parent;
            }

            self.frame.slots[slot.0 as usize] = new_slot_val;
            self.frame.leaving = leaving;
            let mut build_budget = Budget::for_trust(self.trust);
            build_budget.swap_calls_with(&mut self.calls);

            let row_reads = self.document.row_reads();
            let written_slot_bit = patched_reads::slot_bit(slot);
            let motion_overridden = row_reads
                .motion_math_fns
                .iter()
                .any(|&f| !self.hosts.is_standard_pure_math(&self.document, f));
            let item_local = node.locals;

            let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut patched_buf = patched_reads::PatchedRow::new(
                    0,
                    0,
                    written_slot_bit,
                    motion_overridden,
                    std::mem::take(&mut kept_new),
                );
                let (next_id, recycled, res) = {
                    let mut patched_slot = Some(&mut patched_buf);
                    let mut turn = Turn {
                        ids,
                        windows: inner_windows,
                        budget: build_budget,
                        animation_ms: 0,
                        action_steps: 0,
                        handler_depth: 0,
                        exclusive: None,
                        prior: None,
                        target: None,
                        observed: None,
                        before: None,
                        patched: None,
                        doc: &self.document,
                        hosts: &self.hosts,
                        trust: self.trust,
                        state: &mut self.frame,
                    };
                    let res = (|| -> Result<()> {
                        for &t_idx in &patched_indices {
                            let start = turn.state.instances.len() as u32;
                            let row_meta = &tracked[t_idx];
                            let before_item = turn.state.instances[row_meta.old_start as usize]
                                .locals
                                .slice(&turn.state.locals)
                                .and_then(|s| s.get(item_local as usize).copied());
                            let after_item = if let Value::List(new_range) = new_list {
                                turn.values()
                                    .list(new_range)
                                    .ok()
                                    .and_then(|s| s.get(row_meta.cur_idx).copied())
                            } else {
                                None
                            };
                            let ord_shifted = row_meta.cur_idx != row_meta.old_idx;
                            let can_patch = item_local < 64 && (!ord_shifted || item_local < 63);
                            if can_patch
                                && let (Some(before_item), Some(after_item)) =
                                    (before_item, after_item)
                                && let Some(buf) = patched_slot.as_deref_mut()
                            {
                                buf.reset(
                                    row_meta.old_start,
                                    row_meta.old_end,
                                    written_slot_bit,
                                );
                                if let Some((any_diff, ws, wl)) =
                                    patched_reads::diff_record_fields_into(
                                        row_reads,
                                        turn.values(),
                                        before_item,
                                        after_item,
                                        buf,
                                    )?
                                {
                                    if any_diff {
                                        buf.set_field(item_local as usize, (ws, wl));
                                    }
                                    if ord_shifted {
                                        buf.set_whole(item_local as usize + 1);
                                    }
                                    turn.patched = patched_slot.take().map(|b| (row_reads, b));
                                }
                            }
                            let row_res = turn.add_rows(
                                list_instance,
                                node,
                                new_list,
                                &mut scope,
                                depth,
                                std::iter::once(row_meta.cur_idx as u32),
                            );
                            if let Some((_, buf)) = turn.patched.take() {
                                patched_slot = Some(buf);
                            }
                            row_res?;
                            new_ranges.push(start..turn.state.instances.len() as u32);
                        }
                        turn.budget.check_time()?;
                        Ok(())
                    })();
                    turn.budget.swap_calls_with(&mut self.calls);
                    let next_id = turn.ids.next();
                    let recycled = turn.ids.recycle();
                    (next_id, recycled, res)
                };
                kept_new = patched_buf.kept_new;
                res.map(|()| (next_id, recycled))
            }))
            .unwrap_or(Err(Error::PageFault));
            self.frame.leaving = 0;

            match built {
                Ok((next_id, recycled)) => {
                    new_next_identity = next_id;
                    recycled_ids = Some(recycled);
                }
                Err(error) => {
                    self.calls.clear();
                    self.frame.slots[slot.0 as usize] = current;
                    rollback_in_place(&mut self.frame.arena, old_range, &undo);
                    self.frame.return_to(marks);
                    self.frame.lists.extend(inner_lists);
                    self.frame.moved = old_moved;
                    return Err(error);
                }
            }

            if !self.frame.watches.is_empty()
                || !self.frame.views.is_empty()
                || !self.frame.orders.is_empty()
                || self.frame.lists.len() != old_lists_len
            {
                if let Some(recycled) = recycled_ids {
                    self.identities.set(recycled);
                }
                self.frame.slots[slot.0 as usize] = current;
                rollback_in_place(&mut self.frame.arena, old_range, &undo);
                self.frame.return_to(marks);
                self.frame.lists.extend(inner_lists);
                self.frame.moved = old_moved;
                return Ok(false);
            }
            self.frame.keep_seen(&inner_lists, None, &self.document.constants)?;
        }

        self.frame.slots[slot.0 as usize] = new_slot_val;
        self.frame.list_nodes.remove(&slot);

        for row in &tracked {
            if !row.dirty && row.cur_idx != row.old_idx {
                self.frame.instances[row.old_start as usize].row_index = Some(row.cur_idx as u32);
                for inst in &self.frame.instances[row.old_start as usize..row.old_end as usize] {
                    if inst.locals.count as usize > row_ordinal {
                        self.frame.locals[inst.locals.start as usize + row_ordinal] =
                            Value::Int(row.cur_idx as i64);
                    }
                }
            }
        }

        let new_window = if tracked.is_empty() {
            let start = self.frame.lists[&list_id]
                .window
                .range
                .start
                .min(new_len as u32);
            rows::Window {
                range: start..start,
                ..rows::Window::default()
            }
        } else {
            rows::Window::of(tracked.iter().map(|r| r.cur_idx as u32).collect())
        };

        let mut same_shape = Vec::with_capacity(patched_indices.len());
        let mut all_same_shape = true;
        for (&t_idx, new_r) in patched_indices.iter().zip(&new_ranges) {
            let old_r = tracked[t_idx].old_start..tracked[t_idx].old_end;
            let old_len_r = (old_r.end - old_r.start) as usize;
            let new_len_r = (new_r.end - new_r.start) as usize;
            let mut row_same = old_len_r == new_len_r;
            if row_same {
                for off in 0..old_len_r {
                    let old_i = &self.frame.instances[old_r.start as usize + off];
                    let new_i = &self.frame.instances[new_r.start as usize + off];
                    let same_parent = if off == 0 {
                        old_i.parent == new_i.parent
                    } else {
                        old_i.parent.map(|p| p - old_r.start)
                            == new_i.parent.map(|p| p - new_r.start)
                    };
                    if old_i.identity != new_i.identity
                        || old_i.node != new_i.node
                        || old_i.kind != new_i.kind
                        || old_i.properties.count != new_i.properties.count
                        || old_i.locals.count != new_i.locals.count
                        || !same_parent
                    {
                        row_same = false;
                        break;
                    }
                }
            }
            all_same_shape &= row_same;
            same_shape.push(row_same);
        }

        if !removed_realized && !reordered && all_same_shape {
            let mut remaining = crate::values::STRING_BYTES;
            let mut dirty = Vec::new();
            if !patched_indices.is_empty() {
                if self.frame.dependencies.len() > marks.consumers || patched_old_ranges.iter().any(|range| {
                    let span = prop_span(&self.frame.instances, range);
                    !span.is_empty() && !self.frame.dependencies.within(span).is_empty()
                }) {
                    let instances = &self.frame.instances;
                    let old_consumers = marks.consumers;
                    self.frame.dependencies.remap(|index, inst, prop| {
                        if index < old_consumers {
                            return patched_range(&patched_old_ranges, inst).is_none().then_some((inst, prop));
                        }
                        let at = patched_range(&new_ranges, inst)?;
                        let old_inst = patched_old_ranges[at].start + (inst - new_ranges[at].start);
                        let old_start = instances[old_inst as usize].properties.start as usize;
                        let new_start = instances[inst as usize].properties.start as usize;
                        Some((old_inst, old_start + (prop - new_start)))
                    });
                }
                let mut kept_cursor = 0usize;
                for (&t_idx, new_r) in patched_indices.iter().zip(&new_ranges) {
                    let old_r = tracked[t_idx].old_start..tracked[t_idx].old_end;
                    self.frame.instances[old_r.start as usize].row_index =
                        Some(tracked[t_idx].cur_idx as u32);
                    overwrite_same_shape_row(
                        &mut self.frame,
                        &self.document.constants,
                        &old_r,
                        new_r,
                        &kept_new,
                        &mut kept_cursor,
                        &mut remaining,
                        &mut dirty,
                    );
                }
                self.frame.instances.truncate(old_count);
                self.frame.properties.truncate(marks.properties);
                self.frame.locals.truncate(marks.locals);
            }
            if !in_place_list || new_list != old_list_val {
                update_list_prop(&self.frame.instances, &mut self.frame.properties, list_instance, new_list);
            }
            self.frame.kept.clear();
            for row in &tracked {
                if !row.dirty {
                    let len = (row.old_end - row.old_start) as usize;
                    if len > 1 {
                        let start = row.old_start as usize + 1;
                        let lists = self.frame.instances[row.old_start as usize..row.old_end as usize]
                            .iter()
                            .any(|i| i.kind == 16);
                        self.frame.kept.push(Kept {
                            start,
                            from: start,
                            count: len - 1,
                            lists,
                        });
                    }
                }
            }
            if follows {
                self.frame.moved.put_places(slot, field, moved_places);
            } else {
                self.frame.moved.replace(slot);
            }
            let edited_in_place = self
                .frame
                .is_edited_in_place(&self.document.constants, new_list)?;
            if let Some(list) = self.frame.lists.get_mut(&list_id) {
                list.window = new_window;
                record_list_edit(
                    list,
                    old_list_val,
                    new_list,
                    old_len as u32,
                    new_len as u32,
                    in_place_list,
                    pending_edit_hint,
                    pending_touched_hint,
                    same_len_range,
                    edited_in_place,
                );
            }
            self.list_patch_base = patch_base;
            if new_len != old_len || shifted_any || patch_base < self.revision {
                self.frame.rearranged = Some(Rearranged {
                    before: old_count as u32,
                    order: vec![0..old_count as u32],
                    lists: vec![list_id],
                    dirty: dirty.clone(),
                    reused_in_fresh: false,
                    from_list_ops: true,
                });
                self.frame.changed = None;
                self.frame.altered = Some(dirty);
            } else {
                self.frame.paint_only = false;
                self.frame.changed = Some(dirty);
                self.frame.altered = None;
                self.frame.rearranged = None;
            }
            self.frame.reused.clear();
            self.frame.local_plan = None;
            self.next_identity = new_next_identity;
            if let Some(recycled) = recycled_ids {
                self.identities.set(recycled);
            }
            if !self.projecting {
                self.frame.effects.clear();
                self.frame.animation_ms = 0;
            }
            if in_place_list {
                self.frame.arena.note_old_list_mutated(old_range, self.settled.mark());
            }
            let resources = self.row_resource_base;
            let keeps_resources = patched_indices.is_empty() && !shifted_any
                && frame_quiet && exclusive_list && !aliased_slot
                && self.frame.focused.is_none() && !self.has_pending_changes();
            self.commit_list_revision(slot, revision, field, &applied_ops);
            if keeps_resources {
                self.row_resource_base = resources;
            }
            return Ok(true);
        }

        let mut remaining = crate::values::STRING_BYTES;
        let mut can_diff = true;
        let mut in_place_dirty: Vec<u32> = Vec::new();
        let mut raw_altered: Vec<u32> = Vec::new();
        let mut rebuilt_map: Vec<Option<Range<u32>>> = vec![None; tracked.len()];
        let mut any_rebuilt_in_order = false;

        let mut kept_cursor = 0usize;
        for (p_idx, (&t_idx, new_r)) in patched_indices.iter().zip(&new_ranges).enumerate() {
            let old_r = tracked[t_idx].old_start..tracked[t_idx].old_end;
            if same_shape[p_idx] {
                let old_span = prop_span(&self.frame.instances, &old_r);
                let new_span = prop_span(&self.frame.instances, new_r);
                let old_free = old_span.is_empty()
                    || self.frame.dependencies.within(old_span).is_empty();
                let new_free = new_span.is_empty()
                    || self.frame.dependencies.within(new_span).is_empty();
                if old_free && new_free {
                    self.frame.instances[old_r.start as usize].row_index =
                        Some(tracked[t_idx].cur_idx as u32);
                    overwrite_same_shape_row(
                        &mut self.frame,
                        &self.document.constants,
                        &old_r,
                        new_r,
                        &kept_new,
                        &mut kept_cursor,
                        &mut remaining,
                        &mut in_place_dirty,
                    );
                    continue;
                }
            }
            rebuilt_map[t_idx] = Some(new_r.clone());
            any_rebuilt_in_order = true;
            let new_len_r = (new_r.end - new_r.start) as usize;
            let values = self.values();
            for off in 0..new_len_r {
                let new_idx = new_r.start + off as u32;
                while kept_cursor < kept_new.len() && kept_new[kept_cursor].end <= new_idx {
                    kept_cursor += 1;
                }
                if kept_cursor < kept_new.len() && kept_new[kept_cursor].contains(&new_idx) {
                    continue;
                }
                let new_i = &self.frame.instances[new_idx as usize];
                if new_i.identity.0 >= old_next_identity {
                    continue;
                }
                let Some(old_i) = self.frame.instances[old_r.start as usize..old_r.end as usize]
                    .iter()
                    .find(|o| o.identity == new_i.identity)
                else {
                    can_diff = false;
                    raw_altered.push(new_r.start + off as u32);
                    continue;
                };
                if old_i.node != new_i.node
                    || old_i.kind != new_i.kind
                    || old_i.properties.count != new_i.properties.count
                {
                    can_diff = false;
                    raw_altered.push(new_r.start + off as u32);
                    continue;
                }
                if new_i.properties.count == 0 {
                    continue;
                }
                let (Some(a), Some(b)) = (
                    new_i.properties.slice(&self.frame.properties),
                    old_i.properties.slice(&self.frame.properties),
                ) else {
                    can_diff = false;
                    raw_altered.push(new_r.start + off as u32);
                    continue;
                };
                if !a
                    .iter()
                    .zip(b)
                    .all(|(x, y)| changes::same_property(values, x, y, &mut remaining))
                {
                    raw_altered.push(new_r.start + off as u32);
                }
            }
        }

        let mut order: Vec<Range<u32>> = Vec::with_capacity(tracked.len() + 2);
        push_order(&mut order, 0..list_rows_start, old_count as u32);
        for (t_idx, row) in tracked.iter().enumerate() {
            if let Some(ref new_r) = rebuilt_map[t_idx] {
                push_order(&mut order, new_r.clone(), old_count as u32);
            } else {
                push_order(&mut order, row.old_start..row.old_end, old_count as u32);
            }
        }
        push_order(&mut order, list_rows_end..old_count as u32, old_count as u32);

        let new_count: usize = order.iter().map(|r| (r.end - r.start) as usize).sum();
        let moved_map = self.frame.arrange(&order, new_count);
        if (!in_place_list || new_list != old_list_val)
            && let Some(new_list_inst) = moved_map.place(list_instance)
        {
            update_list_prop(&self.frame.instances, &mut self.frame.properties, new_list_inst, new_list);
        }

        self.frame.kept.clear();
        for row in &tracked {
            if !row.dirty {
                let len = (row.old_end - row.old_start) as usize;
                if len > 1
                    && let Some(new_start) = moved_map.place(row.old_start)
                {
                    let start = new_start as usize + 1;
                    let lists = self.frame.instances[new_start as usize..new_start as usize + len]
                        .iter()
                        .any(|i| i.kind == 16);
                    self.frame.kept.push(Kept {
                        start,
                        from: row.old_start as usize + 1,
                        count: len - 1,
                        lists,
                    });
                }
            }
        }

        if follows {
            self.frame.moved.put_places(slot, field, moved_places);
        } else {
            self.frame.moved.replace(slot);
        }
        let edited_in_place = self
            .frame
            .is_edited_in_place(&self.document.constants, new_list)?;
        if let Some(list) = self.frame.lists.get_mut(&list_id) {
            list.window = new_window;
            record_list_edit(
                list,
                old_list_val,
                new_list,
                old_len as u32,
                new_len as u32,
                in_place_list,
                pending_edit_hint,
                pending_touched_hint,
                same_len_range,
                edited_in_place,
            );
        }

        let mut mapped_dirty: Vec<u32> = in_place_dirty
            .into_iter()
            .chain(raw_altered)
            .filter_map(|idx| moved_map.place(idx))
            .collect();
        mapped_dirty.sort_unstable();
        mapped_dirty.dedup();

        self.list_patch_base = patch_base;
        self.frame.rearranged = Some(Rearranged {
            before: old_count as u32,
            order,
            lists: vec![list_id],
            dirty: mapped_dirty.clone(),
            reused_in_fresh: any_rebuilt_in_order,
            from_list_ops: true,
        });
        self.frame.reused.clear();
        self.frame.local_plan = None;
        self.frame.changed = None;
        self.frame.altered = if can_diff { Some(mapped_dirty) } else { None };
        self.next_identity = new_next_identity;
        if let Some(recycled) = recycled_ids {
            self.identities.set(recycled);
        }
        if !self.projecting {
            self.frame.effects.clear();
            self.frame.animation_ms = 0;
        }
        if in_place_list {
            self.frame.arena.note_old_list_mutated(old_range, self.settled.mark());
        }
        self.commit_list_revision(slot, revision, field, &applied_ops);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::box_model::Size;
    use crate::layout::engine::TextAnswer;
    use crate::layout::page::{PageLayout, TextHost, TextItem};
    use crate::layout::tree::Kind;

    struct Cells;
    impl TextHost for Cells {
        fn text(&mut self, item: TextItem<'_>, _: f64) -> TextAnswer {
            TextAnswer {
                size: Size {
                    width: item.text.len() as f64 * 8.0,
                    height: 16.0,
                },
                reusable: true,
            }
        }
        fn image(&mut self, _: &str) -> Size {
            Size::default()
        }
    }

    fn dump_session(session: &Session<'_>) -> Vec<(InstanceId, NodeId, u8, Option<u32>, Option<u32>, Vec<(u16, String)>)> {
        let values = session.values();
        session
            .instances()
            .iter()
            .map(|i| {
                let props = i
                    .properties
                    .slice(session.properties())
                    .unwrap()
                    .iter()
                    .map(|p| {
                        let rendered = match p.value {
                            Value::String(s) => format!("S:{:?}", values.string(s).unwrap()),
                            Value::List(range) => format!("L:{}", range.count),
                            other => format!("{other:?}"),
                        };
                        (p.key, rendered)
                    })
                    .collect();
                (i.identity, i.node, i.kind, i.parent, i.row_index, props)
            })
            .collect()
    }

    fn list_doc(cross_row: bool) -> Document<'static> {
        use crate::binary::{Constants, StateSlot};
        use crate::document::{Instruction, Program};
        let r = |start: u32, count: u32| TableRange { start, count };
        let constants = Constants::from_strings(vec![
            "items", "id", "text", "flag", "group", "badge", "day",
        ]);
        let mut instructions = Vec::new();
        let mut expressions = Vec::new();
        let mut push_expr = |code: Vec<Instruction>| -> ExprId {
            let start = instructions.len() as u32;
            let len = code.len() as u32;
            instructions.extend(code);
            let id = ExprId(expressions.len() as u32);
            expressions.push(r(start, len));
            id
        };
        let e_items = push_expr(vec![Instruction::Slot(SlotId(0))]);
        let e_key = push_expr(vec![Instruction::Local(0), Instruction::Field(StringId(1))]);
        let e_text = push_expr(vec![Instruction::Local(0), Instruction::Field(StringId(2))]);
        let e_flag = push_expr(vec![Instruction::Local(0), Instruction::Field(StringId(3))]);
        let e_cross = push_expr(vec![
            Instruction::Local(1),
            Instruction::JumpIfFalse(12),
            Instruction::Local(0),
            Instruction::Field(StringId(4)),
            Instruction::Slot(SlotId(0)),
            Instruction::Local(1),
            Instruction::Push(Value::Int(1)),
            Instruction::Binary(1),
            Instruction::Index,
            Instruction::Field(StringId(4)),
            Instruction::Binary(1),
            Instruction::Jump(13),
            Instruction::Push(Value::Bool(true)),
        ]);

        let mut properties = Vec::new();
        let mut children = Vec::new();
        let mut nodes = Vec::new();
        let mut add_node = |kind: u8, locals: u8, props: &[Property], kids: &[NodeId]| -> NodeId {
            let p_start = properties.len() as u32;
            properties.extend_from_slice(props);
            let c_start = children.len() as u32;
            children.extend_from_slice(kids);
            let id = NodeId(nodes.len() as u32);
            nodes.push(Node {
                kind,
                locals,
                properties: r(p_start, props.len() as u32),
                children: r(c_start, kids.len() as u32),
            });
            id
        };
        let text_node = add_node(
            4,
            2,
            &[Property { key: 26, value: PropertyValue::Expression(e_text) }],
            &[],
        );
        let badge_text = add_node(
            4,
            2,
            &[Property { key: 26, value: PropertyValue::Constant(Value::String(StringId(5))) }],
            &[],
        );
        let cond_badge = add_node(
            15,
            2,
            &[Property { key: 38, value: PropertyValue::Expression(e_flag) }],
            &[badge_text],
        );
        let mut row_kids = vec![text_node, cond_badge];
        if cross_row {
            let day_text = add_node(
                4,
                2,
                &[Property { key: 26, value: PropertyValue::Constant(Value::String(StringId(6))) }],
                &[],
            );
            let cond_day = add_node(
                15,
                2,
                &[Property { key: 38, value: PropertyValue::Expression(e_cross) }],
                &[day_text],
            );
            row_kids.push(cond_day);
        }
        let row_box = add_node(
            1,
            2,
            &[Property { key: 11, value: PropertyValue::Constant(Value::Int(40)) }],
            &row_kids,
        );
        let foreach = add_node(
            16,
            0,
            &[
                Property { key: 39, value: PropertyValue::Expression(e_items) },
                Property { key: 40, value: PropertyValue::Expression(e_key) },
            ],
            &[row_box],
        );
        let list = add_node(13, 0, &[], &[foreach]);
        let scroll = add_node(12, 0, &[], &[list]);

        Document {
            title: StringId(0),
            slots: vec![StateSlot {
                name: StringId(0),
                initial: Value::Null,
            }],
            functions: Vec::new(),
            constants,
            program: Program {
                expressions,
                instructions,
                ..Default::default()
            },
            tree: NodeTable {
                nodes,
                children,
                properties,
            },
            sources: Vec::new(),
            handlers: Vec::new(),
            root: scroll,
            meta: Default::default(),
        }
    }

    #[test]
    fn patched_ranges_match_a_walk_across_gaps_and_adjacent_rows() {
        let ranges = [4..8, 8..10, 13..16, 20..21, 21..25, u32::MAX - 2..u32::MAX];
        for count in 0..=ranges.len() {
            let patches = &ranges[..count];
            for instance in (0..32).chain(u32::MAX - 3..=u32::MAX) {
                let found = patches.iter().position(|range| range.contains(&instance));
                assert_eq!(patched_range(patches, instance), found);
            }
        }
    }

    #[test]
    fn a_cached_slot_read_cannot_hide_a_bad_reference_in_a_cycle() {
        let mut doc = list_doc(false);
        let list = NodeId(
            doc.tree
                .nodes
                .iter()
                .position(|node| node.kind == 16)
                .unwrap() as u32,
        );
        let start = doc.program.instructions.len() as u32;
        doc.program.instructions.extend([
            Instruction::Apply(ExprId(99), 0),
            Instruction::Apply(ExprId(3), 0),
            Instruction::Apply(ExprId(0), 0),
            Instruction::Apply(ExprId(2), 0),
        ]);
        doc.program.expressions[2] = TableRange { start, count: 2 };
        doc.program.expressions[3] = TableRange {
            start: start + 2,
            count: 2,
        };
        assert!(matches!(
            analyze_slot_use(&doc, list, SlotId(0), None),
            Err(Error::InvalidReference)
        ));
    }

    #[test]
    fn a_partial_walk_does_not_decide_reads_for_other_roots() {
        let mut doc = list_doc(false);
        doc.program.instructions = vec![
            Instruction::Apply(ExprId(1), 0),
            Instruction::Each(0, ExprId(2), 0),
            Instruction::Slot(SlotId(0)),
            Instruction::Apply(ExprId(0), 0),
            Instruction::Slot(SlotId(1)),
            Instruction::Apply(ExprId(3), 0),
            Instruction::Apply(ExprId(5), 0),
        ];
        doc.program.expressions = vec![
            TableRange { start: 0, count: 2 },
            TableRange { start: 2, count: 1 },
            TableRange { start: 3, count: 1 },
            TableRange { start: 4, count: 2 },
            TableRange { start: 6, count: 1 },
        ];
        let mut reads = SlotReads::new(&doc, SlotId(0));
        assert!(reads.expression(ExprId(0)).unwrap());
        assert!(reads.expression(ExprId(2)).unwrap());
        assert!(!reads.expression(ExprId(3)).unwrap());
        assert!(reads.property(PropertyValue::Binding(SlotId(0))).unwrap());
        assert!(!reads.property(PropertyValue::Binding(SlotId(1))).unwrap());
        for _ in 0..2 {
            assert_eq!(reads.expression(ExprId(4)), Err(Error::InvalidReference));
        }
        let mut other = SlotReads::new(&doc, SlotId(1));
        assert!(!other.expression(ExprId(0)).unwrap());
        assert!(other.expression(ExprId(3)).unwrap());
    }

    #[test]
    fn first_list_edit_checks_shared_expressions_once() {
        let mut doc = list_doc(false);
        let list = NodeId(
            doc.tree
                .nodes
                .iter()
                .position(|node| node.kind == 16)
                .unwrap() as u32,
        );
        let text = doc.tree.properties[0];
        let start = doc.tree.properties.len() as u32;
        doc.tree.properties.extend([text; 128]);
        doc.tree.nodes[0].properties = TableRange { start, count: 128 };
        doc.program
            .operations
            .extend((0..32).map(|_| ActionOp::Bind(ExprId(2))));
        SLOT_VISITS.set(0);
        let usage = analyze_slot_use(&doc, list, SlotId(0), None).unwrap();
        assert!(matches!(
            usage,
            SlotUse::OnlyList {
                exclusive_list: true,
                ..
            }
        ));
        assert_eq!(SLOT_VISITS.get(), 3);

        doc.program.operations.push(ActionOp::Bind(ExprId(0)));
        let usage = analyze_slot_use(&doc, list, SlotId(0), None).unwrap();
        assert!(matches!(
            usage,
            SlotUse::OnlyList {
                exclusive_list: false,
                ..
            }
        ));
    }

    #[test]
    fn changed_ordinals_reach_actions_in_nested_blocks_and_continuations() {
        use crate::document::{Action, Continuation};
        let mut doc = list_doc(false);
        let span = |start| TableRange { start, count: 1 };
        let root = ActionId(0);
        let next = ActionId(1);
        doc.program.actions.extend([root, next].map(|id| Action { ops: span(id.0), exclusive: false }));
        let site = Continuation {
            timeout: None, result_local: None, resume: Some(root), error_local: None, on_error: Some(next),
        };
        doc.program.operations = vec![
            ActionOp::AwaitGroup(false, TableRange::default(), site),
            ActionOp::Animate(0, span(2)),
            ActionOp::If(ExprId(2), span(3), span(4)),
            ActionOp::Jump(root),
            ActionOp::Bind(ExprId(2)),
        ];
        assert!(!action_reads_index(&doc, root, 1).unwrap());
        doc.program.operations[4] = ActionOp::Bind(ExprId(4));
        assert!(action_reads_index(&doc, root, 1).unwrap());
        assert!(!action_reads_index(&doc, root, 2).unwrap());
        doc.program.operations[4] = ActionOp::SetLocal(2, ExprId(2));
        assert!(action_reads_index(&doc, root, 2).unwrap());
    }

    fn run_equivalence(cross_row: bool) {
        let viewport = Size { width: 300.0, height: 240.0 };
        let count = 60usize;
        let labels: Vec<String> = (0..count).map(|i| format!("row-{i}")).collect();
        let initial_records: Vec<[(&str, Input<'_>); 4]> = (0..count)
            .map(|i| {
                [
                    ("id", Input::Int(i as i64)),
                    ("text", Input::Text(&labels[i])),
                    ("flag", Input::Bool(i % 2 == 0)),
                    ("group", Input::Int((i / 5) as i64)),
                ]
            })
            .collect();
        let initial_inputs: Vec<Input<'_>> = initial_records
            .iter()
            .map(|fields| Input::Record(fields))
            .collect();
        let initial = [(SlotId(0), Input::List(&initial_inputs))];
        let mut fast = Session::open_with_host(list_doc(cross_row), Trust::App, &initial, &[]).unwrap();
        let mut full = Session::open_with_host(list_doc(cross_row), Trust::App, &initial, &[]).unwrap();
        let mut fast_page = PageLayout::default();
        let mut full_page = PageLayout::default();
        fast_page.layout.scale = 2.0;
        full_page.layout.scale = 2.0;
        fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
        full_page.show(&mut full, &mut Cells, viewport).unwrap();

        let mut seed = if cross_row { 0xabcd_ef01_2345_6789_u64 } else { 0x1234_5678_9abc_def0_u64 };
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };

        for step in 0..80 {
            let mode = next() % 5;
            match mode {
                0 | 1 => {
                    let i1 = if mode == 0 {
                        (next() as usize) % 12
                    } else {
                        count - 15 + ((next() as usize) % 15)
                    };
                    let i2 = (i1 + 2).min(count - 1);
                    let text1 = format!("msg-{step}-{i1}");
                    let text2 = format!("alt-{step}-{i2}");
                    let fields1 = [
                        ("text", Input::Text(&text1)),
                        ("flag", Input::Bool(step % 2 == 0)),
                        ("group", Input::Int(((i1 / 5) + usize::from(step % 7 == 0)) as i64)),
                    ];
                    let fields2 = [
                        ("text", Input::Text(&text2)),
                        ("flag", Input::Bool(step % 3 == 0)),
                    ];
                    let ops = [
                        ListOp::Patch { key: Input::Int(i1 as i64), fields: &fields1, at: Some(i1) },
                        ListOp::Patch { key: Input::Int(i2 as i64), fields: &fields2, at: Some(i2) },
                    ];
                    let ev = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ops };
                    fast.step(&[ev.clone()]).unwrap();
                    full.step(&[ev, Event::Refresh]).unwrap();
                }
                2 => {
                    let i = (next() as usize) % 12;
                    let title = format!("splice-{step}");
                    let fields = [
                        ("id", Input::Int(i as i64)),
                        ("text", Input::Text(&title)),
                        ("flag", Input::Bool(step % 2 == 1)),
                        ("group", Input::Int((i / 5) as i64)),
                    ];
                    let recs = [Input::Record(&fields)];
                    let ops = [ListOp::Splice { at: i, count: 1, records: &recs }];
                    let ev = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ops };
                    fast.step(&[ev.clone()]).unwrap();
                    full.step(&[ev, Event::Refresh]).unwrap();
                }
                3 => {
                    let i = (next() as usize) % 10;
                    let title = format!("update-{step}");
                    let fields = [
                        ("id", Input::Int(i as i64)),
                        ("text", Input::Text(&title)),
                        ("flag", Input::Bool(step % 3 == 1)),
                        ("group", Input::Int((i / 5) as i64)),
                    ];
                    let ops = [ListOp::Update { key: Input::Int(i as i64), record: Input::Record(&fields), at: Some(i) }];
                    let ev = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ops };
                    fast.step(&[ev.clone()]).unwrap();
                    full.step(&[ev, Event::Refresh]).unwrap();
                }
                _ => {
                    let scroll_of = |page: &PageLayout, session: &Session<'_>| {
                        (0..session.instances().len())
                            .map(|at| page.element(at).unwrap())
                            .find(|&e| page.layout.tree.n(e).kind == Kind::Scroll)
                            .unwrap()
                    };
                    let delta = if step % 2 == 0 { 120.0 } else { -60.0 };
                    let fs = scroll_of(&fast_page, &fast);
                    let us = scroll_of(&full_page, &full);
                    fast_page.follow_scroll(fs, delta);
                    full_page.follow_scroll(us, delta);
                }
            }
            fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
            full_page.show(&mut full, &mut Cells, viewport).unwrap();
            assert_eq!(dump_session(&fast), dump_session(&full), "cross_row={cross_row} step {step} mode {mode}");
            let frames = |page: &PageLayout, session: &Session<'_>| -> Vec<_> {
                (0..session.instances().len())
                    .map(|at| page.layout.tree.n(page.element(at).unwrap()).frame)
                    .collect()
            };
            assert_eq!(frames(&fast_page, &fast), frames(&full_page, &full), "frames cross_row={cross_row} step {step} mode {mode}");
        }
    }

    #[test]
    fn offscreen_list_edits_keep_row_resources_until_a_realized_row_changes() {
        let records: Vec<_> = (0..100).map(|i| [
            ("id", Input::Int(i)),
            ("text", Input::Text("old")),
            ("flag", Input::Bool(false)),
            ("group", Input::Int(i / 10)),
        ]).collect();
        let rows: Vec<_> = records.iter().map(|fields| Input::Record(fields)).collect();
        let mut session = Session::open_with_host(list_doc(false), Trust::App,
            &[(SlotId(0), Input::List(&rows))], &[]).unwrap();
        let id = session.instances().iter().find(|i| session.lazy_rows(i.identity).is_some()).unwrap().identity;
        session.step(&[Event::Rows(id, 10..20)]).unwrap();
        let first = session.revision();
        let fields = [("text", Input::Text("new"))];
        let appended = [("id", Input::Int(100)), ("text", Input::Text("arrival"))];
        let patch = |i| ListOp::Patch { key: Input::Int(i), at: Some(i as usize), fields: &fields };
        fn edits(session: &mut Session<'_>, ops: &[ListOp<'_>]) {
            session.step(&[Event::ListOps { slot: SlotId(0), field: None, generation: None, ops }]).unwrap();
        }
        edits(&mut session, &[patch(80)]);
        assert!(session.revision() > first);
        assert!(session.row_resources_follow(first));
        edits(&mut session, &[ListOp::Insert { at: 100, record: Input::Record(&appended) }]);
        assert_eq!(session.lazy_rows(id).unwrap().0, 101);
        assert!(session.row_resources_follow(first));
        session.step(&[Event::Rows(id, 11..21)]).unwrap();
        assert!(session.row_resources_follow(first));
        let before = session.revision();
        edits(&mut session, &[patch(11)]);
        assert!(!session.row_resources_follow(before));
        assert!(!session.row_resources_follow(first));
        assert!(session.row_resources_follow(session.revision()));
        session.step(&[Event::Rows(id, 80..81)]).unwrap();
        assert!(dump_session(&session).iter().any(|row| row.5.iter().any(|(_, v)| v == "S:\"new\"")));
        let before = session.revision();
        edits(&mut session, &[ListOp::Remove { key: Input::Int(0), at: Some(0) }]);
        assert!(!session.row_resources_follow(before), "shifted ordinals must break reuse");
        let before = session.revision();
        session.step(&[Event::Set(SlotId(0), Input::List(&rows))]).unwrap();
        assert!(!session.row_resources_follow(before));
    }

    #[test]
    fn an_offscreen_predecessor_that_changes_a_realized_header_breaks_resource_reuse() {
        let records: Vec<_> = (0..100).map(|i| [
            ("id", Input::Int(i)),
            ("text", Input::Text("old")),
            ("flag", Input::Bool(false)),
            ("group", Input::Int(i / 10)),
        ]).collect();
        let rows: Vec<_> = records.iter().map(|fields| Input::Record(fields)).collect();
        let mut session = Session::open_with_host(list_doc(true), Trust::App,
            &[(SlotId(0), Input::List(&rows))], &[]).unwrap();
        let id = session.instances().iter().find(|i| session.lazy_rows(i.identity).is_some()).unwrap().identity;
        session.step(&[Event::Rows(id, 10..20)]).unwrap();
        let before = session.revision();
        let fields = [("group", Input::Int(1))];
        let ops = [ListOp::Patch { key: Input::Int(9), at: Some(9), fields: &fields }];
        session.step(&[Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ops }]).unwrap();
        assert!(session.revision() > before);
        assert!(!session.row_resources_follow(before));
    }

    #[test]
    fn in_place_list_ops_match_full_rebuild_across_patches_splices_and_scrolls() {
        run_equivalence(false);
        run_equivalence(true);
    }

    #[test]
    fn young_gen_in_place_mutation_survives_sweep_and_handles_rollback() {
        let viewport = Size { width: 300.0, height: 240.0 };
        let labels: Vec<String> = (0..40).map(|i| format!("row-{i}")).collect();
        let initial_records: Vec<[(&str, Input<'_>); 4]> = (0..40)
            .map(|i| {
                [
                    ("id", Input::Int(i as i64)),
                    ("text", Input::Text(&labels[i])),
                    ("flag", Input::Bool(i % 2 == 0)),
                    ("group", Input::Int((i / 5) as i64)),
                ]
            })
            .collect();
        let initial_inputs: Vec<Input<'_>> = initial_records
            .iter()
            .map(|fields| Input::Record(fields))
            .collect();
        let initial = [(SlotId(0), Input::List(&initial_inputs))];
        let mut fast = Session::open_with_host(list_doc(false), Trust::App, &initial, &[]).unwrap();
        let mut full = Session::open_with_host(list_doc(false), Trust::App, &initial, &[]).unwrap();
        let mut fast_page = PageLayout::default();
        let mut full_page = PageLayout::default();
        fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
        full_page.show(&mut full, &mut Cells, viewport).unwrap();

        let p1 = [ListOp::Patch {
            key: Input::Int(1),
            fields: &[("text", Input::Text("first-edit"))],
            at: Some(1),
        }];
        let ev1 = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &p1 };
        fast.step(&[ev1.clone()]).unwrap();
        full.step(&[ev1, Event::Refresh]).unwrap();
        fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
        full_page.show(&mut full, &mut Cells, viewport).unwrap();
        let young_list = fast.frame.slots[0];

        let p2 = [ListOp::Patch {
            key: Input::Int(2),
            fields: &[("text", Input::Text("second-edit"))],
            at: Some(2),
        }];
        let ev2 = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &p2 };
        fast.step(&[ev2.clone()]).unwrap();
        full.step(&[ev2, Event::Refresh]).unwrap();
        assert_eq!(fast.frame.slots[0], young_list);
        fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
        full_page.show(&mut full, &mut Cells, viewport).unwrap();
        assert_eq!(dump_session(&fast), dump_session(&full));

        let rev_before = fast.revision();
        let cancel_ops = [
            ListOp::Patch {
                key: Input::Int(2),
                fields: &[("text", Input::Text("temporary"))],
                at: Some(2),
            },
            ListOp::Patch {
                key: Input::Int(2),
                fields: &[("text", Input::Text("second-edit"))],
                at: Some(2),
            },
        ];
        fast.step(&[Event::ListOps {
            slot: SlotId(0),
            field: None,
            generation: None,
            ops: &cancel_ops,
        }])
        .unwrap();
        assert_eq!(fast.revision(), rev_before);
        assert_eq!(dump_session(&fast), dump_session(&full));

        let key_change_ops = [
            ListOp::Patch {
                key: Input::Int(0),
                fields: &[("text", Input::Text("before-fallback"))],
                at: Some(0),
            },
            ListOp::Patch {
                key: Input::Int(1),
                fields: &[("id", Input::Int(999))],
                at: Some(1),
            },
        ];
        let ev_fb = Event::ListOps {
            slot: SlotId(0),
            field: None,
            generation: None,
            ops: &key_change_ops,
        };
        fast.step(&[ev_fb.clone()]).unwrap();
        full.step(&[ev_fb, Event::Refresh]).unwrap();
        fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
        full_page.show(&mut full, &mut Cells, viewport).unwrap();
        assert_eq!(dump_session(&fast), dump_session(&full));
    }

    #[test]
    fn structural_insert_remove_move_and_length_changing_splice_match_full_rebuild() {
        for cross_row in [false, true] {
            let viewport = Size { width: 300.0, height: 240.0 };
            let count = 60usize;
            let labels: Vec<String> = (0..count).map(|i| format!("row-{i}")).collect();
            let initial_records: Vec<[(&str, Input<'_>); 4]> = (0..count)
                .map(|i| {
                    [
                        ("id", Input::Int(i as i64)),
                        ("text", Input::Text(&labels[i])),
                        ("flag", Input::Bool(i % 2 == 0)),
                        ("group", Input::Int((i / 5) as i64)),
                    ]
                })
                .collect();
            let initial_inputs: Vec<Input<'_>> = initial_records
                .iter()
                .map(|fields| Input::Record(fields))
                .collect();
            let initial = [(SlotId(0), Input::List(&initial_inputs))];
            let mut fast = Session::open_with_host(list_doc(cross_row), Trust::App, &initial, &[]).unwrap();
            let mut full = Session::open_with_host(list_doc(cross_row), Trust::App, &initial, &[]).unwrap();
            let mut fast_page = PageLayout::default();
            let mut full_page = PageLayout::default();
            fast_page.layout.scale = 2.0;
            full_page.layout.scale = 2.0;
            fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
            full_page.show(&mut full, &mut Cells, viewport).unwrap();

            let mut next_id = 1000i64;
            let mut live_ids: Vec<i64> = (0..count as i64).collect();
            let mut seed = if cross_row { 0x9988_7766_5544_3322_u64 } else { 0x1122_3344_5566_7788_u64 };
            let mut next = || {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed
            };

            for step in 0..80 {
                let mode = next() % 6;
                match mode {
                    0 => {
                        let at = match step % 3 {
                            0 => 0,
                            1 => live_ids.len(),
                            _ => (next() as usize) % live_ids.len().max(1),
                        };
                        let id = next_id;
                        next_id += 1;
                        let text = format!("ins-{step}-{id}");
                        let fields = [
                            ("id", Input::Int(id)),
                            ("text", Input::Text(&text)),
                            ("flag", Input::Bool(step % 2 == 0)),
                            ("group", Input::Int((step / 4) as i64)),
                        ];
                        let ops = [ListOp::Insert { at: at as i64, record: Input::Record(&fields) }];
                        let ev = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ops };
                        fast.step(&[ev.clone()]).unwrap();
                        full.step(&[ev, Event::Refresh]).unwrap();
                        live_ids.insert(at, id);
                    }
                    1 if live_ids.len() > 20 => {
                        let at = (next() as usize) % live_ids.len();
                        let id = live_ids.remove(at);
                        let ops = [ListOp::Remove { key: Input::Int(id), at: Some(at) }];
                        let ev = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ops };
                        fast.step(&[ev.clone()]).unwrap();
                        full.step(&[ev, Event::Refresh]).unwrap();
                    }
                    2 => {
                        let from = (next() as usize) % live_ids.len();
                        let to = (next() as usize) % live_ids.len().min(15);
                        let id = live_ids[from];
                        let ops = [ListOp::Move { key: Input::Int(id), to: to as i64, from: Some(from) }];
                        let ev = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ops };
                        fast.step(&[ev.clone()]).unwrap();
                        full.step(&[ev, Event::Refresh]).unwrap();
                        if from < to {
                            live_ids[from..=to].rotate_left(1);
                        } else if to < from {
                            live_ids[to..=from].rotate_right(1);
                        }
                    }
                    3 => {
                        let at = live_ids.len().saturating_sub(8);
                        let count_s = live_ids.len() - at;
                        let id_new = next_id;
                        next_id += 1;
                        let changed_text = format!("sp-{step}");
                        let new_text = format!("app-{step}");
                        let mut owned_texts: Vec<String> = Vec::new();
                        let mut rec_specs: Vec<(i64, String, bool, i64)> = Vec::new();
                        let values = fast.values();
                        let Value::List(r) = fast.frame.slots[0] else { panic!() };
                        let slice = values.list(r).unwrap();
                        for k in 0..count_s {
                            let Value::Record(rec_id) = slice[at + k] else { panic!() };
                            let (ks, vs) = values.record(rec_id).unwrap();
                            let get = |name: &str| {
                                let p = ks.iter().position(|&s| values.string(s).unwrap() == name).unwrap();
                                vs[p]
                            };
                            let Value::Int(id) = get("id") else { panic!() };
                            let Value::String(t) = get("text") else { panic!() };
                            let Value::Bool(fl) = get("flag") else { panic!() };
                            let Value::Int(gr) = get("group") else { panic!() };
                            let text = if k == 0 {
                                changed_text.clone()
                            } else {
                                values.string(t).unwrap().to_owned()
                            };
                            rec_specs.push((id, text, if k == 0 { !fl } else { fl }, gr));
                        }
                        rec_specs.push((id_new, new_text, step % 2 == 0, (step / 3) as i64));
                        for spec in &rec_specs {
                            owned_texts.push(spec.1.clone());
                        }
                        let field_arrays: Vec<[(&str, Input<'_>); 4]> = rec_specs
                            .iter()
                            .enumerate()
                            .map(|(i, spec)| {
                                [
                                    ("id", Input::Int(spec.0)),
                                    ("text", Input::Text(&owned_texts[i])),
                                    ("flag", Input::Bool(spec.2)),
                                    ("group", Input::Int(spec.3)),
                                ]
                            })
                            .collect();
                        let recs: Vec<Input<'_>> = field_arrays.iter().map(|f| Input::Record(f)).collect();
                        let ops = [ListOp::Splice { at, count: count_s, records: &recs }];
                        let ev = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ops };
                        fast.step(&[ev.clone()]).unwrap();
                        full.step(&[ev, Event::Refresh]).unwrap();
                        live_ids.push(id_new);
                    }
                    4 => {
                        let i = (next() as usize) % live_ids.len().min(12);
                        let id = live_ids[i];
                        let text = format!("patch-{step}-{i}");
                        let fields = [("text", Input::Text(&text)), ("flag", Input::Bool(step % 2 == 0))];
                        let ops = [ListOp::Patch { key: Input::Int(id), fields: &fields, at: Some(i) }];
                        let ev = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ops };
                        fast.step(&[ev.clone()]).unwrap();
                        full.step(&[ev, Event::Refresh]).unwrap();
                    }
                    _ => {
                        let scroll_of = |page: &PageLayout, session: &Session<'_>| {
                            (0..session.instances().len())
                                .map(|at| page.element(at).unwrap())
                                .find(|&e| page.layout.tree.n(e).kind == Kind::Scroll)
                                .unwrap()
                        };
                        let delta = if step % 2 == 0 { 160.0 } else { -80.0 };
                        let fs = scroll_of(&fast_page, &fast);
                        let us = scroll_of(&full_page, &full);
                        fast_page.follow_scroll(fs, delta);
                        full_page.follow_scroll(us, delta);
                    }
                }
                fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
                full_page.show(&mut full, &mut Cells, viewport).unwrap();
                assert_eq!(dump_session(&fast), dump_session(&full), "structural cross_row={cross_row} step {step} mode {mode}");
                let frames = |page: &PageLayout, session: &Session<'_>| -> Vec<_> {
                    (0..session.instances().len())
                        .map(|at| page.layout.tree.n(page.element(at).unwrap()).frame)
                        .collect()
                };
                assert_eq!(frames(&fast_page, &fast), frames(&full_page, &full), "structural frames cross_row={cross_row} step {step} mode {mode}");
            }
        }
    }

    #[test]
    fn in_place_append_reuses_list_slack_and_matches_full_rebuild() {
        for cross_row in [false, true] {
            let initial_rows = (1..=80)
                .map(|i| (i as i64, format!("row-{i}"), i % 3 == 0, (i / 10) as i64))
                .collect::<Vec<_>>();
            let recs: Vec<[(&str, Input<'_>); 4]> = initial_rows
                .iter()
                .map(|(id, text, flag, group)| {
                    [
                        ("id", Input::Int(*id)),
                        ("text", Input::Text(text.as_str())),
                        ("flag", Input::Bool(*flag)),
                        ("group", Input::Int(*group)),
                    ]
                })
                .collect();
            let list_inputs: Vec<Input<'_>> = recs.iter().map(|r| Input::Record(r)).collect();
            let init = [(SlotId(0), Input::List(&list_inputs))];

            let mut fast = Session::open_with_host(list_doc(cross_row), Trust::App, &init, &[]).unwrap();
            let mut full = Session::open_with_host(list_doc(cross_row), Trust::App, &init, &[]).unwrap();
            let viewport = Size { width: 320.0, height: 240.0 };
            let mut fast_page = PageLayout::default();
            let mut full_page = PageLayout::default();
            fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
            full_page.show(&mut full, &mut Cells, viewport).unwrap();

            let p0_fields = [("text", Input::Text("patched-first"))];
            let p0 = [ListOp::Patch { key: Input::Int(2), fields: &p0_fields, at: Some(1) }];
            let ev0 = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &p0 };
            fast.step(&[ev0.clone()]).unwrap();
            full.step(&[ev0, Event::Refresh]).unwrap();
            fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
            full_page.show(&mut full, &mut Cells, viewport).unwrap();
            let Value::List(base_range) = fast.frame.slots[0] else { panic!() };

            for step in 0..40usize {
                let new_id = (81 + step) as i64;
                let new_text = format!("appended-{step}");
                let new_rec = [
                    ("id", Input::Int(new_id)),
                    ("text", Input::Text(&new_text)),
                    ("flag", Input::Bool(step % 2 == 0)),
                    ("group", Input::Int(8 + (step / 10) as i64)),
                ];
                let patch_text = format!("react-{step}");
                let patch_fields = [("text", Input::Text(&patch_text))];
                let patch_idx = 70 + (step % 10);
                let ops = [
                    ListOp::Insert { at: (80 + step) as i64, record: Input::Record(&new_rec) },
                    ListOp::Patch {
                        key: Input::Int((patch_idx + 1) as i64),
                        fields: &patch_fields,
                        at: Some(patch_idx),
                    },
                ];
                let ev = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ops };
                fast.step(&[ev.clone()]).unwrap();
                full.step(&[ev, Event::Refresh]).unwrap();
                let Value::List(cur_range) = fast.frame.slots[0] else { panic!() };
                if !cross_row {
                    assert_eq!(cur_range.start, base_range.start, "step {step} should append in place");
                }
                assert_eq!(cur_range.count, (81 + step) as u32);
                fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
                full_page.show(&mut full, &mut Cells, viewport).unwrap();
                assert_eq!(dump_session(&fast), dump_session(&full), "cross_row={cross_row} step {step}");
            }
        }
    }

    #[test]
    fn consecutive_list_ops_before_show_stay_in_place_and_compose_pending_edit() {
        for cross_row in [false, true] {
            let initial_rows = (1..=80)
                .map(|i| (i as i64, format!("row-{i}"), i % 3 == 0, (i / 10) as i64))
                .collect::<Vec<_>>();
            let recs: Vec<[(&str, Input<'_>); 4]> = initial_rows
                .iter()
                .map(|(id, text, flag, group)| {
                    [
                        ("id", Input::Int(*id)),
                        ("text", Input::Text(text.as_str())),
                        ("flag", Input::Bool(*flag)),
                        ("group", Input::Int(*group)),
                    ]
                })
                .collect();
            let list_inputs: Vec<Input<'_>> = recs.iter().map(|r| Input::Record(r)).collect();
            let init = [(SlotId(0), Input::List(&list_inputs))];

            let mut fast = Session::open_with_host(list_doc(cross_row), Trust::App, &init, &[]).unwrap();
            let mut full = Session::open_with_host(list_doc(cross_row), Trust::App, &init, &[]).unwrap();
            let viewport = Size { width: 320.0, height: 240.0 };
            let mut fast_page = PageLayout::default();
            let mut full_page = PageLayout::default();
            fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
            full_page.show(&mut full, &mut Cells, viewport).unwrap();

            let p0_fields = [("text", Input::Text("patched-first"))];
            let p0 = [ListOp::Patch { key: Input::Int(2), fields: &p0_fields, at: Some(1) }];
            let ev0 = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &p0 };
            let initial = fast.slot_revision(SlotId(0)).unwrap();
            fast.step(&[ev0.clone()]).unwrap();
            assert_eq!(fast.list_edit_since(SlotId(0), initial), Some(Edit { start: 1, old_end: 2, new_end: 2 }));
            assert_eq!(fast.list_edit_since(SlotId(1), initial), None);
            full.step(&[ev0, Event::Refresh]).unwrap();
            fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
            full_page.show(&mut full, &mut Cells, viewport).unwrap();
            let Value::List(mut base_range) = fast.frame.slots[0] else { panic!() };
            let mut cur_len = 80usize;

            for step in 0..32usize {
                let patch_text = format!("react-{step}");
                let patch_fields = [("text", Input::Text(&patch_text))];
                let patch_idx = 65 + (step % 12);
                let patch_op = [ListOp::Patch {
                    key: Input::Int((patch_idx + 1) as i64),
                    fields: &patch_fields,
                    at: Some(patch_idx),
                }];
                let ev_patch = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &patch_op };

                let new_id = (cur_len + 1) as i64;
                let new_text = format!("appended-{step}");
                let new_rec = [
                    ("id", Input::Int(new_id)),
                    ("text", Input::Text(&new_text)),
                    ("flag", Input::Bool(step % 2 == 0)),
                    ("group", Input::Int((cur_len / 10) as i64)),
                ];
                let ins_op = [ListOp::Insert { at: cur_len as i64, record: Input::Record(&new_rec) }];
                let ev_ins = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ins_op };

                if step % 4 == 0 {
                    let prior = fast.slot_revision(SlotId(0)).unwrap();
                    let before = fast.revision();
                    fast.step(&[ev_ins.clone()]).unwrap();
                    assert_eq!(fast.list_edit_since(SlotId(0), prior), Some(Edit { start: cur_len, old_end: cur_len, new_end: cur_len + 1 }));
                    let inserted = fast.slot_revision(SlotId(0)).unwrap();
                    fast.step(&[ev_patch.clone()]).unwrap();
                    assert_eq!(fast.list_edit_since(SlotId(0), prior), None);
                    assert_eq!(fast.list_edit_since(SlotId(0), inserted), Some(Edit { start: patch_idx, old_end: patch_idx + 1, new_end: patch_idx + 1 }));
                    assert!(fast.rearranged_since(before).is_some());
                    full.step(&[ev_ins, Event::Refresh]).unwrap();
                    full.step(&[ev_patch, Event::Refresh]).unwrap();
                    cur_len += 1;
                } else if step % 4 == 1 {
                    fast.step(&[ev_patch.clone()]).unwrap();
                    fast.step(&[ev_ins.clone()]).unwrap();
                    full.step(&[ev_patch, Event::Refresh]).unwrap();
                    full.step(&[ev_ins, Event::Refresh]).unwrap();
                    cur_len += 1;
                } else if step % 4 == 2 {
                    let patch_text2 = format!("react2-{step}");
                    let patch_fields2 = [("text", Input::Text(&patch_text2))];
                    let patch_idx2 = 60 + (step % 5);
                    let patch_op2 = [ListOp::Patch {
                        key: Input::Int((patch_idx2 + 1) as i64),
                        fields: &patch_fields2,
                        at: Some(patch_idx2),
                    }];
                    let ev_patch2 = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &patch_op2 };
                    fast.step(&[ev_patch.clone()]).unwrap();
                    fast.step(&[ev_patch2.clone()]).unwrap();
                    full.step(&[ev_patch, Event::Refresh]).unwrap();
                    full.step(&[ev_patch2, Event::Refresh]).unwrap();
                } else {
                    let new_id2 = (cur_len + 2) as i64;
                    let new_text2 = format!("appended2-{step}");
                    let new_rec2 = [
                        ("id", Input::Int(new_id2)),
                        ("text", Input::Text(&new_text2)),
                        ("flag", Input::Bool(true)),
                        ("group", Input::Int(((cur_len + 1) / 10) as i64)),
                    ];
                    let ins_op2 = [ListOp::Insert { at: (cur_len + 1) as i64, record: Input::Record(&new_rec2) }];
                    let ev_ins2 = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ins_op2 };
                    fast.step(&[ev_ins.clone()]).unwrap();
                    fast.step(&[ev_ins2.clone()]).unwrap();
                    full.step(&[ev_ins, Event::Refresh]).unwrap();
                    full.step(&[ev_ins2, Event::Refresh]).unwrap();
                    cur_len += 2;
                }

                let Value::List(cur_range) = fast.frame.slots[0] else { panic!() };
                if !cross_row {
                    assert_eq!(cur_range.start, base_range.start, "step {step} should stay in place");
                }
                assert_eq!(cur_range.count, cur_len as u32);
                let list_id = *fast.frame.lists.keys().next().unwrap();
                assert!(fast.frame.lists[&list_id].pending_edit.is_some(), "step {step} should preserve pending_edit");

                fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
                full_page.show(&mut full, &mut Cells, viewport).unwrap();
                assert_eq!(dump_session(&fast), dump_session(&full), "cross_row={cross_row} step {step}");
                let frames = |page: &PageLayout, session: &Session<'_>| -> Vec<_> {
                    (0..session.instances().len())
                        .map(|at| page.layout.tree.n(page.element(at).unwrap()).frame)
                        .collect()
                };
                assert_eq!(frames(&fast_page, &fast), frames(&full_page, &full), "frames cross_row={cross_row} step {step}");

                if step == 16 && !cross_row {
                    fast.frame.sweep(fast.settled.mark());
                    let Value::List(swept_range) = fast.frame.slots[0] else { panic!() };
                    assert!(fast.frame.arena.list_append_room(swept_range) >= 64);
                    base_range = swept_range;
                }
            }

            let before = fast.revision();
            let record = [("id", Input::Int(cur_len as i64 + 1)), ("text", Input::Text("new"))];
            let insert = ListOp::Insert { at: cur_len as i64, record: Input::Record(&record) };
            fast.apply_list_ops(SlotId(0), None, &[insert]).unwrap();
            let fields = [("text", Input::Text("visible change"))];
            let visible = ListOp::Patch { key: Input::Int(2), fields: &fields, at: Some(1) };
            fast.apply_list_ops(SlotId(0), None, &[visible]).unwrap();
            assert!(!fast.rearranged_since(before).unwrap().dirty.is_empty());
            let later = ListOp::Patch { key: Input::Int(70), fields: &fields, at: Some(69) };
            fast.apply_list_ops(SlotId(0), None, &[later]).unwrap();
            assert!(fast.rearranged_since(before).is_none());
        }
    }

    #[test]
    fn multiple_moves_with_cross_row_reads_preserve_identity_and_order() {
        let recs: Vec<_> = (0..30i64)
            .map(|i| [
                ("id", Input::Int(i)),
                ("text", Input::Text("same")),
                ("flag", Input::Bool(i % 2 == 0)),
                ("group", Input::Int(i / 5)),
            ])
            .collect();
        let inputs: Vec<_> = recs.iter().map(|r| Input::Record(&r[..])).collect();
        let init = [(SlotId(0), Input::List(&inputs))];
        let mut fast = Session::open_with_host(list_doc(true), Trust::App, &init, &[]).unwrap();
        let mut full = Session::open_with_host(list_doc(true), Trust::App, &init, &[]).unwrap();
        let viewport = Size { width: 300.0, height: 240.0 };
        let mut fast_page = PageLayout::default();
        let mut full_page = PageLayout::default();
        fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
        full_page.show(&mut full, &mut Cells, viewport).unwrap();
        let mut order: Vec<i64> = (0..30).collect();
        for step in 0..=4 {
            let mut ops = [
                ListOp::Move { key: Input::Int(0), to: 0, from: Some(0) },
                ListOp::Move { key: Input::Int(0), to: 0, from: Some(0) },
            ];
            for (j, op) in ops.iter_mut().enumerate() {
                let from = (step * 7 + j * 11) % order.len();
                let to = (step * 13 + j * 5 + 3) % order.len();
                let key = order[from];
                *op = ListOp::Move { key: Input::Int(key), to: to as i64, from: Some(from) };
                if from < to {
                    order[from..=to].rotate_left(1);
                } else if to < from {
                    order[to..=from].rotate_right(1);
                }
            }
            let ev = Event::ListOps { slot: SlotId(0), field: None, generation: None, ops: &ops };
            fast.step(&[ev.clone()]).unwrap();
            full.step(&[ev, Event::Refresh]).unwrap();
            fast_page.show(&mut fast, &mut Cells, viewport).unwrap();
            full_page.show(&mut full, &mut Cells, viewport).unwrap();
            assert_eq!(dump_session(&fast), dump_session(&full), "step {step}");
        }
    }
}
