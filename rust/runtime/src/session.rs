mod appearance;
pub(crate) use appearance::LazyAnchor;
mod overlays;
mod view_size;
mod changes;
mod clocks;
mod edits;
pub mod expression;
mod kept_elements;
mod kept_rows;
pub(crate) use kept_rows::Kept;
mod list_ops;
mod locals;
mod moved_rows;
mod patch_rows;
pub(crate) mod patched_reads;
mod row_edit;
pub use list_ops::ListOp;
mod row_facts;
mod row_inputs;
mod row_search;
mod row_windows;
mod window_table;
use window_table::WindowTable;
pub use row_edit::Edit;
pub use row_facts::{HeaderInputs, RowFacts};
pub use row_inputs::RowInputs;
pub use row_windows::Rearranged;
mod rows;
pub use rows::HostRows;
mod settle;
use crate::identity::{Identities, InstanceId};
use std::collections::HashMap;
use std::ops::Range;
mod packed;
pub(crate) use packed::{Amounts, Snapshot, same_bytes};
pub mod packet;
pub(crate) mod parts;
mod pending;
mod restricted;
mod revise;
pub use restricted::OpenError;
mod reorder;
mod timers;
mod updates;
use crate::document::{ActionOp, Document};
use crate::environment::Environment;
use crate::host::{Effect, Hosts, Kind, Subscription};
use crate::journal::Moment;
use crate::model::*;
use loom_motion::Curve;
use crate::values::{Arena, Error, Result, Values};
use crate::vm::{Budget, Machine};
use std::sync::Arc;
use updates::Write;

#[derive(Clone, Copy, Debug)]
pub enum Input<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Double(f64),
    Text(&'a str),
    List(&'a [Input<'a>]),
    Record(&'a [(&'a str, Input<'a>)]),
    Rows(&'a packed::Rows<'a>),
}

pub type SnapshotRead = dyn Fn(SlotId, usize, usize) -> Option<Vec<u8>> + Send + Sync;

pub struct StreamedSlots<'a> {
    pub slots: &'a [(SlotId, usize)],
    pub fetch: &'a mut dyn FnMut(SlotId, usize, usize, &mut Vec<u8>) -> bool,
}

impl Input<'_> {
    pub(crate) fn value(
        self,
        constants: &crate::binary::Constants<'_>,
        arena: &mut Arena,
    ) -> Result<Value> {
        let mut remaining = arena.limit();
        self.import(constants, arena, &mut remaining, 0)
    }

    fn import(
        self,
        constants: &crate::binary::Constants<'_>,
        arena: &mut Arena,
        left: &mut usize,
        depth: usize,
    ) -> Result<Value> {
        let limit = Error::Limit("input value");
        if depth > crate::values::VALUE_DEPTH {
            return Err(limit);
        }
        *left = left.checked_sub(16).ok_or(limit.clone())?;
        Ok(match self {
            Self::Null => Value::Null,
            Self::Bool(v) => Value::Bool(v),
            Self::Int(v) => Value::Int(v),
            Self::Double(v) => Value::Double(v),
            Self::Text(v) => {
                if v.len() > crate::values::STRING_BYTES {
                    return Err(Error::Limit("input string"));
                }
                *left = left.checked_sub(v.len()).ok_or(limit)?;
                arena.push_text(v)?
            }
            Self::List(items) => {
                if items.is_empty() {
                    return Ok(arena.empty_list());
                }
                if items.len() > crate::values::COLLECTION_LIMIT {
                    return Err(limit);
                }
                let mut plain = items.iter();
                if let Some(list) = arena.import_plain(items.len(), || match *plain.next()? {
                    Input::Null => Some(Value::Null),
                    Input::Bool(value) => Some(Value::Bool(value)),
                    Input::Int(value) => Some(Value::Int(value)),
                    Input::Double(value) => Some(Value::Double(value)),
                    _ => None,
                })? {
                    *left = left.checked_sub(16 * items.len()).ok_or(limit)?;
                    return Ok(list);
                }
                if items.len() >= 256 && matches!(items[0], Input::Record(_)) {
                    arena.reserve_rows(items);
                }
                arena.import_items(None, items.len(), |a, i| {
                    items[i].import(constants, a, left, depth + 1)
                })?
            }
            Self::Rows(rows) => rows.import(constants, arena, left, depth)?,
            Self::Record(fields) => {
                if fields.len() > crate::values::COLLECTION_LIMIT {
                    return Err(limit);
                }
                if let Some((shape, dest, count)) =
                    arena.known_direct(fields.iter().map(|&(name, _)| name))
                {
                    if depth + 1 > crate::values::VALUE_DEPTH {
                        return Err(limit);
                    }
                    let mut buf = [Value::Null; 32];
                    for (i, &(name, item)) in fields.iter().enumerate() {
                        let value = match item {
                            Input::Null => {
                                *left = left.checked_sub(name.len() + 16).ok_or(limit.clone())?;
                                Value::Null
                            }
                            Input::Bool(v) => {
                                *left = left.checked_sub(name.len() + 16).ok_or(limit.clone())?;
                                Value::Bool(v)
                            }
                            Input::Int(v) => {
                                *left = left.checked_sub(name.len() + 16).ok_or(limit.clone())?;
                                Value::Int(v)
                            }
                            Input::Double(v) => {
                                *left = left.checked_sub(name.len() + 16).ok_or(limit.clone())?;
                                Value::Double(v)
                            }
                            Input::Text(v) => {
                                *left = left.checked_sub(name.len() + 16).ok_or(limit.clone())?;
                                if v.len() > crate::values::STRING_BYTES {
                                    return Err(Error::Limit("input string"));
                                }
                                *left = left.checked_sub(v.len()).ok_or(limit.clone())?;
                                arena.push_text(v)?
                            }
                            Input::List(&[]) => {
                                *left = left.checked_sub(name.len() + 16).ok_or(limit.clone())?;
                                arena.empty_list()
                            }
                            other => {
                                *left = left.checked_sub(name.len()).ok_or(limit.clone())?;
                                other.import(constants, arena, left, depth + 1)?
                            }
                        };
                        buf[dest[i] as usize] = value;
                    }
                    arena.charge(
                        size_of::<(TableRange, TableRange)>() + count * size_of::<Value>(),
                    )?;
                    return Ok(arena.push_record_slice(shape, &buf[..count]));
                }
                let mut field = |a: &mut Arena, i: usize| {
                    let (name, item) = fields[i];
                    if name.len() > crate::values::STRING_BYTES {
                        return Err(limit.clone());
                    }
                    *left = left.checked_sub(name.len()).ok_or(limit.clone())?;
                    item.import(constants, a, left, depth + 1)
                };
                if let Some(shape) =
                    arena.shared_shape(constants, fields.iter().map(|&(name, _)| Ok(name)))?
                {
                    let made = arena.import_items(Some(shape), fields.len(), field)?;
                    arena.learn_kept(shape, fields.iter().map(|&(name, _)| name));
                    return Ok(made);
                }
                let from = arena.pending.len();
                for i in 0..fields.len() {
                    match field(arena, i) {
                        Ok(value) => arena.pending.push(value),
                        Err(error) => {
                            arena.pending.truncate(from);
                            return Err(error);
                        }
                    }
                }
                if let Some(made) = arena.record_kept(fields.iter().map(|&(name, _)| name), from)? {
                    return Ok(made);
                }
                let values = arena.pending.split_off(from);
                let mut keys = Vec::with_capacity(fields.len());
                for &(name, _) in fields {
                    let Value::String(key) = arena.push_text(name)? else {
                        return Err(limit);
                    };
                    keys.push(key);
                }
                arena.record_named(
                    constants,
                    &keys,
                    &values,
                    fields.iter().map(|&(name, _)| name),
                )?
            }
        })
    }
}

#[derive(Clone)]
pub enum Event<'a> {
    Refresh,
    Animate(Curve),
    Clock(f64),
    WindowClock(f64),
    WallChanged,
    Timer(u64),
    #[cfg(feature = "probe")]
    ClockLimited {
        time: f64,
        limit: usize,
        before_order: Option<u64>,
        remaining: &'a std::sync::atomic::AtomicUsize,
    },
    Reply {
        request: u64,
        branch: u8,
        answer: std::result::Result<Input<'a>, Input<'a>>,
    },
    Move {
        instance: u32,
        from: u32,
        to: u32,
    },
    Reorder {
        instance: u32,
        from: u32,
        to: u32,
    },
    Moved {
        instance: u32,
        from: u32,
        to: u32,
    },
    Rows(InstanceId, Range<u32>),
    RowsWith(InstanceId, Range<u32>, &'a [u32]),
    Set(SlotId, Input<'a>),
    FieldText(SlotId, &'a str),
    Edit {
        slot: SlotId,
        head: usize,
        tail: usize,
        items: &'a [Input<'a>],
    },
    ListOps {
        slot: SlotId,
        field: Option<&'a str>,
        generation: Option<u64>,
        ops: &'a [ListOp<'a>],
    },
    Source {
        slot: SlotId,
        generation: u64,
        value: Input<'a>,
    },
    Action(ActionId, &'a [Input<'a>]),
    UserAction(ActionId, &'a [Input<'a>], &'a str),
    UserActivation { instance: u32, property: u16, arguments: &'a [Input<'a>] },
    ActionFor(ActionId, &'a [Input<'a>], &'a str),
    Handler(&'a str, &'a [Input<'a>]),
    UserHandler(&'a str, &'a [Input<'a>]),
    SourceHandler {
        slot: SlotId,
        generation: u64,
        name: &'a str,
        arguments: &'a [Input<'a>],
    },
    ActivateWith {
        instance: u32,
        property: u16,
        arguments: &'a [Input<'a>],
    },
    Activate {
        instance: u32,
        property: u16,
    },
    LeaveHovered,
    LeavePressed {
        local: crate::controls::Point,
    },
    LeaveDragged {
        arguments: &'a [Input<'a>],
        ended: bool,
    },
    LeavePinch {
        kind: crate::controls::batch::Pinch,
        source: crate::controls::batch::RemovedPointer,
        arguments: &'a [Input<'a>],
        began: bool,
        ended: bool,
    },
    LeaveFocused,
    ScopeMessage(&'a str, &'a crate::document_scope::ScopeValue),
}

#[derive(Clone, Copy, Debug)]
pub struct Instance {
    pub identity: crate::identity::InstanceId,
    pub row_key: Option<Value>,
    pub row_index: Option<u32>,
    pub node: NodeId,
    pub kind: u8,
    pub parent: Option<u32>,
    pub properties: TableRange,
    pub locals: TableRange,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EvaluatedProperty {
    pub key: u16,
    pub value: Value,
    pub action: Option<ActionId>,
    pub binding: Option<SlotId>,
}

#[derive(Clone, Copy)]
pub(crate) struct PendingAnimation {
    ms: u32,
    pub(crate) curve: Curve,
}

#[derive(Default)]
struct FrameState {
    evaluations: u64,
    row_updates: u64,
    search_row: bool,
    search_state: Option<u64>,
    hovered: appearance::Hovered,
    dragged: appearance::Hovered,
    pressed: appearance::Hovered,
    pinched: [Option<appearance::View>; 2],
    focused: Option<appearance::View>,
    views: Vec<appearance::View>,
    local_plan: Option<locals::Plan>,
    usage: restricted::StateUsage,
    list_nodes: HashMap<SlotId, usize>,
    orders: HashMap<InstanceId, reorder::Order>,
    written: Vec<SlotId>,
    moved: moved_rows::MovedRows,
    watches: Vec<changes::Watch>,
    deferred_changes: Option<Box<changes::Prior>>,
    changed: Option<Vec<u32>>,
    paint_only: bool,
    compact_changes: Option<(u64, Vec<u32>)>,
    altered: Option<Vec<u32>>,
    rearranged: Option<Rearranged>,
    leaving: usize,
    elsewhere: usize,
    reused: Vec<Range<u32>>,
    kept: Vec<kept_rows::Kept>,
    lists: HashMap<InstanceId, rows::List>,
    animation_ms: u32,
    asked_curve: Option<Curve>,
    pending: pending::Pending,
    timers: timers::Timers,
    clocks: clocks::Clocks,
    records_handlers: bool,
    passed: bool,
    edit_positions: Option<Vec<usize>>,
    effects: Vec<Effect>,
    subscriptions: Vec<Subscription>,
    dependencies: crate::dependencies::Dependencies,
    arena: Arena,
    slots: Vec<Value>,
    instances: WindowTable<Instance>,
    properties: WindowTable<EvaluatedProperty>,
    locals: WindowTable<Value>,
    reads: Vec<SlotId>,
    stack: Vec<Value>,
    arrange: row_windows::ArrangeScratch,
}

impl FrameState {
    #[inline(never)]
    fn opening(document: &Document<'_>) -> Box<Self> {
        Box::new(Self {
            slots: document.slots.iter().map(|s| s.initial).collect(),
            ..Default::default()
        })
    }
}

#[derive(Default)]
struct Tables {
    dependencies: crate::dependencies::Dependencies,
    instances: WindowTable<Instance>,
    properties: WindowTable<EvaluatedProperty>,
    locals: WindowTable<Value>,
    watches: Vec<changes::Watch>,
    slots: Vec<Value>,
    reads: Vec<SlotId>,
    stack: Vec<Value>,
    arrange: row_windows::ArrangeScratch,
}

impl Tables {
    const KEPT_BYTES: usize = 1 << 20;

    #[inline(never)]
    fn of(frame: FrameState) -> Self {
        let FrameState {
            mut dependencies,
            mut instances,
            mut properties,
            mut locals,
            mut watches,
            mut slots,
            mut reads,
            mut stack,
            mut arrange,
            ..
        } = frame;
        let bytes = dependencies.capacity_bytes()
            + instances.capacity_bytes()
            + properties.capacity_bytes()
            + locals.capacity_bytes();
        if bytes > Self::KEPT_BYTES {
            return Self::default();
        }
        dependencies.clear();
        instances.clear();
        properties.clear();
        locals.clear();
        watches.clear();
        slots.clear();
        reads.clear();
        stack.clear();
        arrange.trim();
        Self {
            dependencies,
            instances,
            properties,
            locals,
            watches,
            slots,
            reads,
            stack,
            arrange,
        }
    }

    fn frame(self) -> FrameState {
        FrameState {
            dependencies: self.dependencies,
            instances: self.instances,
            properties: self.properties,
            locals: self.locals,
            watches: self.watches,
            slots: self.slots,
            reads: self.reads,
            stack: self.stack,
            arrange: self.arrange,
            ..Default::default()
        }
    }
}

#[derive(Default)]
struct RowTables {
    instances: WindowTable<Instance>,
    properties: WindowTable<EvaluatedProperty>,
    locals: WindowTable<Value>,
}

struct RowBuffers {
    current: RowTables,
    spare: RowTables,
    items: Vec<Value>,
}

thread_local! {
    static ROW_BUFFERS: std::cell::Cell<Option<RowBuffers>> = const { std::cell::Cell::new(None) };
}

impl RowTables {
    fn take(
        instances: &mut WindowTable<Instance>,
        properties: &mut WindowTable<EvaluatedProperty>,
        locals: &mut WindowTable<Value>,
        remaining: &mut usize,
    ) -> Option<Self> {
        let bytes = instances.capacity_bytes() + properties.capacity_bytes() + locals.capacity_bytes();
        *remaining = remaining.checked_sub(bytes)?;
        instances.clear();
        properties.clear();
        locals.clear();
        Some(Self {
            instances: std::mem::take(instances),
            properties: std::mem::take(properties),
            locals: std::mem::take(locals),
        })
    }
}

impl RowBuffers {
    fn take(frame: &mut FrameState, spare: &mut Tables) -> Option<Self> {
        let mut remaining = 256 * 1024;
        let current = RowTables::take(
            &mut frame.instances, &mut frame.properties, &mut frame.locals, &mut remaining,
        )?;
        let spare = RowTables::take(
            &mut spare.instances, &mut spare.properties, &mut spare.locals, &mut remaining,
        ).unwrap_or_default();
        Some(Self { current, spare, items: frame.arena.release_row_items() })
    }
}

impl Session<'_> {
    pub(crate) fn has_lazy_rows(&self) -> bool {
        self.frame.arena.has_lazy_rows()
    }

    pub(crate) fn release_row_buffers(&mut self) {
        if let Some(buffers) = RowBuffers::take(&mut self.frame, &mut self.spare) {
            let _ = ROW_BUFFERS.try_with(|slot| slot.set(Some(buffers)));
        }
    }
}

struct PageText<T> {
    owner: T,
    replaced: fn(&mut T, bool),
}

trait PreparedText: std::any::Any + Send {
    fn replaced(&mut self, all: bool);
}

impl<T: Send + 'static> PreparedText for PageText<T> {
    fn replaced(&mut self, all: bool) {
        (self.replaced)(&mut self.owner, all);
    }
}

pub struct Session<'a> {
    prepared_text: std::cell::OnceCell<Box<dyn PreparedText>>,
    text_palette: std::cell::Cell<Option<Box<crate::display::Theme>>>,
    overlays: Vec<crate::page::effects::Call>,
    document_scope: Option<crate::document_scope::ScopeMembership>,
    scope_clock: f64,
    scope_origin: Option<(f64, f64)>,
    pub(crate) draws_named_effects: bool,
    effects_to_host: bool,
    published_size: Option<crate::layout::box_model::Size>,
    has_appearance: bool,
    heard: crate::display::PhysicsHeard,
    loads_more: bool,
    appeared: Option<(u64, u64, usize, usize)>,
    compact_at: usize,
    settled: settle::Settled,
    pub(crate) projecting: bool,
    telling: bool,
    projects_changes: bool,
    pub(crate) batches_activations: bool,
    pub(crate) keeps_measured: bool,
    environment_revision: u64,
    slot_revisions: Vec<u64>,
    last_list_edit: Option<patch_rows::ListRevision>,
    document: Arc<Document<'a>>,
    hosts: Hosts<'a>,
    live_sources: bool,
    source_floor: u64,
    trust: Trust,
    frame: Box<FrameState>,
    spare: Tables,
    identities: std::cell::Cell<Option<Identities>>,
    places: crate::hashing::Map<InstanceId, usize>,
    protected: crate::hashing::Set<InstanceId>,
    revision: u64,
    tree_revision: u64,
    tree_before: u64,
    changed_revision: u64,
    projected_revision: std::cell::Cell<Option<u64>>,
    projected_dirty: Vec<u32>,
    projected_keys: std::cell::Cell<Option<(u64, Identities)>>,
    projected_paint: bool,
    list_patch_base: u64,
    row_window_base: u64,
    row_resource_base: u64,
    next_identity: u64,
    plans: kept_rows::Plans,
    calls: crate::vm::Calls,
}

enum Rebuilt {
    Due,
    Revised,
    Tree(u64),
    Properties(updates::Update),
}

enum ActionStep {
    Finished,
    Jump(ActionId),
    Suspended,
}

#[derive(Clone, PartialEq)]
struct Exclusive(ActionId, Option<crate::identity::InstanceId>, Option<std::sync::Arc<str>>);

struct Turn<'a, 'd> {
    ids: Identities,
    windows: HashMap<InstanceId, rows::Window>,
    animation_ms: u32,
    action_steps: usize,
    handler_depth: u8,
    exclusive: Option<Exclusive>,
    target: Option<crate::identity::InstanceId>,
    prior: Option<Values<'a>>,
    observed: Option<changes::Observed>,
    before: Option<kept_rows::Before<'a>>,
    patched: Option<(&'a patched_reads::RowFieldReads, &'a mut patched_reads::PatchedRow)>,
    doc: &'a Document<'d>,
    hosts: &'a Hosts<'d>,
    trust: Trust,
    state: &'a mut FrameState,
    budget: Budget,
}

#[cfg(test)]
thread_local! {
    static TEST_EVALS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn take_test_evals() -> usize {
    TEST_EVALS.with(|c| c.replace(0))
}

impl<'a> Turn<'a, '_> {
    fn values(&self) -> Values<'_> {
        Values {
            constants: &self.doc.constants,
            arena: &self.state.arena,
        }
    }

    fn journal(&self, moment: Moment<'_>) {
        if crate::journal::active() {
            crate::journal::record(self.values(), &self.state.slots, moment)
        }
    }

    fn capture_fits(&self, locals: &[Value], maximum: usize) -> Result<bool> {
        let mut remaining = maximum
            .checked_sub(16)
            .ok_or(Error::Limit("capture size"))?;
        for &v in locals {
            match self.values().charge_state(v, &mut remaining, 1) {
                Err(Error::Limit(_)) => return Ok(false),
                other => other?,
            }
        }
        Ok(true)
    }

    fn eval(&mut self, expr: ExprId, locals: &[Value]) -> Result<Value> {
        self.eval_scope(expr, locals, None)
    }

    fn eval_scope(
        &mut self,
        expr: ExprId,
        locals: &[Value],
        scope: Option<TableRange>,
    ) -> Result<Value> {
        let locals = match scope {
            Some(range) if range.count > 0 => range
                .slice(&self.state.locals)
                .ok_or(Error::InvalidReference)?,
            _ => locals,
        };
        self.state.evaluations = self.state.evaluations.wrapping_add(1);
        let _probe = crate::probe::evaluation(expr);
        #[cfg(test)]
        TEST_EVALS.with(|c| c.set(c.get() + 1));
        if let Some(plan) = self.doc.program.expr_plan(expr) {
            match crate::vm::try_eval::<false>(
                self.doc,
                &mut self.state.arena,
                self.hosts,
                &self.state.slots,
                locals,
                &mut self.budget,
                &mut self.state.reads,
                plan,
            ) {
                Ok(Some(value)) => return Ok(value),
                Ok(None) => {}
                Err(error) => return self.over_limit(error),
            }
        }
        let mark = self.state.arena.mark();
        let result = Machine {
            hosts: self.hosts,
            document: self.doc,
            arena: &mut self.state.arena,
            trust: self.trust,
            slots: &self.state.slots,
            budget: &mut self.budget,
            reads: &mut self.state.reads,
            stack: &mut self.state.stack,
        }
        .eval_slow(expr, locals);
        let value = match result {
            Ok(value) => value,
            Err(error) => self.over_limit(error)?,
        };
        self.state
            .arena
            .reclaim_since(&self.doc.constants, mark, value)
    }

    fn over_limit(&self, error: Error) -> Result<Value> {
        match error {
            Error::Limit("instruction limit")
                if self.trust == Trust::App
                    || !self.budget.in_action() && self.budget.left() > 0 =>
            {
                Ok(Value::Null)
            }
            error => Err(error),
        }
    }

    fn eval_prefix(
        &mut self,
        expr: ExprId,
        locals: &[Value],
        stop: usize,
        held: &mut [Value; 4],
    ) -> Result<usize> {
        self.state.evaluations = self.state.evaluations.wrapping_add(1);
        let _probe = crate::probe::evaluation(expr);
        #[cfg(test)]
        TEST_EVALS.with(|c| c.set(c.get() + 1));
        let mut machine = Machine {
            hosts: self.hosts,
            document: self.doc,
            arena: &mut self.state.arena,
            trust: self.trust,
            slots: &self.state.slots,
            budget: &mut self.budget,
            reads: &mut self.state.reads,
            stack: &mut self.state.stack,
        };
        machine.eval_prefix(expr, locals, stop)?;
        let count = machine.stack.len().min(held.len());
        held[..count].copy_from_slice(&machine.stack[..count]);
        machine.stack.clear();
        Ok(count)
    }

    fn eval_resume(
        &mut self,
        expr: ExprId,
        locals: &[Value],
        start: usize,
        held: &[Value],
    ) -> Result<Value> {
        let _probe = crate::probe::resumed(expr);
        let result = Machine {
            hosts: self.hosts,
            document: self.doc,
            arena: &mut self.state.arena,
            trust: self.trust,
            slots: &self.state.slots,
            budget: &mut self.budget,
            reads: &mut self.state.reads,
            stack: &mut self.state.stack,
        }
        .eval_resume(expr, locals, start, held);
        result.or_else(|error| self.over_limit(error))
    }

    fn arguments(&mut self, range: TableRange, locals: &[Value]) -> Result<Vec<Value>> {
        let args = range
            .slice(&self.doc.program.arguments)
            .ok_or(Error::InvalidReference)?;
        args.iter().map(|&e| self.eval(e, locals)).collect()
    }

    fn deliver(&mut self, slot: SlotId, input: Input<'_>) -> Result<()> {
        let value = input.value(&self.doc.constants, &mut self.state.arena)?;
        self.journal(Moment::Delivered { slot, value });
        crate::journal::delivered(self.values(), slot.0, value);
        let before = self.state.written.len();
        self.assign(slot, value)?;
        self.notify_change(slot, before)
    }

    fn notify_change(&mut self, slot: SlotId, before: usize) -> Result<()> {
        if before != self.state.written.len()
            && let Some(handler) = self
                .doc
                .handlers
                .iter()
                .find(|h| self.doc.constants.string(h.name) == Some("change"))
        {
            let name = self
                .doc
                .slots
                .get(slot.0 as usize)
                .ok_or(Error::InvalidReference)?
                .name;
            let mut locals = vec![Value::Null; handler.parameters as usize];
            if let Some(first) = locals.first_mut() {
                *first = Value::String(name);
            }
            self.state.edit_positions = None;
            self.action(handler.action, &mut locals, 0)?;
        }
        Ok(())
    }

    fn sources(
        &mut self,
        opening: Option<&dyn crate::host::LibraryHost>,
        floor: u64,
        user_action: bool,
        previous: Option<(&[Subscription], Option<Values<'_>>)>,
    ) -> Result<()> {
        let mut delivered = self.subscribe(opening, floor, user_action, previous)?;
        for _ in 0..if previous.is_some() { 7 } else { 8 } {
            if !delivered {
                break;
            }
            let prior = std::mem::take(&mut self.state.subscriptions);
            delivered = self.subscribe(opening, floor, user_action, Some((&prior, None)))?;
        }
        Ok(())
    }

    fn subscribe(
        &mut self,
        opening: Option<&dyn crate::host::LibraryHost>,
        floor: u64,
        user_action: bool,
        previous: Option<(&[Subscription], Option<Values<'_>>)>,
    ) -> Result<bool> {
        let mut delivered = false;
        self.target = None;
        for (index, source) in self.doc.sources.iter().enumerate() {
            self.budget.charge(1)?;
            let prior = previous.and_then(|(s, v)| s.get(index).map(|s| (s, v)));
            if let Some((old, None)) = prior
                && !old
                    .reads
                    .iter()
                    .any(|slot| self.state.written.contains(slot))
            {
                self.state.subscriptions.push(old.clone());
                continue;
            }
            let call = &source.call;
            let binding = self.hosts.get(
                call.function,
                Kind::Source,
                call.arguments.count as usize,
                self.trust,
            )?;
            self.state.reads.clear();
            let mut args = self.arguments(call.arguments, &[])?;
            let mut reads = self.state.reads.clone();
            reads.sort_unstable_by_key(|s| s.0);
            reads.dedup();
            let name =
                self.doc.constants.string(self.doc.functions[call.function as usize]).ok_or(Error::InvalidReference)?;
            let clock = binding.standard && clocks::is_clock(name);
            let mut generation = floor;
            let mut changed = true;
            if let Some((s, v)) = prior {
                changed = s.args.len() != args.len();
                if !changed {
                    let mark = self.state.arena.mark();
                    for (index, &old) in s.args.iter().enumerate() {
                        let new = args[index];
                        let old = match v {
                            Some(values) => values.transfer(old, &mut self.state.arena, 0)?,
                            None => old,
                        };
                        if std::mem::discriminant(&old) != std::mem::discriminant(&new)
                            || !self.values().equivalent(old, new)?
                        {
                            if user_action && index == 2 && old == Value::Bool(true) && new == Value::Bool(false)
                                && s.args.get(3) == args.get(3)
                                && name == "time.frame"
                            {
                                args[index] = old;
                                if let Err(at) = reads.binary_search_by_key(&source.slot.0, |slot| slot.0) {
                                    reads.insert(at, source.slot);
                                }
                                continue;
                            }
                            changed = true;
                            break;
                        }
                    }
                    self.state.arena.rewind(mark);
                }
                generation = s.generation;
            }
            if changed {
                let highest = |list: &[Subscription]| {
                    self.doc
                        .sources
                        .iter()
                        .zip(list)
                        .filter(|(other, _)| other.slot == source.slot)
                        .map(|(_, sub)| sub.generation)
                        .max()
                        .unwrap_or(floor)
                };
                generation = highest(&self.state.subscriptions)
                    .max(previous.map_or(floor, |(list, _)| highest(list)))
                    .checked_add(1)
                    .ok_or(Error::Limit("subscription generation"))?;
                if !clock || name == "time.now" {
                    #[cfg(feature = "probe")]
                    let clock_order = self.next_clock_order()?;
                    self.state.effects.push(Effect::Subscribe {
                        slot: source.slot,
                        function: call.function,
                        args: args.clone(),
                        generation,
                        #[cfg(feature = "probe")]
                        clock_order,
                    });
                }
                let before = self.state.written.len();
                let env = self.hosts.environment.as_deref();
                let source_host = env.and_then(|env| env.source_host);
                let synchronous = env.is_some_and(|env| env.synchronous_sources);
                self.journal(Moment::Subscribed { slot: source.slot, name, arguments: &args });
                if clock {
                    self.start_clock(index, name, &args)?;
                } else {
                    self.state.clocks.release(index);
                }
                let initial = if let Some(host) = opening {
                    crate::host::library_answer(
                        host,
                        name,
                        &args,
                        &self.doc.constants,
                        &mut self.state.arena,
                    )?
                } else {
                    None
                };
                let replies = if let Some(value) = initial {
                    self.assign(source.slot, value)?;
                    self.notify_change(source.slot, before)?;
                    &[][..]
                } else if clock {
                    &[]
                } else if let Some(host) = source_host {
                    if let Some(value) = host.initial(name, self.values(), &args)? {
                        self.deliver(source.slot, value)?;
                    }
                    &[]
                } else if synchronous {
                    binding.replies
                } else {
                    &[]
                };
                delivered |= self.state.written.len() != before;
                for reply in replies {
                    self.budget.charge(1 + reply.arguments.len())?;
                    if crate::host::arguments_match(
                        &self.doc.constants,
                        &mut self.state.arena,
                        reply.arguments,
                        &args,
                    )? {
                        let before = self.state.written.len();
                        self.deliver(source.slot, reply.value)?;
                        delivered |= self.state.written.len() != before;
                        break;
                    }
                }
            }
            self.state.subscriptions.push(Subscription {
                reads,
                args,
                generation,
            });
        }
        Ok(delivered)
    }

    fn add(
        &mut self,
        node: NodeId,
        kind: u8,
        parent: Option<u32>,
        locals: &[Value],
        row: Option<(u32, Value)>,
    ) -> Result<u32> {
        self.budget.charge(1 + locals.len())?;
        if self.state.instances.len() + self.state.elsewhere >= self.hosts.element_limit + self.state.leaving {
            return Err(Error::Limit("element count"));
        }
        let id = self.state.instances.len() as u32;
        let range = TableRange {
            start: if locals.is_empty() { 0 } else { self.state.locals.len() as u32 },
            count: locals.len() as u32,
        };
        self.state.locals.extend_from_slice(locals);
        self.state.instances.push(Instance {
            identity: Default::default(),
            row_key: row.map(|r| r.1),
            row_index: row.map(|r| r.0),
            node,
            kind,
            parent,
            properties: TableRange::default(),
            locals: range,
        });
        let identity = self.ids.assign(
            &self.state.instances,
            id as usize,
            Values {
                constants: &self.doc.constants,
                arena: &self.state.arena,
            },
        )?;
        self.state.instances[id as usize].identity = identity;
        Ok(id)
    }

    fn build_page(&mut self) -> Result<()> {
        self.state.arena.begin_build();
        let mut scope = Vec::new();
        let built = self.build(self.doc.root, None, &mut scope, 0);
        self.state.arena.end_build();
        built
    }

    fn build(
        &mut self,
        index: NodeId,
        parent: Option<u32>,
        scope: &mut Vec<Value>,
        depth: usize,
    ) -> Result<()> {
        if depth > 128 {
            return Err(Error::Limit("element depth"));
        }
        let node = *self.doc.tree.node(index).ok_or(Error::InvalidReference)?;
        let id = self.add(index, node.kind, parent, scope, None)?;
        if self.patched.is_some() && self.keep_patched_subtree(id, index, scope)? {
            return Ok(());
        }
        let old_inst = self.patched_old_instance(index, scope.len(), node.properties.count as usize);
        let former = self.former(&node, scope);
        if let Some(former) = &former
            && self.keep_element(id, former, scope)?
        {
            return Ok(());
        }
        let saved = scope.len();
        let mut inner_scope;
        let locals: &mut Vec<Value> = if node.kind == 28 {
            if (node.locals as usize) >= saved {
                scope.resize(node.locals as usize, Value::Null);
                scope
            } else {
                inner_scope = scope[..node.locals as usize].to_vec();
                &mut inner_scope
            }
        } else {
            scope
        };
        let built = self.build_body(id, node, locals, saved, former, old_inst, depth);
        if node.kind == 28 && (node.locals as usize) >= saved {
            locals.truncate(saved);
        }
        built
    }

    #[allow(clippy::too_many_arguments)]
    fn build_body(
        &mut self,
        id: u32,
        node: Node,
        locals: &mut Vec<Value>,
        saved_scope_len: usize,
        mut former: Option<kept_elements::Former<'a>>,
        old_inst: Option<usize>,
        depth: usize,
    ) -> Result<()> {
        let props = node
            .properties
            .slice(&self.doc.tree.properties)
            .ok_or(Error::InvalidReference)?;
        let saved_patched = if node.kind == 28 {
            self.patched.as_mut().map(|(_, patched)| {
                let saved = patched.save_scope(node.locals as usize, props.len());
                if (node.locals as usize) < saved_scope_len {
                    let keep = patched_reads::low_bits(node.locals as usize);
                    patched.whole_dirty &= keep;
                    patched.field_dirty &= keep;
                }
                saved
            })
        } else {
            None
        };
        let start = self.state.properties.len() as u32;
        let mut condition = Value::Null;
        let mut items = Value::Null;
        let mut callbacks = props.iter().filter_map(|p| match p.value {
            PropertyValue::Action(a) if p.key == 277 => Some(a),
            _ => None,
        });
        for (at, prop) in props.iter().enumerate() {
            self.state.reads.clear();
            self.budget.charge(1)?;
            let mut action = None;
            let mut binding = None;
            let mut kept_by_patch = false;
            let doc_prop = node.properties.start as usize + at;
            let value = match prop.value {
                PropertyValue::Expression(_) if node.kind == 16 && prop.key == 40 => Value::Null,
                PropertyValue::Constant(v) => v,
                PropertyValue::Expression(expr) => {
                    let kept = former
                        .as_mut()
                        .and_then(|old| self.keep_property(old, at, locals));
                    match kept {
                        Some(value) => value,
                        None if self.patched.is_some() => {
                            match self.keep_patched_property(old_inst, doc_prop, at) {
                                Some(value) => {
                                    kept_by_patch = true;
                                    value
                                }
                                None => {
                                    let src = self
                                        .patched
                                        .as_ref()
                                        .map_or(u8::MAX, |(r, _)| r.props[doc_prop].alias_of);
                                    if src != u8::MAX
                                        && let Some(&value) = locals.get(src as usize)
                                    {
                                        value
                                    } else {
                                        self.eval(expr, locals)?
                                    }
                                }
                            }
                        }
                        None => self.eval(expr, locals)?,
                    }
                }
                PropertyValue::Binding(slot) => {
                    binding = Some(slot);
                    self.state.reads.push(slot);
                    *self
                        .state
                        .slots
                        .get(slot.0 as usize)
                        .ok_or(Error::InvalidReference)?
                }
                PropertyValue::Action(a) => {
                    action = Some(a);
                    Value::Null
                }
            };
            if node.kind == 28 {
                locals.push(value);
                if self.patched.is_some() {
                    self.update_patched_let_local(
                        node.locals as usize + at,
                        doc_prop,
                        at,
                        prop.value,
                        kept_by_patch,
                        old_inst,
                        value,
                    )?;
                }
            }
            if prop.key == 38 {
                condition = value;
            }
            if prop.key == 39 {
                items = value;
            }
            if prop.key == 276
                && let Some(action) = callbacks.next()
            {
                self.state.watches.push(changes::Watch {
                    instance: id,
                    property: self.state.properties.len(),
                    action,
                    selection: changes::selection(self.doc, prop.value),
                });
            }
            if node.kind == 16 && prop.key == 40 {
                revise::read_slots(self.doc, prop.value, &mut self.state.reads)?;
            }
            if prop.key != changes::WATCHED && kept_rows::is_strict(node.kind, prop.key) && !kept_rows::is_only_local(&node, saved_scope_len, prop.key) {
                self.state.dependencies.require_rebuild(&self.state.reads);
            }
            let property = self.state.properties.len();
            self.state.dependencies.add(id, property, prop.value, &mut self.state.reads);
            self.state.properties.push(EvaluatedProperty {
                key: prop.key,
                value,
                action,
                binding,
            });
        }
        self.state.instances[id as usize].properties = TableRange {
            start: if props.is_empty() { 0 } else { start },
            count: props.len() as u32,
        };
        self.enter(former, &locals);
        let children = node
            .children
            .slice(&self.doc.tree.children)
            .ok_or(Error::InvalidReference)?;
        let res = match node.kind {
            15 => self.build_branch(id, node, condition, locals, depth),
            16 => self.build_rows(id, node, items, locals, depth),
            _ => {
                let mut r = Ok(());
                for &child in children {
                    if let Err(err) = self.build(child, Some(id), locals, depth + 1) {
                        r = Err(err);
                        break;
                    }
                }
                r
            }
        };
        if let (Some((_, patched)), Some(saved)) = (self.patched.as_mut(), saved_patched) {
            patched.restore_scope(saved);
        }
        res
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn update_patched_let_local(
        &mut self,
        dst: usize,
        doc_prop: usize,
        at: usize,
        prop_value: PropertyValue,
        kept_by_patch: bool,
        old_inst: Option<usize>,
        value: Value,
    ) -> Result<()> {
        if dst >= 64 {
            self.patched.as_mut().unwrap().1.overflow_dirty = true;
            return Ok(());
        }
        let reads = self.patched.as_ref().unwrap().0;
        let alias_src = if !kept_by_patch && matches!(prop_value, PropertyValue::Expression(_)) {
            reads.props[doc_prop].alias_of
        } else {
            u8::MAX
        };
        if kept_by_patch {
            self.patched.as_mut().unwrap().1.set_clean(dst);
        } else if alias_src != u8::MAX {
            self.patched.as_mut().unwrap().1.copy_alias(dst, alias_src as usize);
        } else if let Some(oi) = old_inst {
            let old_val = self.state.properties
                [self.state.instances[oi].properties.start as usize + at]
                .value;
            if value == old_val {
                self.patched.as_mut().unwrap().1.set_clean(dst);
            } else if matches!((old_val, value), (Value::Record(_), Value::Record(_))) {
                let values = Values {
                    constants: &self.doc.constants,
                    arena: &self.state.arena,
                };
                let (reads, patched) = self.patched.as_mut().unwrap();
                match patched_reads::diff_record_fields_into(
                    reads,
                    values,
                    old_val,
                    value,
                    patched,
                )? {
                    Some((false, _, _)) => patched.set_clean(dst),
                    Some((true, ws, wl)) => patched.set_field(dst, (ws, wl)),
                    None => patched.set_whole(dst),
                }
            } else {
                let mut rem = crate::values::STRING_BYTES;
                let same = changes::identical(self.values(), old_val, value, &mut rem) == Some(true);
                let patched = &mut self.patched.as_mut().unwrap().1;
                if same {
                    patched.set_clean(dst);
                } else {
                    patched.set_whole(dst);
                }
            }
        } else {
            self.patched.as_mut().unwrap().1.set_whole(dst);
        }
        Ok(())
    }

    fn build_branch(&mut self, id: u32, node: Node, condition: Value, locals: &mut Vec<Value>, depth: usize) -> Result<()> {
        let children = node.children.slice(&self.doc.tree.children).ok_or(Error::InvalidReference)?;
        let branch = usize::from(!self.values().truth(condition)?);
        let Some(&child) = children.get(branch) else { return Ok(()) };
        let child_node = self.doc.tree.node(child).ok_or(Error::InvalidReference)?;
        if child_node.kind != 19 {
            return self.build(child, Some(id), locals, depth + 1);
        }
        for &member in child_node.children.slice(&self.doc.tree.children).ok_or(Error::InvalidReference)? {
            self.build(member, Some(id), locals, depth + 1)?;
        }
        Ok(())
    }

    fn action(&mut self, id: ActionId, locals: &mut Vec<Value>, depth: usize) -> Result<()> {
        self.action_for(id, locals, depth, None)
    }

    fn action_for(&mut self, id: ActionId, locals: &mut Vec<Value>, depth: usize, owner: Option<&str>) -> Result<()> {
        let action = self
            .doc
            .program
            .actions
            .get(id.0 as usize)
            .ok_or(Error::InvalidReference)?;
        if action.exclusive {
            let key = Exclusive(id, self.target, owner.map(Into::into));
            if self.state.pending.is_active(&key) {
                return Ok(());
            }
            let previous = self.exclusive.replace(key);
            let result = self.ops(action.ops, locals, depth);
            self.exclusive = previous;
            return result;
        }
        self.ops(action.ops, locals, depth)
    }

    fn ops(&mut self, range: TableRange, locals: &mut Vec<Value>, depth: usize) -> Result<()> {
        let bounded = self.trust != Trust::App && !self.budget.in_action();
        if bounded {
            self.budget.begin_action();
        }
        let result = self.run_blocks(range, locals, depth);
        if bounded {
            self.budget.end_action();
        }
        result
    }

    fn action_step(&mut self) -> Result<()> {
        self.budget.charge(1)?;
        self.action_steps += 1;
        if self.action_steps > 100_000 {
            return Err(Error::Limit("action instruction limit"));
        }
        Ok(())
    }

    fn run_blocks(
        &mut self,
        mut range: TableRange,
        locals: &mut Vec<Value>,
        depth: usize,
    ) -> Result<()> {
        while let ActionStep::Jump(target) = self.execute(range, locals, depth)? {
            self.action_step()?;
            range = self
                .doc
                .program
                .actions
                .get(target.0 as usize)
                .ok_or(Error::InvalidReference)?
                .ops;
        }
        Ok(())
    }

    fn execute(
        &mut self,
        range: TableRange,
        locals: &mut Vec<Value>,
        depth: usize,
    ) -> Result<ActionStep> {
        if depth >= 64 {
            return Err(Error::Limit("action depth"));
        }
        let ops = range
            .slice(&self.doc.program.operations)
            .ok_or(Error::InvalidReference)?;
        for op in ops {
            self.action_step()?;
            if locals.len() > 255 {
                return Err(Error::Limit("action locals"));
            }
            match *op {
                ActionOp::Set(id, expr) => {
                    let value = self.eval(expr, locals)?;
                    self.assign(id, value)?;
                }
                ActionOp::Append(slot, expr) => self.edit_list(slot, expr, true, locals)?,
                ActionOp::Remove(slot, expr) => self.edit_list(slot, expr, false, locals)?,
                ActionOp::SetField(slot, index, key, expr) => {
                    self.edit_member(slot, index, Some(key), expr, locals)?
                }
                ActionOp::SetIndex(slot, index, expr) => {
                    self.edit_member(slot, index, None, expr, locals)?
                }
                ActionOp::Animate(duration, body) => {
                    let prior = self.animation_ms;
                    self.animation_ms = prior.max(duration);
                    let scope = locals.len();
                    let result = self.execute(body, locals, depth + 1)?;
                    self.animation_ms = prior;
                    if !matches!(result, ActionStep::Finished) {
                        return Ok(result);
                    }
                    locals.truncate(scope);
                }
                ActionOp::Timer(kind, delay, key, target, body) => {
                    self.schedule(kind, delay, key, target, body, locals, depth)?
                }
                ActionOp::CancelTimer(expr) => {
                    let handle = self.eval(expr, locals)?;
                    self.cancel_timer(handle)?;
                }
                ActionOp::AwaitHost(ref call, ref site) => {
                    return self.suspend(std::slice::from_ref(call), false, false, site, locals);
                }
                ActionOp::AwaitGroup(race, branches, ref site) => {
                    let calls = branches
                        .slice(&self.doc.program.branches)
                        .ok_or(Error::InvalidReference)?;
                    return self.suspend(calls, true, race, site, locals);
                }
                ActionOp::Host(ref call) => {
                    let name = self
                        .doc
                        .functions
                        .get(call.function as usize)
                        .and_then(|id| self.doc.constants.string(*id));
                    let is_pass = matches!(name, Some("ui.pass" | "plugin.passKey"))
                        && call.arguments.count == 0;
                    let bound = match self.hosts.get(
                        call.function,
                        Kind::Action,
                        call.arguments.count as usize,
                        self.trust,
                    ) {
                        Ok(_) => true,
                        Err(Error::UnboundFunction(_)) if is_pass => false,
                        Err(Error::UnboundFunction(id))
                            if self.trust == Trust::App
                                && (id as usize) < self.doc.functions.len()
                                && self.hosts.environment.as_ref()
                                    .and_then(|env| env.library_host.as_ref())
                                    .is_some_and(|host| host.allows_missing_actions()) => continue,
                        Err(error) => return Err(error),
                    };
                    let args = self.arguments(call.arguments, locals)?;
                    if let Some(name) = name {
                        self.journal(Moment::Called { name, arguments: &args });
                        if is_pass {
                            self.state.passed = true;
                            if !bound {
                                continue;
                            }
                        }
                        if name == "time.cancelAwaits" && args.is_empty() {
                            self.cancel_awaits();
                        }
                        if name == "p2d.setTile"
                            && let Some(link) = &self.hosts.game_queries
                            && let Ok(game) = link.lock()
                        {
                            game.plan(&args, Values { constants: &self.doc.constants, arena: &self.state.arena });
                        }
                        if name == "g3d.sculpt" && self.hosts.sculpts.is_new() {
                            let values = Values { constants: &self.doc.constants, arena: &self.state.arena };
                            if let Some(scene) = self.hosts.scene_called(name, &args, values)? {
                                scene.action(name, &args, values);
                            }
                        }
                    }
                    #[cfg(feature = "probe")]
                    let clock_order = self.next_clock_order()?;
                    self.state.animation_ms = self.state.animation_ms.max(self.animation_ms);
                    self.state.effects.push(Effect::Action {
                        direct: false,
                        function: call.function,
                        args,
                        #[cfg(feature = "probe")]
                        clock_order,
                    });
                }
                ActionOp::Emit(name, args) => {
                    let mut args = self.arguments(args, locals)?;
                    let label = self.doc.constants.string(name).ok_or(Error::InvalidReference)?;
                    if self.handler_depth < 8
                        && let Some(h) = self.doc.handler(label)
                    {
                        self.journal(Moment::Handled { name: label, arguments: &args });
                        if self.state.records_handlers {
                            self.state.effects.push(Effect::Handled { name, args: args.clone() });
                        }
                        args.resize(h.parameters as usize, Value::Null);
                        let caller = (self.target.take(), self.exclusive.take());
                        self.handler_depth += 1;
                        let result = self.action(h.action, &mut args, depth + 1);
                        self.handler_depth -= 1;
                        (self.target, self.exclusive) = caller;
                        result?;
                    } else {
                        self.journal(Moment::Emitted { name: label, arguments: &args });
                        self.state.animation_ms = self.state.animation_ms.max(self.animation_ms);
                        self.state.effects.push(Effect::Emit { name, args, direct: false, next_identity: self.ids.next() });
                    }
                }
                ActionOp::Toggle(id) => {
                    let value = *self
                        .state
                        .slots
                        .get(id.0 as usize)
                        .ok_or(Error::InvalidReference)?;
                    self.assign(id, Value::Bool(!self.values().truth(value)?))?;
                }
                ActionOp::SetLocal(index, expr) => {
                    if index == 255 {
                        continue;
                    }
                    let value = self.eval(expr, locals)?;
                    let index = index as usize;
                    if locals.len() <= index {
                        locals.resize(index + 1, Value::Null);
                    }
                    locals[index] = value;
                }
                ActionOp::Bind(expr) => {
                    if locals.len() >= 255 {
                        return Err(Error::Limit("action locals"));
                    }
                    let v = self.eval(expr, locals)?;
                    locals.push(v);
                }
                ActionOp::If(expr, yes, no) => {
                    let value = self.eval(expr, locals)?;
                    let branch = if self.values().truth(value)? { yes } else { no };
                    let scope = locals.len();
                    let result = self.execute(branch, locals, depth + 1)?;
                    if !matches!(result, ActionStep::Finished) {
                        return Ok(result);
                    }
                    locals.truncate(scope);
                }
                ActionOp::Jump(action) => return Ok(ActionStep::Jump(action)),
            }
        }
        Ok(ActionStep::Finished)
    }
}

impl<'a> Session<'a> {
    pub fn open(document: Document<'a>, trust: Trust) -> Result<Self> {
        Self::open_with_state(document, trust, &[])
    }

    pub fn open_with_state(
        document: Document<'a>,
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
    ) -> Result<Self> {
        Self::create(document.into(), trust, initial, None, &[], false, None).map(|session| *session)
    }

    pub fn open_with_host(
        document: Document<'a>,
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        bindings: &[crate::host::NamedBinding<'_, 'a>],
    ) -> Result<Self> {
        Self::create(document.into(), trust, initial, None, bindings, true, None).map(|session| *session)
    }

    pub fn open_with_environment(
        document: impl Into<Arc<Document<'a>>>,
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        bindings: &[crate::host::NamedBinding<'_, 'a>],
        environment: Environment<'a>,
    ) -> Result<Self> {
        Self::open_with_environment_and_chunks(document, trust, initial, None, bindings, environment)
    }

    pub fn open_with_environment_and_chunks(
        document: impl Into<Arc<Document<'a>>>,
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        streamed: Option<StreamedSlots<'_>>,
        bindings: &[crate::host::NamedBinding<'_, 'a>],
        environment: Environment<'a>,
    ) -> Result<Self> {
        Self::create(
            document.into(),
            trust,
            initial,
            streamed,
            bindings,
            true,
            Some(Box::new(environment)),
        )
        .map(|session| *session)
    }

    #[cfg(test)]
    pub(crate) fn calls(&mut self) -> &mut crate::vm::Calls {
        &mut self.calls
    }

    pub fn replace_bindings(&mut self, bindings: &[crate::host::NamedBinding<'_, 'a>]) -> Result<()> {
        self.hosts.replace_bindings(Hosts::resolve(&self.document, bindings)?);
        self.calls = Default::default();
        Ok(())
    }

    pub fn used_host_values(&self) -> bool {
        self.calls.used_host()
    }

    pub fn refresh_environment(&mut self, environment: Environment<'a>) -> Result<()> {
        self.calls = Default::default();
        let keep_rows = self.has_lazy_rows() && environment.forms.is_none();
        let before = self
            .active_document_scope()
            .map(crate::document_scope::DocumentScope::id);
        let previous = self.hosts.environment.replace(Box::new(environment));
        if let Err(e) = self.run(&[Event::Refresh], &[], keep_rows) {
            self.hosts.environment = previous;
            self.calls = Default::default();
            return Err(e);
        }
        self.reset_scope_clock(before);
        self.settle();
        self.environment_revision = self.revision;
        Ok(())
    }

    pub(crate) fn create(
        document: Arc<Document<'a>>,
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        streamed: Option<StreamedSlots<'_>>,
        bindings: &[crate::host::NamedBinding<'_, 'a>],
        live_sources: bool,
        environment: Option<Box<Environment<'a>>>,
    ) -> Result<Box<Self>> {
        if trust != Trust::App {
            return Err(Error::AccessDenied);
        }
        Self::start(
            document,
            trust,
            initial,
            streamed,
            bindings,
            live_sources,
            environment,
        )
    }

    fn start(
        document: Arc<Document<'a>>,
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        streamed: Option<StreamedSlots<'_>>,
        bindings: &[crate::host::NamedBinding<'_, 'a>],
        live_sources: bool,
        mut environment: Option<Box<Environment<'a>>>,
    ) -> Result<Box<Self>> {
        let opening = environment
            .as_deref_mut()
            .and_then(|env| env.opening_sources.take());
        let mut hosts = Hosts::resolve(&document, bindings)?;
        if let Some(limit) = environment.as_ref().and_then(|env| env.element_limit) {
            hosts.element_limit = limit;
        }
        hosts.environment = environment;
        let mut frame = FrameState::opening(&document);
        let mut spare = Tables::default();
        if trust == Trust::App && streamed.is_some()
            && let Ok(Some(buffers)) = ROW_BUFFERS.try_with(std::cell::Cell::take)
        {
            frame.instances = buffers.current.instances;
            spare.instances = buffers.spare.instances;
            frame.properties = buffers.current.properties;
            spare.properties = buffers.spare.properties;
            frame.locals = buffers.current.locals;
            spare.locals = buffers.spare.locals;
            frame.arena = Arena::with_row_items(buffers.items);
        }
        frame.arena.app = trust == Trust::App;
        frame.arena.forms = hosts
            .environment
            .as_deref()
            .and_then(|env| env.forms.clone());
        for &(slot, input) in initial {
            let value = input.value(&document.constants, &mut frame.arena)?;
            *frame
                .slots
                .get_mut(slot.0 as usize)
                .ok_or(Error::InvalidReference)? = value;
        }
        if let Some(streamed) = streamed {
            let snapshot = hosts
                .environment
                .as_deref_mut()
                .and_then(|env| env.snapshot.take())
                .filter(|_| trust == Trust::App);
            for &(slot, total) in streamed.slots {
                let target = frame
                    .slots
                    .get_mut(slot.0 as usize)
                    .ok_or(Error::InvalidReference)?;
                if let Some(read) = &snapshot
                    && let Some(value) =
                        Snapshot::open(&document.constants, &mut frame.arena, read, slot, total)
                {
                    *target = value;
                    continue;
                }
                let value = packed::import_streamed_list(
                    &document.constants,
                    &mut frame.arena,
                    total,
                    |start, count, buf| (streamed.fetch)(slot, start, count, buf),
                )?;
                *target = value;
            }
        }
        let imported = (frame.arena.mark(), frame.arena.used_bytes());
        if trust != Trust::App {
            frame.usage = restricted::StateUsage::admit(
                Values {
                    constants: &document.constants,
                    arena: &frame.arena,
                },
                &frame.slots,
            )?;
        }
        let mut turn = Turn {
            ids: Identities::new(1),
            windows: HashMap::new(),
            animation_ms: 0,
            action_steps: 0,
            handler_depth: 0,
            exclusive: None,
            prior: None,
            target: None,
            observed: None,
            before: None,
            patched: None,
            doc: &document,
            hosts: &hosts,
            trust,
            state: &mut frame,
            budget: Budget::for_trust(trust),
        };
        if live_sources {
            turn.sources(opening.as_deref(), 0, false, None)?;
        }
        turn.build_page()?;
        turn.budget.check_time()?;
        let next_identity = turn.ids.next();
        let calls = turn.budget.take_calls();
        frame.written.clear();
        let settled = settle::Settled::new(&frame.arena, imported.0, imported.1);
        Ok(Self::opened(document, trust, hosts, frame, spare, (settled, next_identity, calls), live_sources))
    }

    #[inline(never)]
    fn opened(
        document: Arc<Document<'a>>,
        trust: Trust,
        hosts: Hosts<'a>,
        frame: Box<FrameState>,
        spare: Tables,
        opening: (settle::Settled, u64, crate::vm::Calls),
        live_sources: bool,
    ) -> Box<Self> {
        let (settled, next_identity, calls) = opening;
        let facts = document.facts();
        let heard = facts.heard;
        let has_appearance = facts.has_appearance;
        let loads_more = facts.loads_more;
        Box::new(Self {
            heard,
            has_appearance,
            loads_more,
            appeared: None,
            published_size: None,
            settled,
            compact_at: frame.arena.compaction_threshold(),
            projecting: false,
            telling: false,
            overlays: Vec::new(),
            document_scope: None,
            scope_clock: f64::NEG_INFINITY,
            scope_origin: None,
            draws_named_effects: false,
            effects_to_host: false,
            projects_changes: false,
            batches_activations: false,
            keeps_measured: false,
            environment_revision: 1,
            slot_revisions: vec![1; document.slots.len()],
            last_list_edit: None,
            source_floor: 0,
            hosts,
            live_sources,
            next_identity,
            document,
            trust,
            frame,
            spare,
            identities: Default::default(),
            places: crate::hashing::Map::default(),
            protected: crate::hashing::Set::default(),
            revision: 1,
            tree_revision: 1,
            tree_before: 1,
            changed_revision: 1,
            projected_revision: Default::default(),
            projected_dirty: Vec::new(),
            projected_keys: Default::default(),
            projected_paint: true,
            list_patch_base: 1,
            row_window_base: 1,
            row_resource_base: 1,
            prepared_text: Default::default(),
            text_palette: Default::default(),
            plans: Default::default(),
            calls,
        })
    }

    pub fn evaluate<T>(
        &mut self,
        expr: ExprId,
        arguments: &[Input<'_>],
        read: impl FnOnce(Values<'_>, Value) -> Result<T>,
    ) -> Result<T> {
        if arguments.len() > 255 {
            return Err(Error::Limit("expression arguments"));
        }
        let mark = self.frame.arena.mark();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut remaining = crate::values::STATE_BYTES;
            let locals = arguments
                .iter()
                .map(|v| {
                    v.import(
                        &self.document.constants,
                        &mut self.frame.arena,
                        &mut remaining,
                        1,
                    )
                })
                .collect::<Result<Vec<_>>>()?;
            let mut budget = Budget::for_trust(self.trust);
            if expr.0 as usize >= self.document.program.expressions.len() {
                return Err(Error::InvalidReference);
            }
            let span = crate::probe::evaluation(expr);
            let value = Machine {
                hosts: &self.hosts,
                document: &self.document,
                arena: &mut self.frame.arena,
                trust: self.trust,
                slots: &self.frame.slots,
                budget: &mut budget,
                reads: &mut Vec::new(),
                stack: &mut Vec::new(),
            }
            .eval(expr, &locals)?;
            drop(span);
            budget.check_time()?;
            read(self.values(), value)
        }));
        self.frame.arena.rewind(mark);
        result.unwrap_or(Err(Error::PageFault))
    }

    pub fn theme(&self, dark: bool) -> crate::display::Theme {
        let mut theme = crate::display::Theme::standard(dark);
        if let Some(env) = &self.hosts.environment {
            theme = theme.with_palette(&env.palette);
            theme.compact = env.compact;
        }
        theme.with_desktop_defaults()
    }

    pub(crate) fn game_queries(&self) -> Option<crate::host::GameLink> {
        self.hosts.game_queries.clone()
    }

    pub fn scene_keys(&self) -> Option<std::sync::MutexGuard<'_, [crate::controls::held_keys::HeldKeys; 2]>> {
        self.hosts.scene_keys.get_or_init(Default::default).lock().ok()
    }

    pub fn mounted_scene(&self, identity: u64) -> Option<std::sync::Arc<dyn crate::host::SceneHost>> {
        self.hosts.scene_for(Some(identity)).ok()?
    }

    pub fn opening_scene(&self, identity: u64) -> Option<std::sync::Arc<dyn crate::host::SceneHost>> {
        self.hosts.opening_scene(identity)
    }

    pub fn bind_scenes(
        &self,
        hosts: Vec<(u64, std::sync::Weak<dyn crate::host::SceneHost>)>,
        visible: bool,
    ) -> Result<()> {
        self.hosts
            .bind_scene(crate::host::SceneLink::Mounted { hosts, visible })
    }

    pub fn scene_call<T>(&self, name: &str, arguments: &[Input<'_>], action: bool, answer: impl FnOnce(Values<'_>, Value) -> T) -> Result<T> {
        if arguments.len() > 16 || !self.hosts.has_physics_call(name) && !self.document.functions.iter().any(|&id| self.document.constants.string(id) == Some(name)) {
            return Err(Error::InvalidReference);
        }
        let constants = &self.document.constants;
        let mut arena = Arena::default();
        let args = arguments.iter().map(|arg| arg.value(constants, &mut arena)).collect::<Result<Vec<_>>>()?;
        let mut call = crate::host::LibraryCall::new(constants, &mut arena);
        if name.starts_with("g3d.") {
            let host = self.hosts.scene_called(name, &args, call.values())?.ok_or(Error::InvalidReference)?;
            if action { host.action(name, &args, call.values()); } else { host.resolve(name, &args, &mut call)?; }
        } else if name.starts_with("p2d.") {
            let link = self.hosts.game_queries.as_ref().ok_or(Error::InvalidReference)?;
            let host = link.lock().map_err(|_| Error::PageFault)?;
            if action { host.perform(name, &args, call.values()); } else { host.query(name, &args, self.trust, &mut call)?; }
        } else {
            return Err(Error::InvalidReference);
        }
        let value = call.taken().unwrap_or(Value::Null);
        Ok(answer(Values { constants, arena: &arena }, value))
    }

    pub fn scene_moving(&self) -> bool {
        self.scene_due().is_some()
    }

    pub(crate) fn scene_due(&self) -> Option<f64> {
        self.hosts.scene().ok()??.wants_frame(self.has_handler("tick"), self.has_handler("fixedTick"))
    }

    pub fn scene_listener(&self) -> Option<([[f32; 3]; 3], bool)> {
        self.hosts.scene().ok()??.listener()
    }

    pub fn sound_position(&self, identity: u64) -> Option<[f32; 3]> {
        self.hosts.scene().ok()??.sound_position(identity)
    }

    pub(crate) fn mounted_scenes(&self) -> Vec<(u64, std::sync::Arc<dyn crate::host::SceneHost>)> {
        self.hosts.mounted_scenes()
    }

    pub(crate) fn pointer_in_scene(&self, identity: u64, point: [f64; 2], phase: u32) -> Option<(String, [f64; 3])> {
        self.mounted_scene(identity)?.pointer(point, phase)
    }

    pub fn scene_pointer(&self, point: [f64; 2], phase: u32) -> Option<(String, [f64; 3])> {
        self.hosts.scene().ok()??.pointer(point, phase)
    }

    pub fn has_visible_scene(&self) -> bool {
        self.hosts.has_visible_scene()
    }

    pub fn has_scene(&self) -> bool {
        self.hosts.scene().ok().flatten().is_some()
    }

    pub fn document_scope(&self) -> Option<&crate::document_scope::DocumentScope> {
        self.document_scope.as_ref().map(|membership| &membership.scope)
    }

    pub fn attach_scope(&mut self, scope: &crate::document_scope::DocumentScope) -> bool {
        scope.attach(self)
    }

    pub fn detach_scope(&mut self, scope: &crate::document_scope::DocumentScope) {
        scope.detach(self);
    }

    pub(crate) fn attached_scope_membership(&self) -> Option<&crate::document_scope::ScopeMembership> {
        self.document_scope.as_ref()
    }

    pub(crate) fn set_scope_membership(
        &mut self,
        membership: Option<crate::document_scope::ScopeMembership>,
    ) {
        let before = self
            .active_document_scope()
            .map(crate::document_scope::DocumentScope::id);
        self.document_scope = membership;
        self.reset_scope_clock(before);
    }

    pub fn active_document_scope(&self) -> Option<&crate::document_scope::DocumentScope> {
        self.environment_scope().or_else(|| self.document_scope())
    }

    pub fn environment_scope(&self) -> Option<&crate::document_scope::DocumentScope> {
        self.hosts
            .environment
            .as_deref()
            .and_then(|env| env.document_scope.as_ref())
    }

    pub(crate) fn inherit_document_scope(&mut self, previous: &mut Self) {
        let scope = previous.hosts.environment.as_deref_mut().and_then(|env| env.document_scope.take());
        self.set_environment_scope(scope);
        self.set_scope_membership(previous.document_scope.take());
    }

    pub fn set_environment_scope(&mut self, scope: Option<crate::document_scope::DocumentScope>) {
        let before = self
            .active_document_scope()
            .map(crate::document_scope::DocumentScope::id);
        if let Some(env) = self.hosts.environment.as_deref_mut() {
            env.document_scope = scope;
        } else if let Some(scope) = scope {
            self.hosts.environment = Some(Box::new(Environment::default().with_document_scope(scope)));
        }
        self.reset_scope_clock(before);
    }

    pub(crate) fn clear_environment_scope(&mut self, scope: &crate::document_scope::DocumentScope) {
        let before = self
            .active_document_scope()
            .map(crate::document_scope::DocumentScope::id);
        if let Some(env) = self.hosts.environment.as_deref_mut()
            && env
                .document_scope
                .as_ref()
                .is_some_and(|current| current.id() == scope.id())
        {
            env.document_scope = None;
        }
        self.reset_scope_clock(before);
    }

    fn reset_scope_clock(&mut self, before: Option<u64>) {
        let after = self
            .active_document_scope()
            .map(crate::document_scope::DocumentScope::id);
        if before != after {
            self.scope_origin = None;
            self.scope_clock = f64::NEG_INFINITY;
            if after.is_some() && self.frame.pending.now > 0.0 {
                self.set_scope_clock(self.frame.pending.now);
            }
        }
    }

    pub(crate) fn has_document_scope(&self) -> bool {
        self.active_document_scope().is_some()
    }

    pub(crate) fn set_scope_clock(&mut self, now: f64) {
        if !now.is_finite() {
            return;
        }
        self.scope_clock = self.scope_clock.max(now);
        if self.scope_origin.is_none()
            && let Some(scope) = self.active_document_scope()
        {
            self.scope_origin = Some((scope.elapsed(), self.scope_clock));
        }
    }

    fn scope_elapsed(&self) -> f64 {
        let now = self.frame.pending.now.max(self.scope_clock);
        match self.scope_origin {
            Some((base, origin)) if now.is_finite() => base + (now - origin).max(0.0),
            Some((base, _)) => base,
            None => now,
        }
    }

    pub fn has_handler(&self, name: &str) -> bool {
        self.document.handler(name).is_some()
    }

    pub fn has_function(&self, name: &str) -> bool {
        self.document
            .functions
            .iter()
            .any(|&id| self.document.constants.string(id) == Some(name))
    }

    pub fn effect_function_name(&self, effect: &Effect) -> Option<&str> {
        let Effect::Action { function, .. } = effect else {
            return None;
        };
        let id = self.document.functions.get(*function as usize)?;
        self.document.constants.string(*id)
    }

    pub fn is_pass_effect(&self, effect: &Effect) -> bool {
        matches!(
            self.effect_function_name(effect),
            Some("ui.pass" | "plugin.passKey")
        )
    }

    pub fn pass_event(&mut self) {
        self.frame.passed = true;
    }

    pub(crate) fn take_pass(&mut self) -> bool {
        std::mem::take(&mut self.frame.passed)
    }

    pub(crate) fn offer_handler(
        &mut self,
        name: &str,
        arguments: &[Input<'_>],
        direct: bool,
    ) -> Result<bool> {
        if !self.has_handler(name) {
            return Ok(false);
        }
        let outer = std::mem::replace(&mut self.frame.passed, false);
        let event = if direct {
            Event::UserHandler(name, arguments)
        } else {
            Event::Handler(name, arguments)
        };
        let result = self.step(&[event]);
        let passed = self.frame.passed;
        self.frame.passed = outer;
        result?;
        Ok(!passed)
    }

    pub fn advance_scene(&mut self, now: f64) -> Result<()> {
        self.advance_scene_with_physics(None, now)
    }

    pub fn advance_scene_with_physics(&mut self, drawing: Option<&crate::display::Scene>, now: f64) -> Result<()> {
        let Some(scene) = self.hosts.scene()? else { return Ok(()) };
        let fixed = self.has_handler("fixedTick");
        let ticking = self.has_handler("tick");
        let shared = (fixed || ticking) && drawing.is_some_and(|scene| scene.physics_drives_clock(ticking));
        self.project(|session| {
            let mut run = |dt| session.step(&[Event::Handler("fixedTick", &[Input::Double(dt)])]);
            let callback: Option<&mut dyn FnMut(f64) -> Result<()>> = if fixed && !shared { Some(&mut run) } else { None };
            if let Some(elapsed) = scene.advance(now, callback)? && ticking && !shared {
                session.step(&[Event::Handler("tick", &[Input::Double(elapsed)])])?;
            }
            for event in scene.take_events() {
                use crate::host::SceneEvent;
                match event {
                    SceneEvent::Physics { handler, bodies, impulse } if session.has_handler(handler) => {
                        let args: Vec<_> = bodies.iter().map(|id| Input::Text(id)).chain(impulse.map(Input::Double)).collect();
                        session.step(&[Event::Handler(handler, &args)])?;
                    }
                    SceneEvent::Collision(a, b, speed) if session.has_handler("collide3d") => {
                        session.step(&[Event::Handler("collide3d", &[Input::Text(&a), Input::Text(&b), Input::Double(speed)])])?;
                    }
                    SceneEvent::Frozen(reason) if session.has_handler("budget3d") => {
                        session.step(&[Event::Handler("budget3d", &[Input::Text(&reason)])])?;
                    }
                    SceneEvent::Sensor(sensor, other) if session.has_handler("sensor3d") => {
                        session.step(&[Event::Handler("sensor3d", &[Input::Text(&sensor), Input::Text(&other)])])?;
                    }
                    SceneEvent::Break(id, kind, amount) if session.has_handler("physicsBreak3d") => {
                        session.step(&[Event::Handler("physicsBreak3d", &[Input::Text(&id), Input::Text(kind), Input::Double(amount)])])?;
                    }
                    SceneEvent::Arrive(id) if session.has_handler("arrive3d") => {
                        session.step(&[Event::Handler("arrive3d", &[Input::Text(&id)])])?;
                    }
                    SceneEvent::Animation(name, id, clip) if session.has_handler("animationEvent") => {
                        session.step(&[Event::Handler("animationEvent", &[Input::Text(&name), Input::Text(&id), Input::Text(&clip)])])?;
                    }
                    SceneEvent::Settled if session.has_handler("settle3d") => session.step(&[Event::Handler("settle3d", &[])])?,
                    _ => (),
                }
            }
            Ok(())
        })
    }

    pub(crate) fn physics_sources(&self) -> impl Iterator<Item = (SlotId, u64, &str, &[Value])> {
        self.document.sources.iter().zip(&self.frame.subscriptions).filter_map(|(source, sub)| {
            let name = self.document.constants.string(self.document.functions[source.call.function as usize])?;
            matches!(name, "p2d.position" | "p2d.angle" | "p2d.positions").then_some((source.slot, sub.generation, name, sub.args.as_slice()))
        })
    }

    pub fn advance_physics(&mut self, drawing: Option<&crate::display::Scene>, now: f64) -> Result<()> {
        match drawing.and_then(|scene| scene.physics_worlds()) {
            Some(worlds) => self.project(|session| crate::display::advance_physics(&worlds, session, now)),
            None => Ok(()),
        }
    }

    pub(crate) fn heard(&self) -> crate::display::PhysicsHeard {
        self.heard
    }

    pub fn trust(&self) -> Trust {
        self.trust
    }

    pub fn vector(&self, picture: u32) -> Option<&crate::document::Picture<'a>> {
        self.document.vectors().get(picture as usize)
    }

    pub fn meta(&self, name: &str) -> Value {
        match self.document.meta {
            Some(meta @ Value::Record(_)) => self.values().lookup(meta, name).unwrap_or(Value::Null),
            _ => Value::Null,
        }
    }

    pub fn declines_focus(&self) -> bool {
        self.meta("acceptsFocus") != Value::Null && !self.values().truth(self.meta("acceptsFocus")).unwrap_or(true)
    }

    pub fn keeps_timers(&self) -> bool {
        self.trust() == Trust::App && self.values().truth(self.meta("keepsTimers")).unwrap_or(false)
    }

    pub fn meta_text(&self, name: &str) -> Option<&str> {
        let Value::String(text) = self.meta(name) else { return None };
        self.values().string(text).ok()
    }

    pub fn document(&self) -> &Document<'a> {
        &self.document
    }
    pub fn values(&self) -> Values<'_> {
        Values {
            constants: &self.document.constants,
            arena: &self.frame.arena,
        }
    }
    pub fn state(&self) -> &[Value] {
        &self.frame.slots
    }
    pub fn next_identity(&self) -> u64 {
        self.next_identity
    }
    pub fn instances(&self) -> &[Instance] {
        &self.frame.instances
    }
    pub fn instance_locals(&self, at: u32) -> Option<&[Value]> {
        self.instances().get(at as usize)?.locals.slice(&self.frame.locals)
    }
    pub fn properties(&self) -> &[EvaluatedProperty] {
        &self.frame.properties
    }
    pub(crate) fn environment_revision(&self) -> u64 {
        self.environment_revision
    }
    pub(crate) fn environment(&self) -> Option<&Environment<'a>> {
        self.hosts.environment.as_deref()
    }
    pub(crate) fn has_table(&self) -> bool {
        self.hosts.environment.as_deref().is_some_and(|env| env.has_table)
    }

    pub(crate) fn prepare_text_palette(&self, source: &crate::display::Theme) {
        let mut palette = self.text_palette.take();
        if palette.as_ref().is_none_or(|theme| theme.generation() != source.generation()) {
            palette = Some(Box::new(source.clone()));
        }
        self.text_palette.set(palette);
    }

    pub fn with_text_palette<R>(
        &self,
        source: Option<&crate::display::Theme>,
        use_palette: impl FnOnce(&mut crate::display::Theme) -> R,
    ) -> Option<R> {
        if let Some(theme) = source {
            self.prepare_text_palette(theme);
        }
        let mut palette = self.text_palette.take()?;
        let result = use_palette(&mut palette);
        self.text_palette.set(Some(palette));
        Some(result)
    }

    pub(crate) fn release_prepared_text(&mut self, all: bool) {
        if let Some(text) = self.prepared_text.get_mut() {
            text.replaced(all);
        }
    }

    pub fn prepared_text<T: Default + Send + 'static>(&self, replaced: fn(&mut T, bool)) -> Option<&T> {
        let owner = self.prepared_text.get_or_init(|| {
            Box::new(PageText {
                owner: T::default(),
                replaced,
            })
        });
        (owner.as_ref() as &dyn std::any::Any)
            .downcast_ref::<PageText<T>>()
            .map(|page| &page.owner)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn evaluations(&self) -> u64 {
        self.frame.evaluations
    }

    pub fn row_updates(&self) -> u64 {
        self.frame.row_updates
    }

    pub fn protected_ancestor(&self, instance: u32) -> bool {
        crate::controls::field_capture::protected_ancestor(self, instance as usize)
    }

    pub fn has_protected(&self) -> bool {
        !self.protected.is_empty()
    }

    pub fn is_protected(&self, id: InstanceId) -> bool {
        !self.protected.is_empty() && self.protected.contains(&id)
    }

    pub fn protect(&mut self, id: InstanceId, protected: bool) -> bool {
        let index = self.frame.instances.iter().position(|item| item.identity == id);
        let changed = if protected {
            index.is_some() && self.protected.insert(id)
        } else {
            self.protected.remove(&id)
        };
        if !changed {
            return false;
        }
        if let Some(index) = index.and_then(|at| u32::try_from(at).ok()) {
            self.frame.paint_only = true;
            self.frame.changed = Some(vec![index]);
            self.frame.altered = Some(vec![index]);
            self.frame.compact_changes = None;
            self.frame.rearranged = None;
            self.frame.kept.clear();
            self.accept_revision_with_protection(self.revision + 1, true);
        }
        true
    }

    pub(crate) fn is_unchanged_since(&self, since: u64) -> bool {
        self.changed_revision <= since
    }

    pub fn elements_unchanged_since(&self, since: u64) -> bool {
        (self.tree_revision..=self.revision).contains(&since)
    }

    pub fn elements_follow(&self, since: u64) -> bool {
        since < self.revision && since >= if self.tree_revision == self.revision { self.tree_before } else { self.revision - 1 }
    }

    fn accept_quiet_revision(&mut self, revision: u64) {
        let tree = (self.tree_revision, self.tree_before);
        self.accept_revision(revision);
        (self.tree_revision, self.tree_before) = tree;
    }

    fn kept_elements(&self) -> bool {
        self.frame.paint_only && self.frame.changed.as_ref().is_some_and(Vec::is_empty)
    }

    fn accept_revision(&mut self, revision: u64) {
        self.accept_revision_with_protection(revision, false);
    }

    fn accept_revision_with_protection(&mut self, revision: u64, protection_changed: bool) {
        self.release_prepared_text(protection_changed);
        self.row_window_base = revision;
        self.row_resource_base = revision;
        if !self.protected.is_empty() {
            let instances = &self.frame.instances;
            if self.protected.len() == 1 {
                if let Some(&id) = self.protected.iter().next()
                    && !instances.iter().any(|item| item.identity == id)
                {
                    self.protected.clear();
                }
            } else {
                let goal = self.protected.len();
                let mut kept = crate::hashing::Set::with_capacity_and_hasher(goal, Default::default());
                for item in instances {
                    if self.protected.contains(&item.identity) {
                        kept.insert(item.identity);
                        if kept.len() == goal {
                            break;
                        }
                    }
                }
                if kept.len() < goal {
                    self.protected = kept;
                }
            }
        }
        self.tree_before = std::mem::replace(&mut self.tree_revision, revision);
        let previous = std::mem::replace(&mut self.revision, revision);
        if self.changed() != Some(&[]) || self.altered().is_some_and(|altered| !altered.is_empty()) {
            self.changed_revision = revision;
        }
        let Some(start) = self.projected_revision.get() else { return };
        if previous == start {
            self.projected_dirty.clear();
            self.projected_paint = true;
        }
        let changed = self.frame.changed.as_ref().or_else(|| {
            let (at, changed) = self.frame.compact_changes.as_ref()?;
            (*at == revision).then_some(changed)
        });
        let Some(changed) = changed else {
            self.projected_revision.set(None);
            return;
        };
        if changed.is_empty() { return; }
        self.projected_paint &= self.frame.paint_only;
        self.projected_dirty.extend_from_slice(changed);
        if self.projected_dirty.len() > self.frame.instances.len() {
            self.projected_dirty.sort_unstable();
            self.projected_dirty.dedup();
        }
    }

    pub fn previous_elements(&self, since: Option<u64>) -> Option<Vec<InstanceId>> {
        let (start, keys) = self.projected_keys.take()?;
        if since != Some(start) || self.revision <= start || self.elements_follow(start) {
            self.identities.set(keys.recycle());
            return None;
        }
        keys.previous(self.instances(), self.values()).ok()
    }

    pub fn host_changes(&self, since: Option<u64>) -> Option<(&[u32], bool)> {
        let start = self.projected_revision.replace(Some(self.revision))?;
        (since == Some(start)).then_some((&self.projected_dirty, self.projected_paint))
    }

    pub fn changed(&self) -> Option<&[u32]> {
        self.frame.changed.as_deref()
    }

    pub(crate) fn altered(&self) -> Option<&[u32]> {
        self.frame.altered.as_deref()
    }

    pub(crate) fn kept(&self) -> &[kept_rows::Kept] {
        let known = self.frame.changed.is_some() || self.frame.altered.is_some();
        if known { &self.frame.kept } else { &[] }
    }

    pub fn rearranged(&self) -> Option<&Rearranged> {
        self.frame.rearranged.as_ref()
    }

    pub fn only_row_windows_since(&self, revision: u64) -> bool {
        (self.row_window_base..self.revision).contains(&revision)
            && self.rearranged().is_some_and(|change| !change.from_list_ops && change.dirty.is_empty())
    }

    pub fn row_resources_follow(&self, revision: u64) -> bool {
        (self.row_resource_base..=self.revision).contains(&revision)
    }

    pub(crate) fn rearranged_since(&self, revision: u64) -> Option<&Rearranged> {
        self.rearranged().filter(|change| {
            revision == self.revision - 1
                || change.from_list_ops && (self.list_patch_base..self.revision).contains(&revision)
        })
    }

    pub fn reused_instances(&self) -> &[Range<u32>] {
        &self.frame.reused
    }

    pub(crate) fn has_timers(&self) -> bool {
        !self.frame.timers.is_empty()
    }

    pub fn cancel_timers(&mut self) {
        self.frame.timers.clear();
    }

    pub fn next_deadline(&self) -> Option<f64> {
        self.frame
            .next_clock_delivery()
            .map(|delivery| delivery.time)
    }

    #[cfg(feature = "probe")]
    pub fn test_clock_deadline(&self) -> Option<(f64, u64)> {
        self.frame
            .next_clock_delivery()
            .map(|delivery| (delivery.time, delivery.order))
    }

    fn record_positions(values: Values<'_>, old: Value, new: Value) -> Vec<usize> {
        let (Value::Record(a), Value::Record(b)) = (old, new) else { return Vec::new() };
        let (Ok((ka, a)), Ok((kb, b))) = (values.record(a), values.record(b)) else { return Vec::new() };
        if ka.len() != kb.len() || ka.len() > 256 { return Vec::new() }
        let mut positions = Vec::new();
        for (i, (&x, &y)) in a.iter().zip(b).enumerate() {
            if ka[i] != kb[i] && values.string(ka[i]).ok() != values.string(kb[i]).ok() { return Vec::new() }
            if !matches!(values.equivalent(x, y), Ok(true)) { positions.push(i); }
        }
        positions
    }

    fn set_scalar_tree(&mut self, slot: SlotId, input: Write<'_>, field_text: bool) -> Result<bool> {
        let index = slot.0 as usize;
        let old = *self.frame.slots.get(index).ok_or(Error::InvalidReference)?;
        let revision = self
            .revision
            .checked_add(1)
            .ok_or(Error::Limit("revision"))?;
        let mark = self.frame.arena.mark();
        let mut next = FrameState { usage: self.frame.usage.clone(), ..FrameState::default() };
        self.frame.trade_values(&mut next);
        let mut unchanged = false;
        let mut calls = std::mem::take(&mut self.calls);
        if self.trust != Trust::App { calls.clear(); }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut budget = Budget::for_trust(self.trust);
            budget.swap_calls_with(&mut calls);
            let mut turn = Turn {
                ids: Identities::new(1),
                windows: HashMap::new(),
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
                state: &mut next,
                budget,
            };
            let outcome = (|| {
                let value = input.value(&mut turn)?;
                turn.assign_input(slot, value, field_text)?;
                if turn.state.written.is_empty() {
                    unchanged = !matches!(input, Write::Handler { .. });
                    return Ok(None);
                }
                if self.frame.edit_positions.is_some() {
                    self.frame.edit_positions = Some(Self::record_positions(turn.values(), old, value));
                }
                let update = turn.update(&self.frame, &[slot], &|_| Some(old))?;
                turn.budget.check_time()?;
                Ok(update)
            })();
            turn.budget.swap_calls_with(&mut calls);
            outcome
        }))
        .unwrap_or(Err(Error::PageFault));
        self.calls = calls;
        self.frame.trade_values(&mut next);
        match result {
            Ok(Some(update)) => {
                self.frame.usage = next.usage;
                self.frame.evaluations = self.frame.evaluations.wrapping_add(next.evaluations);
                self.frame.apply(update, &self.document.constants);
                self.slot_revisions[index] = revision;
                if self.frame.animation_ms == 0 && self.kept_elements() {
                    self.accept_quiet_revision(revision);
                } else {
                    self.accept_revision(revision);
                }
                Ok(true)
            }
            other => {
                self.frame.slots[index] = old;
                self.frame.arena.rewind(mark);
                other.map(|_| unchanged)
            }
        }
    }

    pub fn project<T>(&mut self, work: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        Self::project_with(self, |session| session, work)
    }

    pub(crate) fn project_with<C, T>(
        context: &mut C,
        session: impl Fn(&mut C) -> &mut Self,
        work: impl FnOnce(&mut C) -> Result<T>,
    ) -> Result<T> {
        let prior = std::mem::replace(&mut session(context).projecting, true);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(context)))
            .unwrap_or(Err(Error::PageFault));
        session(context).projecting = prior;
        result
    }

    pub fn animation_ms(&self) -> u32 {
        self.frame.animation_ms
    }
    pub fn animation(&self) -> Option<Curve> {
        let duration = f64::from(self.frame.animation_ms) / 1000.0;
        (duration > 0.0).then(|| match self.frame.asked_curve {
            Some(curve) => Curve { duration: if curve.duration > duration - 0.001 { curve.duration } else { duration }, ..curve },
            None => Curve::named("easeOut", duration, 0.0),
        })
    }
    pub fn effects(&self) -> &[Effect] {
        &self.frame.effects
    }
    pub(crate) fn pending_animation(&self) -> Option<PendingAnimation> {
        self.animation().map(|curve| PendingAnimation {
            ms: self.frame.animation_ms,
            curve,
        })
    }
    pub(crate) fn keep_animation(&mut self, pending: Option<PendingAnimation>) {
        if let Some(PendingAnimation { ms, curve }) = pending
            && ms > self.frame.animation_ms
        {
            (self.frame.animation_ms, self.frame.asked_curve) = (ms, Some(curve));
        }
    }
    pub fn step(&mut self, events: &[Event<'_>]) -> Result<()> {
        self.dispatch(events, &[])?;
        self.give_actions();
        Ok(())
    }

    pub(crate) fn tell(&mut self, name: &str, args: &[Input<'_>]) -> Result<()> {
        self.telling = true;
        let result = self.step(&[Event::Handler(name, args)]);
        self.telling = false;
        result
    }

    pub(crate) fn give_actions(&mut self) {
        self.keep_overlays();
        if self.frame.effects.is_empty() {
            return;
        }
        let environment = self.hosts.environment.as_ref();
        let Some(host) = environment.and_then(|env| env.library_host.clone()) else {
            return;
        };
        let mut effects = std::mem::take(&mut self.frame.effects);
        effects.retain(|effect| {
            let Effect::Action { function, args, .. } = effect else {
                return true;
            };
            let name = self
                .document
                .functions
                .get(*function as usize)
                .and_then(|id| self.document.constants.string(*id));
            !name.is_some_and(|name| host.perform(name, args, self.values()))
        });
        self.frame.effects = effects;
    }

    pub fn step_at(&mut self, now: f64, mut events: Vec<Event<'_>>, hosted: bool, tracing: bool, track_positions: bool) -> Result<Vec<usize>> {
        let previous = self.frame.pending.now;
        if !now.is_finite() || now < previous {
            return Err(Error::InvalidReference);
        }
        let previous_scope = (self.scope_clock, self.scope_origin);
        if self.has_document_scope() {
            self.set_scope_clock(now);
        }
        let timers = std::mem::replace(&mut self.frame.timers.hosted, hosted);
        let handlers = std::mem::replace(&mut self.frame.records_handlers, tracing);
        self.frame.edit_positions = track_positions.then(Vec::new);
        let result = if events.is_empty() {
            self.step(&[Event::WindowClock(now)])
        } else {
            if self.next_deadline().is_some_and(|due| due <= now) {
                events.insert(0, Event::WindowClock(now));
            } else {
                self.frame.pending.now = now;
            }
            self.step(&events)
        };
        let positions = self.frame.edit_positions.take().unwrap_or_default();
        if result.is_err() {
            self.frame.pending.now = previous;
            self.frame.timers.hosted = timers;
            self.frame.records_handlers = handlers;
            (self.scope_clock, self.scope_origin) = previous_scope;
        }
        result.map(|()| positions)
    }

    pub fn now(&self) -> f64 {
        self.frame.pending.now
    }

    pub fn active_subscriptions(&self) -> usize {
        self.frame.subscriptions.len()
    }

    pub fn suspend_sources(&mut self) -> Vec<(SlotId, u64)> {
        self.live_sources = false;
        self.frame.clocks.suspend();
        let retired = self
            .document
            .sources
            .iter()
            .zip(self.frame.subscriptions.drain(..))
            .map(|(source, sub)| {
                self.source_floor = self.source_floor.max(sub.generation);
                (source.slot, sub.generation)
            })
            .collect();
        self.frame
            .effects
            .retain(|effect| !matches!(effect, Effect::Subscribe { .. }));
        retired
    }

    #[cfg(feature = "probe")]
    pub fn start_sources(&mut self) -> Result<()> {
        self.suspend_sources();
        self.live_sources = true;
        self.step(&[Event::Handler("", &[])])
    }

    pub fn activate_sources(&mut self) -> Result<()> {
        if self.live_sources {
            return self.step(&[]);
        }
        self.live_sources = true;
        if let Err(error) = self.step(&[Event::Refresh]) {
            self.live_sources = false;
            return Err(error);
        }
        Ok(())
    }

    pub fn awaiting(&self, request: u64, branch: u8) -> bool {
        self.frame.pending.waiting(request, branch)
    }

    pub fn accepts_callback(&self, event: &Event<'_>) -> bool {
        match *event {
            Event::Timer(id) => self.frame.timers.accepts(id),
            Event::Reply { request, branch, .. } => self.awaiting(request, branch),
            Event::Source { slot, generation, .. }
            | Event::SourceHandler { slot, generation, .. }
            | Event::ListOps { slot, generation: Some(generation), .. } => self.accepts_source(slot, generation),
            _ => true,
        }
    }

    fn accepts_source(&self, slot: SlotId, generation: u64) -> bool {
        self.source_index(slot, generation).is_some()
    }

    fn source_index(&self, slot: SlotId, generation: u64) -> Option<usize> {
        self.document
            .sources
            .iter()
            .zip(&self.frame.subscriptions)
            .position(|(src, s)| src.slot == slot && s.generation == generation)
    }

    fn dispatch(&mut self, events: &[Event<'_>], leaving: &[&appearance::View]) -> Result<()> {
        let revision = self.revision;
        self.run(events, leaving, false)?;
        if self.revision != revision {
            self.settle();
        }
        Ok(())
    }

    fn run(&mut self, events: &[Event<'_>], leaving: &[&appearance::View], keep_rows: bool) -> Result<()> {
        let idle = match events {
            [] => true,
            [Event::Clock(time) | Event::WindowClock(time)] => {
                if !time.is_finite() || *time < self.frame.pending.now {
                    return Err(Error::InvalidReference);
                }
                if self.next_deadline().is_none_or(|t| t > *time) {
                    self.frame.pending.now = *time;
                    if self.has_document_scope() {
                        self.set_scope_clock(*time);
                    }
                    true
                } else {
                    false
                }
            }
            [Event::WallChanged] => self.wall_observation() != Some(true),
            [Event::RowsWith(id, range, retained)] => self
                .frame
                .lists
                .get(id)
                .is_some_and(|l| l.window.range == *range && l.window.retained == *retained),
            [Event::Rows(id, range)] => self
                .frame
                .lists
                .get(id)
                .is_some_and(|l| l.window.range == *range && l.window.retained.is_empty()),
            [event] => !self.accepts_callback(event),
            _ => false,
        };
        if idle {
            if !self.projecting {
                self.frame.effects.clear();
                self.frame.animation_ms = 0;
            }
            return Ok(());
        }
        let write = match events {
            _ if crate::journal::active() || crate::journal::watching() => None,
            [Event::Set(slot, value)] => Some((*slot, Write::Direct(*value))),
            [Event::FieldText(slot, text)] => Some((*slot, Write::Direct(Input::Text(text)))),
            &[Event::Edit { slot, head, tail, items }] => Some((slot, Write::Edit { slot, head, tail, items })),
            [Event::Source { slot, value, .. }]
                if !self
                    .document
                    .handlers
                    .iter()
                    .any(|h| self.document.constants.string(h.name) == Some("change")) =>
            {
                Some((*slot, Write::Direct(*value)))
            }
            [Event::Handler(name, args) | Event::UserHandler(name, args)] if self.trust == Trust::App => {
                self.simple_handler(name, args)
            }
            _ => None,
        };
        if let Some((slot, input)) = write
            && (self.trust == Trust::App || matches!(events, [Event::Set(..) | Event::FieldText(..)]) && self.frame.watches.is_empty() && leaving.is_empty())
            && !self
                .frame
                .subscriptions
                .iter()
                .any(|sub| sub.reads.binary_search_by_key(&slot.0, |id| id.0).is_ok())
            && !self.frame.dependencies.rebuilds(slot)
            && !self.frame.is_watched(slot)
            && self.frame.arena.used_bytes() < self.compact_at
            && match self.set_scalar_tree(slot, input, matches!(events, [Event::FieldText(..)])) {
                Err(Error::Limit("value arena")) => false,
                result => result?,
            }
        {
            if !self.projecting {
                self.frame.effects.clear();
                self.frame.animation_ms = 0;
            }
            return Ok(());
        }
        if self.frame.arena.used_bytes() < self.compact_at
            && events
                .iter()
                .all(|e| matches!(e, Event::Rows(..) | Event::RowsWith(..)))
        {
            match self.update_windows(events) {
                Err(Error::Limit("value arena")) => (),
                result => return result,
            }
        }
        if leaving.is_empty()
            && self.trust == Trust::App
            && !crate::journal::active()
            && self.frame.arena.used_bytes() < self.compact_at
            && match self.patch_lazy_list(events) {
                Err(Error::Limit("value arena")) => false,
                result => result?,
            }
        {
            return Ok(());
        }
        let revision = self
            .revision
            .checked_add(1)
            .ok_or(Error::Limit("revision"))?;
        let direct = matches!(events, [Event::Set(..) | Event::FieldText(..) | Event::ListOps { generation: None, .. }]) && self.frame.watches.is_empty()
            && self.frame.subscriptions.is_empty() && leaving.is_empty();
        let mut reuse = (self.trust == Trust::App || direct)
            && self.frame.arena.used_bytes() < self.compact_at
            && (keep_rows || !events.iter().any(|event| matches!(event, Event::Refresh)));
        let recorded = crate::journal::count();
        self.hosts.sculpts.begin();
        loop {
            self.hosts.sculpts.rerun();
            let mut next = if reuse {
                self.reused_frame()
            } else {
                self.compact_frame()?
            };
            next.edit_positions = self.frame.edit_positions.as_ref().map(|_| Vec::new());
            next.records_handlers = self.frame.records_handlers;
            if !self.frame.watches.is_empty()
                && (self.projects_changes && events.iter().any(|e| matches!(e, Event::Set(..) | Event::FieldText(..)))
                    || self.batches_activations && events.iter().any(|e| matches!(e, Event::UserActivation { .. })))
            {
                next.deferred_changes = Some(Box::default());
            }
            let mark = next.arena.mark();
            let imported = next.arena.used_bytes();
            let (evaluations, row_updates) = (next.evaluations, next.row_updates);
            if !reuse || self.trust != Trust::App {
                self.calls.clear();
            }
            let mut calls = std::mem::take(&mut self.calls);
            let rebuilt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let prior = (!reuse).then(|| self.values());
                match self.rebuild(events, leaving, &mut next, prior, &mut calls, true)? {
                    Rebuilt::Due if self.revise_tree(&mut next, &mut calls)? => Ok(Rebuilt::Revised),
                    Rebuilt::Due => self.rebuild(&[], &[], &mut next, None, &mut calls, false),
                    done => Ok(done),
                }
            }))
            .unwrap_or(Err(Error::PageFault));
            self.calls = calls;
            let known = self.next_identity;
            let update = match rebuilt {
                Ok(Rebuilt::Tree(next_identity)) => {
                    self.next_identity = next_identity;
                    None
                }
                Ok(Rebuilt::Properties(update)) => Some(Some(update)),
                Ok(Rebuilt::Due | Rebuilt::Revised) => Some(None),
                Err(error) => {
                    self.calls.clear();
                    if reuse {
                        next.arena.end_build();
                        next.arena.rewind(mark);
                        self.frame.arena = next.arena;
                        if error == Error::Limit("value arena") {
                            crate::journal::keep(recorded);
                            reuse = false;
                            continue;
                        }
                    }
                    return Err(error);
                }
            };
            let answers_only = reuse
                && matches!(&update, Some(Some(update)) if update.is_empty())
                && next.written.is_empty()
                && events.iter().all(|event| {
                    matches!(
                        event,
                        Event::Handler(..)
                            | Event::UserHandler(..)
                            | Event::ScopeMessage(..)
                            | Event::Action(..)
                            | Event::ActionFor(..)
                            | Event::UserAction(..)
                    )
                })
                && self.frame.animation_ms == 0
                && next.animation_ms == 0
                && next.timers.scheduled_as(&self.frame.timers)
                && !self.settled.is_due(next.arena.used_bytes())
                && next
                    .effects
                    .get(if self.projecting { self.frame.effects.len() } else { 0 }..)
                    .is_some_and(|queued| {
                        (self.telling || !queued.is_empty()) && queued.iter().all(|effect| matches!(effect, Effect::Emit { .. }))
                    });
            if answers_only {
                self.frame.trade_values(&mut next);
                self.frame.trade_outcome(&mut next);
                self.spare = Tables::of(next);
                return Ok(());
            }
            if update.is_none() {
                next.compare_tree(&mut self.frame, &self.document.constants, known, &mut self.places, (!reuse).then_some(revision));
                if self.places.capacity() > 2048 {
                    self.places = crate::hashing::Map::default();
                } else {
                    self.places.clear();
                }
            }
            if events.iter().any(|e| matches!(e, Event::Move { .. } | Event::Reorder { .. })) {
                self.environment_revision = revision;
            }
            for slot in next.written.drain(..) {
                self.slot_revisions[slot.0 as usize] = revision;
            }
            if !reuse {
                self.compact_at = next.arena.compaction_threshold();
                self.settled = settle::Settled::new(&next.arena, mark, imported);
                next.arena.forget_moves();
            }
            let previous = if self.projecting { self.frame.effects.len() } else { 0 };
            let properties_only = reuse && matches!(update, Some(Some(_))) && self.frame.animation_ms == 0 && next.animation_ms == 0;
            if let Some(update) = update {
                if update.is_some() {
                    self.frame.trade_values(&mut next);
                }
                self.frame.evaluations = self.frame.evaluations.wrapping_add(next.evaluations.wrapping_sub(evaluations));
                self.frame.row_updates = self.frame.row_updates.wrapping_add(next.row_updates.wrapping_sub(row_updates));
                self.frame.usage = std::mem::take(&mut next.usage);
                self.frame.trade_outcome(&mut next);
                match update {
                    Some(update) => self.frame.apply(update, &self.document.constants),
                    None => self.finish_revision()?,
                }
            } else {
                std::mem::swap(&mut *self.frame, &mut next);
            }
            self.spare = Tables::of(next);
            if properties_only
                && self.kept_elements()
                && self.frame.effects.iter().skip(previous).all(|effect| matches!(effect, Effect::Emit { .. }))
            {
                self.accept_quiet_revision(revision);
            } else {
                self.accept_revision(revision);
            }
            if self.scope_origin.is_none() && self.has_document_scope() {
                let clocked = events
                    .iter()
                    .any(|event| matches!(event, Event::Clock(_) | Event::WindowClock(_)));
                let scoped = !clocked
                    && self.frame.effects.iter().skip(previous).any(|effect| {
                        matches!(
                            effect,
                            Effect::Action { function, .. }
                                if self
                                    .document
                                    .functions
                                    .get(*function as usize)
                                    .and_then(|id| self.document.constants.string(*id))
                                    .is_some_and(|name| matches!(name, "events.send" | "journal.print"))
                        )
                    });
                if clocked || scoped {
                    let now = self.frame.pending.now.max(self.scope_clock);
                    self.set_scope_clock(now);
                }
            }
            for effect in self.frame.effects.iter().skip(previous) {
                if let Effect::Action { function, args, .. } = effect
                    && let Some(id) = self.document.functions.get(*function as usize)
                    && let Some(name) = self.document.constants.string(*id)
                {
                    if name.starts_with("g3d.") && name != "g3d.sculpt" && let Some(scene) = self.hosts.scene_called(name, args, self.values())? {
                        scene.action(name, args, self.values());
                    } else if name.starts_with("p2d.")
                        && let Some(link) = &self.hosts.game_queries
                        && let Ok(game) = link.lock()
                    {
                        game.perform(name, args, self.values());
                    } else if matches!(name, "events.send" | "journal.print")
                        && let Some(scope) = self.active_document_scope()
                    {
                        let elapsed = self.scope_elapsed();
                        scope.handle_action_at(name, args, self.values(), elapsed);
                    }
                }
            }
            return Ok(());
        }
    }

    #[inline(never)]
    fn reused_frame(&mut self) -> FrameState {
        let mut next = FrameState {
            evaluations: self.frame.evaluations,
            row_updates: self.frame.row_updates,
            usage: self.frame.usage.clone(),
            list_nodes: self.frame.list_nodes.clone(),
            moved: self.frame.moved.clone(),
            hovered: self.frame.hovered.clone(),
            dragged: self.frame.dragged.clone(),
            pressed: self.frame.pressed.clone(),
            pinched: self.frame.pinched.clone(),
            focused: self.frame.focused.clone(),
            views: self.frame.views.clone(),
            timers: self.frame.timers.clone(),
            clocks: self.frame.clocks.clone(),
            pending: self.frame.pending.clone(),
            ..std::mem::take(&mut self.spare).frame()
        };
        next.slots.extend_from_slice(&self.frame.slots);
        if self.projecting {
            next.animation_ms = self.frame.animation_ms;
            next.asked_curve = self.frame.asked_curve;
            next.effects.clone_from(&self.frame.effects);
        }
        next.arena = std::mem::take(&mut self.frame.arena);
        next
    }

    #[inline(never)]
    fn compact_frame(&self) -> Result<FrameState> {
        let mut next = FrameState {
            evaluations: self.frame.evaluations,
            row_updates: self.frame.row_updates,
            ..FrameState::default()
        };
        next.arena.app = self.trust == Trust::App;
        next.arena.forms = self
            .hosts
            .environment
            .as_deref()
            .and_then(|env| env.forms.clone())
            .or_else(|| self.frame.arena.forms.clone());
        next.arena.share_copies_of(&self.frame.arena);
        self.settled.prepare(&self.frame.arena, &mut next.arena);
        if self.projecting {
            next.animation_ms = self.frame.animation_ms;
            next.asked_curve = self.frame.asked_curve;
            for effect in self.effects() {
                next.effects
                    .push(effect.transfer(self.values(), &mut next.arena)?);
            }
        }
        for view in &self.frame.views {
            next.views
                .push(view.transfer(self.values(), &mut next.arena)?);
        }
        next.hovered = self.frame.hovered.transfer(self.values(), &mut next.arena)?;
        next.dragged = self.frame.dragged.transfer(self.values(), &mut next.arena)?;
        next.pressed = self.frame.pressed.transfer(self.values(), &mut next.arena)?;
        next.pinched = [
            self.frame.pinched[0]
                .as_ref()
                .map(|view| view.transfer(self.values(), &mut next.arena))
                .transpose()?,
            self.frame.pinched[1]
                .as_ref()
                .map(|view| view.transfer(self.values(), &mut next.arena))
                .transpose()?,
        ];
        next.focused = self
            .frame
            .focused
            .as_ref()
            .map(|view| view.transfer(self.values(), &mut next.arena))
            .transpose()?;
        next.usage = self.frame.usage.clone();
        next.list_nodes.clone_from(&self.frame.list_nodes);
        next.moved.clone_from(&self.frame.moved);
        next.timers = self.frame.timers.transfer(self.values(), &mut next.arena)?;
        next.clocks = self.frame.clocks.clone();
        next.pending = self
            .frame
            .pending
            .transfer(self.values(), &mut next.arena)?;
        let mut remaining = next.arena.limit();
        for &v in self.state() {
            self.values().charge_state(v, &mut remaining, 0)?;
            next.slots
                .push(self.values().transfer(v, &mut next.arena, 0)?);
        }
        Ok(next)
    }

    #[inline(never)]
    fn rebuild(
        &self,
        events: &[Event<'_>],
        leaving: &[&appearance::View],
        next: &mut FrameState,
        prior: Option<Values<'_>>,
        calls: &mut crate::vm::Calls,
        plays: bool,
    ) -> Result<Rebuilt> {
        let mut budget = Budget::for_trust(self.trust);
        budget.swap_calls_with(calls);
        let mut turn = Turn {
            ids: Identities::new(self.next_identity),
            windows: self
                .frame
                .lists
                .iter()
                .map(|(&id, l)| (id, l.window.carried(l.count, l.items)))
                .collect(),
            animation_ms: 0,
            action_steps: 0,
            handler_depth: 0,
            exclusive: None,
            prior,
            target: None,
            observed: None,
            before: None,
            patched: None,
            doc: &self.document,
            hosts: &self.hosts,
            trust: self.trust,
            state: next,
            budget,
        };
        let outcome = match plays {
            true => self.play(&mut turn, events, leaving, prior),
            false => self.build_tree(&mut turn, prior, true),
        };
        if let Some(link) = &self.hosts.game_queries && let Ok(game) = link.lock() {
            game.forget();
        }
        turn.budget.swap_calls_with(calls);
        outcome
    }

    fn play<'t>(
        &'t self,
        turn: &mut Turn<'t, '_>,
        events: &[Event<'_>],
        leaving: &[&appearance::View],
        prior: Option<Values<'t>>,
    ) -> Result<Rebuilt> {
        turn.prepare_moves(&self.frame, events)?;
        for view in leaving {
            let action = view.leave.ok_or(Error::InvalidReference)?;
            let mut removed = match prior {
                Some(values) => view.transfer(values, &mut turn.state.arena)?,
                None => (**view).clone(),
            };
            turn.target = Some(removed.id);
            turn.action(action, &mut removed.locals, 0)?;
        }
        for event in events {
            turn.budget.charge(1)?;
            turn.target = None;
            let start = turn.state.effects.len();
            match *event {
                Event::Rows(id, ref range) | Event::RowsWith(id, ref range, _) => {
                    let list = self.frame.lists.get(&id).ok_or(Error::InvalidReference)?;
                    let retained = match *event {
                        Event::RowsWith(_, _, indices) => indices,
                        _ => &[],
                    };
                    turn.budget.charge(retained.len())?;
                    let window = rows::Window::checked(list.count, range.clone(), retained)?;
                    turn.windows.insert(id, window);
                }
                Event::Move { instance, from, to } | Event::Moved { instance, from, to } => {
                    let list = self
                        .instances()
                        .get(instance as usize)
                        .ok_or(Error::InvalidReference)?;
                    let props = list
                        .properties
                        .slice(self.properties())
                        .ok_or(Error::InvalidReference)?;
                    if let Some(action) = props.iter().find(|p| p.key == 114).and_then(|p| p.action)
                    {
                        let node = self
                            .document
                            .tree
                            .node(list.node)
                            .ok_or(Error::InvalidReference)?;
                        let mut locals = Vec::with_capacity(node.locals as usize + 2);
                        for &value in list
                            .locals
                            .slice(&self.frame.locals)
                            .ok_or(Error::InvalidReference)?
                            .iter()
                            .take(node.locals as usize)
                        {
                            locals.push(match prior {
                                Some(v) => v.transfer(value, &mut turn.state.arena, 0)?,
                                None => value,
                            });
                        }
                        locals.resize(node.locals as usize, Value::Null);
                        locals.extend([Value::Int(i64::from(from)), Value::Int(i64::from(to))]);
                        turn.target = Some(list.identity);
                        turn.action(action, &mut locals, 0)?;
                    }
                }
                Event::Refresh => turn.state.animation_ms = turn.state.animation_ms.max(turn.animation_ms),
                Event::Animate(curve) => {
                    turn.animation_ms = turn.animation_ms.max((curve.duration * 1000.0).ceil() as u32);
                    turn.state.asked_curve = Some(curve);
                }
                Event::Reorder { .. } => (),
                Event::LeaveHovered => {
                    if let Some(mut view) = turn.state.hovered.left.take()
                        && let Some(action) = view.leave
                    {
                        turn.target = Some(view.id);
                        turn.action(action, &mut view.locals, 0)?;
                    }
                }
                Event::LeavePressed { local } => {
                    if let Some(mut view) = turn.state.pressed.left.take()
                        && let Some(action) = view.leave
                    {
                        view.locals.extend([
                            Value::Bool(false),
                            Value::Double(local.x),
                            Value::Double(local.y),
                        ]);
                        turn.target = Some(view.id);
                        turn.action(action, &mut view.locals, 0)?;
                    }
                }
                Event::LeaveDragged { arguments, ended } => {
                    let left = &mut turn.state.dragged.left;
                    if let Some(mut view) = if ended { left.take() } else { left.clone() }
                        && let Some(action) = view.leave
                    {
                        turn.budget.charge(arguments.len())?;
                        for input in arguments {
                            view.locals.push(input.value(&self.document.constants, &mut turn.state.arena)?);
                        }
                        turn.target = Some(view.id);
                        turn.action(action, &mut view.locals, 0)?;
                    }
                }
                Event::LeavePinch {
                    kind,
                    source,
                    arguments,
                    began,
                    ended,
                } => {
                    let slot = &mut turn.state.pinched[kind as usize];
                    if began || slot.is_none() {
                        let held = match source {
                            crate::controls::batch::RemovedPointer::Drag => &turn.state.dragged.left,
                            crate::controls::batch::RemovedPointer::Press => &turn.state.pressed.left,
                        };
                        *slot = held.clone();
                    }
                    if let Some(mut view) = if ended { slot.take() } else { slot.clone() }
                        && let Some(action) = match kind {
                            crate::controls::batch::Pinch::Magnify => view.magnify,
                            crate::controls::batch::Pinch::Rotate => view.rotate,
                        }
                    {
                        turn.budget.charge(arguments.len())?;
                        for input in arguments {
                            view.locals.push(input.value(&self.document.constants, &mut turn.state.arena)?);
                        }
                        turn.target = Some(view.id);
                        turn.action(action, &mut view.locals, 0)?;
                    }
                }
                Event::LeaveFocused => {
                    if let Some(mut view) = turn.state.focused.take() && let Some(action) = view.leave {
                        turn.target = Some(view.id);
                        turn.action(action, &mut view.locals, 0)?;
                    }
                }
                Event::Clock(time) => turn.advance(time, None, None, false)?,
                Event::WindowClock(time) => turn.advance(time, None, None, true)?,
                Event::WallChanged => {
                    let now = turn.state.pending.now;
                    turn.state.clocks.strike(now);
                    turn.advance(now, None, None, true)?;
                }
                Event::Timer(id) => {
                    if turn.state.timers.accepts(id) { turn.fire_timer(id)?; }
                }
                #[cfg(feature = "probe")]
                Event::ClockLimited {
                    time,
                    limit,
                    before_order,
                    remaining,
                } => {
                    let mut budget = limit;
                    turn.advance(time, before_order, Some(&mut budget), false)?;
                    remaining.store(budget, std::sync::atomic::Ordering::Relaxed);
                }
                Event::Reply {
                    request,
                    branch,
                    answer,
                } => turn.complete(request, branch, answer)?,
                Event::Source {
                    slot,
                    generation,
                    value,
                } => {
                    if self.accepts_source(slot, generation) {
                        turn.deliver(slot, value)?;
                    }
                }
                Event::ListOps {
                    slot,
                    field,
                    generation,
                    ops,
                } => {
                    if generation.is_some_and(|generation| !self.accepts_source(slot, generation)) {
                        continue;
                    }
                    let before = turn.state.written.len();
                    turn.list_ops(slot, field, ops)?;
                    if generation.is_some() {
                        turn.notify_change(slot, before)?;
                    }
                }
                Event::Edit { slot, head, tail, items } => {
                    let value = turn.edited(slot, head, tail, items)?;
                    turn.assign(slot, value)?;
                }
                Event::FieldText(slot, text) => {
                    let mark = turn.state.arena.mark();
                    let written = turn.state.written.len();
                    let value = Input::Text(text).value(&self.document.constants, &mut turn.state.arena)?;
                    turn.assign_input(slot, value, true)?;
                    if turn.state.written.len() == written { turn.state.arena.rewind(mark); }
                }
                Event::Set(slot, input) => {
                    let mark = turn.state.arena.mark();
                    let written = turn.state.written.len();
                    let value = input.value(&self.document.constants, &mut turn.state.arena)?;
                    if turn.state.edit_positions.is_some() {
                        let old = *turn.state.slots.get(slot.0 as usize).ok_or(Error::InvalidReference)?;
                        turn.state.edit_positions = Some(Self::record_positions(turn.values(), old, value));
                    }
                    turn.assign(slot, value)?;
                    if turn.state.written.len() == written { turn.state.arena.rewind(mark); }
                }
                Event::Action(action, arguments) | Event::ActionFor(action, arguments, _) | Event::UserAction(action, arguments, _) => {
                    if arguments.len() > 255 {
                        return Err(Error::Limit("action locals"));
                    }
                    let left = (matches!(arguments.last(), Some(Input::List(_))) && self.document.facts().button_drags.contains(&action))
                        .then_some(Input::Text(crate::controls::gesture::DragButton::Left.name()));
                    let mut locals = arguments
                        .iter()
                        .chain(&left)
                        .map(|v| v.value(&self.document.constants, &mut turn.state.arena))
                        .collect::<Result<Vec<_>>>()?;
                    let owner = if let Event::ActionFor(_, _, owner) | Event::UserAction(_, _, owner) = *event { Some(owner) } else { None };
                    match turn.action_for(action, &mut locals, 0, owner) {
                        Err(Error::Limit(limit @ ("timer limit" | "state memory limit"))) if owner.is_some() => {
                            turn.state.effects.push(Effect::ActionStopped(limit));
                        }
                        result => result?,
                    }
                }
                Event::Handler(name, args)
                | Event::UserHandler(name, args)
                | Event::SourceHandler {
                    name,
                    arguments: args,
                    ..
                } => {
                    if let Event::SourceHandler {
                        slot, generation, ..
                    } = *event
                        && !self.accepts_source(slot, generation)
                    {
                        continue;
                    }
                    let Some(h) = self.document.handler(name) else {
                        continue;
                    };
                    let taken = if crate::journal::active() { args.len() } else { h.parameters as usize };
                    let mut locals = args
                        .iter()
                        .take(taken)
                        .map(|a| a.value(&self.document.constants, &mut turn.state.arena))
                        .collect::<Result<Vec<_>>>()?;
                    turn.journal(Moment::Handled { name, arguments: &locals });
                    locals.resize(h.parameters as usize, Value::Null);
                    crate::journal::performed(turn.values(), h.action.0, Value::Null, &locals);
                    turn.action(h.action, &mut locals, 0)?;
                }
                Event::ScopeMessage(topic, payload) => {
                    let Some(h) = self.document.handler("message") else {
                        continue;
                    };
                    let mut locals = Vec::with_capacity(h.parameters as usize);
                    if h.parameters > 0 || crate::journal::active() {
                        locals.push(turn.state.arena.push_text(topic)?);
                    }
                    if h.parameters > 1 || crate::journal::active() {
                        locals.push(payload.import(&self.document.constants, &mut turn.state.arena)?);
                    }
                    turn.journal(Moment::Handled {
                        name: "message",
                        arguments: &locals,
                    });
                    locals.resize(h.parameters as usize, Value::Null);
                    crate::journal::performed(turn.values(), h.action.0, Value::Null, &locals);
                    turn.action(h.action, &mut locals, 0)?;
                }
                Event::UserActivation { instance, property, .. }
                | Event::Activate { instance, property }
                | Event::ActivateWith {
                    instance, property, ..
                } => {
                    let instance = self
                        .instances()
                        .get(instance as usize)
                        .ok_or(Error::InvalidReference)?;
                    turn.target = Some(instance.identity);
                    let props = instance
                        .properties
                        .slice(self.properties())
                        .ok_or(Error::InvalidReference)?;
                    let action = props
                        .iter()
                        .find(|p| p.key == property)
                        .and_then(|p| p.action)
                        .ok_or(Error::InvalidReference)?;
                    let locals = instance
                        .locals
                        .slice(&self.frame.locals)
                        .ok_or(Error::InvalidReference)?;
                    let mut locals = match prior {
                        Some(values) => locals
                            .iter()
                            .map(|&v| values.transfer(v, &mut turn.state.arena, 0))
                            .collect::<Result<Vec<_>>>()?,
                        None => locals.to_vec(),
                    };
                    let given = locals.len();
                    let element = props
                        .iter()
                        .rev()
                        .find(|p| p.key == 48)
                        .map_or(Value::Null, |p| p.value);
                    if let Event::ActivateWith { arguments, .. } | Event::UserActivation { arguments, .. } = event {
                        let plain_tap = property == 35
                            && !props.iter().any(|p| {
                                (p.key == 36 && p.action == Some(action))
                                    || (p.key == 231 && p.value == Value::Bool(true))
                            });
                        if !plain_tap {
                            if arguments.len() > 255usize.saturating_sub(locals.len()) {
                                return Err(Error::Limit("action locals"));
                            }
                            turn.budget.charge(arguments.len())?;
                            for input in *arguments {
                                locals.push(
                                    input.value(&self.document.constants, &mut turn.state.arena)?,
                                );
                            }
                        }
                    }
                    crate::journal::performed(turn.values(), action.0, element, &locals[given..]);
                    turn.action(action, &mut locals, 0)?;
                }
            }
            if matches!(
                event,
                Event::UserAction(..) | Event::UserActivation { .. } | Event::UserHandler(..)
            ) {
                for effect in &mut turn.state.effects[start..] {
                    match effect {
                        Effect::Action { direct, .. } | Effect::Await { direct, .. } | Effect::Emit { direct, .. } => *direct = true,
                        _ => {}
                    }
                }
            }
        }
        if self.live_sources {
            turn.sources(
                None,
                self.source_floor,
                events.iter().any(|event| {
                    matches!(
                        event,
                        Event::UserAction(..) | Event::UserActivation { .. } | Event::UserHandler(..)
                    )
                }),
                Some((&self.frame.subscriptions, prior)),
            )?;
        }
        if prior.is_none() && leaving.is_empty() && events.iter().all(Event::keeps_tree) {
            if let Some(update) = turn.update_watched(&self.frame)? {
                return Ok(Rebuilt::Properties(update));
            }
            if turn.observed.is_none() && turn.state.orders.is_empty() {
                return Ok(Rebuilt::Due);
            }
        }
        self.build_tree(turn, prior, !matches!(events, [Event::Refresh]))
    }

    fn build_tree<'t>(
        &'t self,
        turn: &mut Turn<'t, '_>,
        prior: Option<Values<'t>>,
        keep_elements: bool,
    ) -> Result<Rebuilt> {
        let values = prior.unwrap_or_else(|| turn.values());
        turn.ids = Identities::resume(self.next_identity, self.instances(), values, self.identities.take())?;
        turn.state.reads.clear();
        if turn.state.orders.is_empty() {
            if keep_elements && prior.is_none() {
                turn.before = Some(self.plans.before(&self.document, &self.frame, &turn.state.written));
            } else if !keep_elements && self.frame.orders.is_empty() && turn.state.written.is_empty() && !crate::probe::active() {
                turn.before = Some(kept_rows::Before { frame: &self.frame, plans: &self.plans, refreshing: true });
            }
        }
        turn.build_page()?;
        turn.changes(&self.frame, prior)?;
        turn.budget.check_time()?;
        let identity = turn.ids.next();
        let previous = std::mem::replace(&mut turn.ids, Identities::new(identity));
        if let Some(start) = self.projected_revision.get()
            && turn.state.changed.is_none()
            && self.instances().iter().any(|item| item.row_key.is_some())
        {
            self.projected_keys.set(Some((start, previous)));
        } else {
            self.identities.set(previous.recycle());
        }
        turn.state.orders.retain(|_, order| order.seen);
        turn.state.keep_seen(&self.frame.lists, prior, &self.document.constants)?;
        Ok(Rebuilt::Tree(identity))
    }
}

#[cfg(test)]
mod reclaim_tests {
    use super::*;
    use crate::binary::{Constants, StateSlot};
    use crate::document::{Instruction, Program};

    #[test]
    fn row_buffers_keep_empty_storage_only_within_the_limit() {
        let mut frame = FrameState::default();
        frame.locals.push(Value::Int(123));
        frame.arena.list(&[Value::Int(456)]).unwrap();
        let mut spare = Tables::default();
        spare.locals.push(Value::Int(123));
        let buffers = RowBuffers::take(&mut frame, &mut spare).unwrap();
        assert!(buffers.spare.locals.is_empty() && buffers.spare.locals.capacity_bytes() > 0);
        assert!(buffers.current.locals.is_empty() && buffers.items.is_empty());
        assert!(buffers.current.locals.capacity_bytes() > 0 && buffers.items.capacity() > 0);
        frame.instances.reserve(256 * 1024 / size_of::<Instance>() + 1);
        assert!(RowBuffers::take(&mut frame, &mut spare).is_none());
    }

    #[test]
    fn temporary_expression_allocations_do_not_accumulate_in_the_arena() {
        let range = |start, count| TableRange { start, count };
        let build_list = |out: &mut Vec<Instruction>| {
            for _ in 0..2 {
                for i in 0..200 {
                    out.push(Instruction::Push(Value::Int(i)));
                }
                out.push(Instruction::List(200));
            }
            out.push(Instruction::Binary(0));
        };
        let mut scalar_expr = Vec::new();
        build_list(&mut scalar_expr);
        scalar_expr.push(Instruction::Slot(SlotId(0)));
        scalar_expr.push(Instruction::Index);

        let mut text_expr = Vec::new();
        build_list(&mut text_expr);
        text_expr.push(Instruction::Push(Value::Int(0)));
        text_expr.push(Instruction::Index);
        text_expr.push(Instruction::Slot(SlotId(0)));
        text_expr.push(Instruction::Concat(2));

        let expr0_len = scalar_expr.len() as u32;
        let expr1_len = text_expr.len() as u32;
        let mut instructions = scalar_expr;
        instructions.extend(text_expr);

        let mut properties = Vec::new();
        for i in 0..20 {
            properties.push(Property {
                key: 200 + i,
                value: PropertyValue::Expression(ExprId(if i == 0 { 1 } else { 0 })),
            });
        }
        let doc = Document {
            title: StringId(0),
            slots: vec![StateSlot {
                name: StringId(0),
                initial: Value::Int(1),
            }],
            functions: Vec::new(),
            constants: Constants::from_strings(vec!["n"]),
            program: Program {
                expressions: vec![range(0, expr0_len), range(expr0_len, expr1_len)],
                instructions,
                ..Default::default()
            },
            tree: NodeTable {
                nodes: vec![Node {
                    kind: 1,
                    locals: 0,
                    properties: range(0, properties.len() as u32),
                    children: range(0, 0),
                }],
                children: Vec::new(),
                properties,
            },
            sources: Vec::new(),
            handlers: Vec::new(),
            root: NodeId(0),
            meta: Default::default(),
        };
        let mut session = Session::open(doc, Trust::App).unwrap();
        for step in 1..=20 {
            session
                .step(&[Event::Set(SlotId(0), Input::Int(step))])
                .unwrap();
        }
        assert!(
            session.frame.arena.used_bytes() < 4096,
            "arena bloated to {} bytes",
            session.frame.arena.used_bytes()
        );
        assert_eq!(session.properties()[1].value, Value::Int(20));
        assert_eq!(
            session.values().text(session.properties()[0].value).unwrap(),
            "020"
        );
    }

    #[test]
    fn host_protection_survives_updates_and_clears_on_release_or_removal() {
        let range = |start, count| TableRange { start, count };
        let doc = Document {
            title: StringId(0),
            slots: vec![
                StateSlot { name: StringId(0), initial: Value::Int(1) },
                StateSlot { name: StringId(1), initial: Value::Bool(true) },
            ],
            functions: Vec::new(),
            constants: Constants::from_strings(vec!["n", "show"]),
            program: Program {
                expressions: vec![range(0, 1), range(1, 1)],
                instructions: vec![Instruction::Slot(SlotId(0)), Instruction::Slot(SlotId(1))],
                ..Default::default()
            },
            tree: NodeTable {
                nodes: vec![
                    Node {
                        kind: crate::layout::tree::Kind::VStack as u8,
                        locals: 0,
                        properties: range(0, 0),
                        children: range(0, 1),
                    },
                    Node {
                        kind: crate::layout::tree::Kind::Conditional as u8,
                        locals: 0,
                        properties: range(0, 1),
                        children: range(1, 1),
                    },
                    Node {
                        kind: crate::layout::tree::Kind::Rect as u8,
                        locals: 0,
                        properties: range(1, 1),
                        children: range(0, 0),
                    },
                ],
                children: vec![NodeId(1), NodeId(2)],
                properties: vec![
                    Property { key: 38, value: PropertyValue::Expression(ExprId(1)) },
                    Property { key: 10, value: PropertyValue::Expression(ExprId(0)) },
                ],
            },
            sources: Vec::new(),
            handlers: Vec::new(),
            root: NodeId(0),
            meta: Default::default(),
        };
        let mut session = Session::open(doc, Trust::App).unwrap();
        let rect = session.instances().iter().find(|i| i.kind == crate::layout::tree::Kind::Rect as u8).unwrap().identity;
        assert!(!session.is_protected(rect));
        assert!(session.protect(rect, true));
        assert!(!session.protect(rect, true));
        assert!(session.is_protected(rect));
        assert!(crate::controls::field_capture::protected_ancestor(&session, 2));
        session.step(&[Event::Set(SlotId(0), Input::Int(2))]).unwrap();
        assert!(session.is_protected(rect));
        assert!(session.protect(rect, false));
        assert!(!session.protect(rect, false));
        assert!(!session.is_protected(rect));
        assert!(!crate::controls::field_capture::protected_ancestor(&session, 2));
        assert!(session.protect(rect, true));
        session.step(&[Event::Set(SlotId(1), Input::Bool(false))]).unwrap();
        assert!(!session.is_protected(rect));
        assert!(!session.protect(rect, false));
    }
}
