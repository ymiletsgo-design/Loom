use super::frame::Writer;
use loom_runtime::{
    controls::step_slider::StepSlider,
    hashing::WordHasher,
    layout::tree::Kind,
    model::Value,
    page::Snapshot,
    session::Session,
    values::Values,
};
use std::{
    any::Any,
    cell::RefCell,
    collections::BTreeMap,
    hash::Hasher,
    sync::{Arc, Mutex, PoisonError},
};

pub(crate) type Call = extern "C" fn(u64, u32, u64, usize);

pub(crate) const TEXT: u32 = 0;
pub(crate) const PICTURE: u32 = 1;
pub(crate) const FUNCTION: u32 = 2;
pub(crate) const BUILTIN: u32 = 3;
pub(crate) const SYMBOL_AVAILABLE: u8 = 106;
pub(crate) const IMAGE_SIZE: u8 = 107;
pub(crate) const REFUSAL: u32 = 4;
pub(crate) const MEDIA: u32 = 5;
pub(crate) const CONTROL: u32 = 6;
pub(crate) const SLOT_CHUNK: u32 = 7;
pub(crate) const TEXT_BATCH: u32 = 8;
pub(crate) const SLOT_SNAPSHOT: u32 = 9;
pub(crate) const BASELINE: u32 = 10;
pub(crate) const ROW_PREPARE: u32 = 11;
pub(crate) const TRANSLATION: u32 = 12;
const IMAGE_DIMENSIONS: u32 = 13;
const SYMBOL_LOOKUP: u32 = 15;
pub(super) const LOCALE_FIELDS: u32 = 16;
pub(super) const SPOILER_HIT: u32 = 17;
pub(super) const GLASS_WAVES: u32 = 18;
pub(super) const TEXT_HIT: u32 = 19;
pub(super) const HOSTED_LINKS: u32 = 20;
pub(super) const LINE_CARETS: u32 = 14;

const SHOWN_LETTERS: u32 = 1 << 31;
pub(super) const CONTROL_RESOURCE: u32 = 1 << 30;
const COPY_SHIFT: u32 = 24;
const TEXT_KEY: u16 = 0;
const INK_KEY: u16 = 18;
const DIRECTION_KEY: u16 = 257;
const VALUE_KEY: u16 = 30;
pub(super) const KEYFRAMES_KEY: u16 = 72;
const POSITION_KEY: u16 = 193;
const OWN_TEXT: [u16; 5] = [TEXT_KEY, 37, 67, 125, 244];

fn is_inherited(key: u16) -> bool {
    matches!(key, 18 | 24 | 25 | 26 | 53 | 107 | 108 | 172 | 256)
}

fn is_text_inherited(key: u16, keep_ink: bool) -> bool {
    matches!(key, 24 | 25 | 26 | 53 | 107 | 108 | 172 | 256) || (keep_ink && key == INK_KEY)
}

fn is_text_measure_key(key: u16, keep_ink: bool) -> bool {
    matches!(
        key,
        0 | 24..=28
            | 30
            | 33
            | 37
            | 53..=55
            | 63
            | 64
            | 67
            | 107
            | 108
            | 125
            | 131..=134
            | 139
            | 145
            | 151
            | 156
            | 166
            | 172
            | 173
            | 175
            | 215
            | 216
            | 241
            | 244
            | 256
            | 257
            | 265
            | 271
            | 272
            | 286
            | 291
    ) || (keep_ink && key == INK_KEY)
}

fn hash_value(values: Values<'_>, value: Value, depth: usize, h: &mut WordHasher) -> Option<()> {
    if depth > 64 {
        return None;
    }
    match value {
        Value::Null => h.write_u8(0),
        Value::Bool(b) => h.write_u8(if b { 2 } else { 1 }),
        Value::Int(n) => {
            h.write_u8(3);
            h.write_u64(n as u64);
        }
        Value::Double(n) => {
            h.write_u8(4);
            h.write_u64(n.to_bits());
        }
        Value::String(id) => {
            h.write_u8(5);
            h.write(values.string(id).ok()?.as_bytes());
        }
        Value::List(range) => {
            let items = values.list(range).ok()?;
            h.write_u8(6);
            h.write_usize(items.len());
            for &item in items {
                hash_value(values, item, depth + 1, h)?;
            }
        }
        Value::Record(id) => {
            let (keys, items) = values.record(id).ok()?;
            h.write_u8(7);
            h.write_usize(keys.len());
            for (&key, &item) in keys.iter().zip(items) {
                h.write(values.string(key).ok()?.as_bytes());
                hash_value(values, item, depth + 1, h)?;
            }
        }
        Value::Spans(id) => {
            let spans = values.spans(id).ok()?;
            h.write_u8(8);
            h.write(values.string(spans.text).ok()?.as_bytes());
            h.write_u8(spans.plain as u8);
            h.write_usize(spans.runs.len());
            for run in spans.runs {
                h.write_u32(run.location);
                h.write_u32(run.length);
                hash_value(values, run.attributes, depth + 1, h)?;
            }
        }
    }
    Some(())
}

fn inherited_hash(
    page: &Session<'_>,
    start: Option<u32>,
    cache: &mut Inherited,
    trail: &mut Vec<u32>,
) -> Option<u64> {
    trail.clear();
    let mut next = start;
    let (mut base, mut depth) = (0u64, 0u16);
    while let Some(at) = next {
        if let Some(known) = cache.get(at) {
            let (hash, known_depth) = known?;
            if usize::from(known_depth) + trail.len() > 511 {
                return None;
            }
            (base, depth) = (hash, known_depth);
            break;
        }
        if trail.len() >= 511 {
            return None;
        }
        trail.push(at);
        next = page.instances().get(at as usize)?.parent;
    }
    for &at in trail.iter().rev() {
        let item = page.instances().get(at as usize)?;
        let props = item.properties.slice(page.properties())?;
        depth += 1;
        let mut h = WordHasher::default();
        let mut count = 0u32;
        for p in props {
            if p.action.is_none() && is_inherited(p.key) {
                if count == 0 {
                    h.write_u8(item.kind);
                }
                count += 1;
                h.write_u16(p.key);
                if hash_value(page.values(), p.value, 0, &mut h).is_none() {
                    cache.set(at, None);
                    return None;
                }
            }
        }
        if count > 0 {
            h.write_u32(count);
            h.write_u64(base);
            base = h.finish().max(1);
        }
        cache.set(at, Some((base, depth)));
    }
    Some(base)
}

#[derive(Default)]
struct Inherited {
    round: u32,
    known: Vec<(u32, Option<(u64, u16)>)>,
}

impl Inherited {
    fn begin(&mut self, count: usize) {
        self.round = self.round.wrapping_add(1);
        if self.round == 0 {
            (self.known, self.round) = (Vec::new(), 1);
        }
        self.known.resize(count, (0, None));
    }

    fn get(&self, at: u32) -> Option<Option<(u64, u16)>> {
        self.known.get(at as usize).filter(|known| known.0 == self.round).map(|known| known.1)
    }

    fn set(&mut self, at: u32, look: Option<(u64, u16)>) {
        if let Some(known) = self.known.get_mut(at as usize) {
            *known = (self.round, look);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Known {
    described: (u64, u32),
    own: Option<u64>,
    whole: Option<(u64, u64)>,
}

#[derive(Default)]
pub(crate) struct Looks {
    session: u64,
    known: Vec<Known>,
    inherited: Inherited,
    trail: Vec<u32>,
}

impl Looks {
    pub(crate) fn begin(&mut self, page: &Snapshot<'_, '_>) {
        if std::mem::replace(&mut self.session, page.session_id) != page.session_id {
            self.known.clear();
        }
        self.inherited.begin(page.session.instances().len());
    }

    pub(crate) fn of(&mut self, page: &Snapshot<'_, '_>, element: u32, instance: u32) -> u64 {
        let Some(item) = page.session.instances().get(instance as usize) else { return 1 };
        let moved = content_override(page, instance);
        let described = page.layout.described(element).filter(|by| moved.is_none() && by.0 == item.identity.0);
        let Some(described) = described else {
            let own = own_look(page, item, moved);
            return self.whole(page, item, own);
        };
        let (at, revision) = (element as usize, page.session.revision());
        if self.known.len() <= at {
            self.known.resize(at + 1, Known::default());
        }
        let mut known = self.known[at];
        if known.described != described || known.own.is_none() {
            known = Known { described, own: own_look(page, item, None), whole: None };
        }
        if let Some((_, look)) = known.whole.filter(|whole| whole.0 == revision) {
            return look;
        }
        let look = self.whole(page, item, known.own);
        self.known[at] = Known { whole: Some((revision, look)), ..known };
        look
    }

    fn whole(&mut self, page: &Snapshot<'_, '_>, item: &loom_runtime::session::Instance, own: Option<u64>) -> u64 {
        let mut h = WordHasher::default();
        let ok = (|| -> Option<()> {
            h.write_u64(own?);
            h.write_u64(inherited_hash(page.session, item.parent, &mut self.inherited, &mut self.trail)?);
            Some(())
        })();
        h.write_u8(u8::from(ok.is_some()));
        h.finish().max(1)
    }
}

fn own_look(page: &Snapshot<'_, '_>, item: &loom_runtime::session::Instance, moved: Option<(u16, Value)>) -> Option<u64> {
    let mut h = WordHasher::default();
    let is_drawn_still = matches!(Kind::from_code(item.kind), Some(Kind::Text | Kind::Image));
    h.write_u8(item.kind);
    let own = item.properties.slice(page.session.properties())?.iter();
    let own = own.filter(|p| p.action.is_none() && !(is_drawn_still && drawn_on_parent(p.key))).map(|p| (p.key, p.value));
    let mut count = 0u32;
    for (key, value) in own.chain(moved) {
        count += 1;
        h.write_u16(key);
        hash_value(page.session.values(), value, 0, &mut h)?;
    }
    h.write_u32(count);
    Some(h.finish())
}

static ANSWERS: Mutex<BTreeMap<u64, (bool, Vec<u8>)>> = Mutex::new(BTreeMap::new());

const FAST_ASK_BIT: u64 = 1u64 << 63;
const FAST_INLINE_CAP: usize = 64;
const FAST_MAX_RETAIN: usize = 65_536;

struct FastSlot {
    id: u64,
    request: Vec<u8>,
    reply_inline: [u8; FAST_INLINE_CAP],
    reply_inline_len: u8,
    reply_heap: Vec<u8>,
    replied: u8,
    force_heap: bool,
}

impl FastSlot {
    fn new() -> Self {
        Self {
            id: 0,
            request: Vec::new(),
            reply_inline: [0; FAST_INLINE_CAP],
            reply_inline_len: 0,
            reply_heap: Vec::new(),
            replied: 0,
            force_heap: false,
        }
    }

    fn reply(&self) -> Option<&[u8]> {
        match self.replied {
            1 => Some(&self.reply_inline[..usize::from(self.reply_inline_len)]),
            2 => Some(&self.reply_heap),
            _ => None,
        }
    }
}

#[derive(Default)]
struct FastAsks {
    seq: u64,
    active: Vec<FastSlot>,
    pool: Vec<FastSlot>,
}

thread_local! {
    static FAST_ASKS: RefCell<FastAsks> = RefCell::new(FastAsks::default());
}

struct FastGuard<'a> {
    request: &'a mut Vec<u8>,
    into: Option<&'a mut Vec<u8>>,
    active: bool,
}

impl Drop for FastGuard<'_> {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        FAST_ASKS.with(|cell| {
            let mut state = cell.borrow_mut();
            if let Some(mut slot) = state.active.pop() {
                std::mem::swap(&mut slot.request, self.request);
                slot.request.clear();
                if let Some(buf) = self.into.as_deref_mut() {
                    std::mem::swap(&mut slot.reply_heap, buf);
                }
                if slot.reply_heap.capacity() > FAST_MAX_RETAIN {
                    slot.reply_heap = Vec::new();
                } else {
                    slot.reply_heap.clear();
                }
                slot.replied = 0;
                slot.force_heap = false;
                if state.pool.len() < 4 {
                    state.pool.push(slot);
                }
            }
        });
    }
}

pub(crate) const fn is_fast_id(id: u64) -> bool {
    id & FAST_ASK_BIT != 0
}

pub(crate) fn with_fast_request<R>(id: u64, work: impl FnOnce(&[u8]) -> R) -> Option<R> {
    FAST_ASKS.with(|cell| {
        let state = cell.borrow();
        let slot = state.active.iter().rev().find(|s| s.id == id)?;
        Some(work(&slot.request))
    })
}

pub(crate) fn find_fast_request(id: u64) -> Option<Arc<dyn Any + Send + Sync>> {
    with_fast_request(id, |bytes| Arc::new(bytes.to_vec()) as Arc<dyn Any + Send + Sync>)
}

#[derive(Clone, Copy)]
pub(crate) struct Asker {
    host: u64,
    call: Call,
}

impl Asker {
    pub(crate) fn new(host: u64, call: Call) -> Self {
        Self { host, call }
    }

    pub(super) fn draws_symbol(&self, name: &str) -> bool {
        if name.is_empty() || name.len() > 128 {
            return false;
        }
        let mut request = Writer(Vec::new());
        request.string(name).is_some()
            && self.ask_with(SYMBOL_LOOKUP, &mut request.0, |reply| Some(reply == [1])) == Some(true)
    }

    pub(super) fn image_dimensions(&self, name: &str) -> Option<[f64; 2]> {
        if name.is_empty() {
            return None;
        }
        let mut request = Writer(Vec::new());
        request.string(name)?;
        self.ask_with(IMAGE_DIMENSIONS, &mut request.0, super::input::size)
    }

    pub(crate) fn ask_with<R>(
        &self,
        kind: u32,
        request: &mut Vec<u8>,
        parse: impl FnOnce(&[u8]) -> Option<R>,
    ) -> Option<R> {
        let (id, len) = FAST_ASKS.with(|cell| {
            let mut state = cell.borrow_mut();
            state.seq = state.seq.wrapping_add(1) & !FAST_ASK_BIT;
            if state.seq == 0 {
                state.seq = 1;
            }
            let id = FAST_ASK_BIT | state.seq;
            let mut slot = state.pool.pop().unwrap_or_else(FastSlot::new);
            slot.id = id;
            slot.replied = 0;
            slot.force_heap = false;
            std::mem::swap(&mut slot.request, request);
            let len = slot.request.len();
            state.active.push(slot);
            (id, len)
        });
        let mut guard = FastGuard { request, into: None, active: true };
        (self.call)(self.host, kind, id, len);
        guard.active = false;
        let mut slot = FAST_ASKS.with(|cell| cell.borrow_mut().active.pop())?;
        std::mem::swap(&mut slot.request, guard.request);
        let out = slot.reply().and_then(parse);
        slot.request.clear();
        if slot.reply_heap.capacity() > FAST_MAX_RETAIN {
            slot.reply_heap = Vec::new();
        } else {
            slot.reply_heap.clear();
        }
        slot.replied = 0;
        slot.force_heap = false;
        FAST_ASKS.with(|cell| {
            let mut state = cell.borrow_mut();
            if state.pool.len() < 4 {
                state.pool.push(slot);
            }
        });
        out
    }

    pub(crate) fn ask_into(&self, kind: u32, request: &mut Vec<u8>, buf: &mut Vec<u8>) -> bool {
        buf.clear();
        let (id, len) = FAST_ASKS.with(|cell| {
            let mut state = cell.borrow_mut();
            state.seq = state.seq.wrapping_add(1) & !FAST_ASK_BIT;
            if state.seq == 0 {
                state.seq = 1;
            }
            let id = FAST_ASK_BIT | state.seq;
            let mut slot = state.pool.pop().unwrap_or_else(FastSlot::new);
            slot.id = id;
            slot.replied = 0;
            slot.force_heap = true;
            std::mem::swap(&mut slot.request, request);
            std::mem::swap(&mut slot.reply_heap, buf);
            let len = slot.request.len();
            state.active.push(slot);
            (id, len)
        });
        let mut guard = FastGuard { request, into: Some(buf), active: true };
        (self.call)(self.host, kind, id, len);
        guard.active = false;
        let Some(mut slot) = FAST_ASKS.with(|cell| cell.borrow_mut().active.pop()) else {
            return false;
        };
        std::mem::swap(&mut slot.request, guard.request);
        if let Some(out) = guard.into.as_deref_mut() {
            std::mem::swap(&mut slot.reply_heap, out);
        }
        let replied = slot.replied == 2;
        slot.request.clear();
        if slot.reply_heap.capacity() > FAST_MAX_RETAIN {
            slot.reply_heap = Vec::new();
        } else {
            slot.reply_heap.clear();
        }
        slot.replied = 0;
        slot.force_heap = false;
        FAST_ASKS.with(|cell| {
            let mut state = cell.borrow_mut();
            if state.pool.len() < 4 {
                state.pool.push(slot);
            }
        });
        replied
    }

    pub(crate) fn refuse(&self, reason: String) {
        let mut bytes = reason.into_bytes();
        self.ask_with(REFUSAL, &mut bytes, |_| Some(()));
    }
}

pub(crate) fn answer(request: u64, bytes: Option<&[u8]>) -> bool {
    let Some(bytes) = bytes.filter(|bytes| bytes.len() <= 16 << 20) else {
        return false;
    };
    if is_fast_id(request) {
        return FAST_ASKS.with(|cell| {
            let mut state = cell.borrow_mut();
            let Some(slot) = state.active.iter_mut().rev().find(|s| s.id == request) else {
                return false;
            };
            if !slot.force_heap && bytes.len() <= FAST_INLINE_CAP {
                slot.reply_inline[..bytes.len()].copy_from_slice(bytes);
                slot.reply_inline_len = bytes.len() as u8;
                slot.replied = 1;
            } else {
                slot.reply_heap.clear();
                slot.reply_heap.extend_from_slice(bytes);
                slot.replied = 2;
            }
            true
        });
    }
    if crate::find::<Vec<u8>>(request).is_none() {
        return false;
    }
    let mut answers = ANSWERS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((replied, buf)) = answers.get_mut(&request) {
        buf.clear();
        buf.extend_from_slice(bytes);
        *replied = true;
    } else {
        answers.insert(request, (true, bytes.to_vec()));
    }
    true
}

pub(crate) fn append_element(page: &Session<'_>, instance: u32, bytes: &mut Vec<u8>) -> Option<()> {
    append_rows(page, instance, None, None, false, Rows::Element, bytes)
}

pub(super) fn append_press(page: &Session<'_>, instance: u32, bytes: &mut Vec<u8>) -> Option<()> {
    append_rows(page, instance, None, None, false, Rows::Press, bytes)
}

pub(crate) fn append_text_measure(
    page: &Session<'_>,
    instance: u32,
    bytes: &mut Vec<u8>,
) -> Option<()> {
    let mut w = Writer(std::mem::take(bytes));
    let result = (|| -> Option<()> {
        let own_item = page.instances().get(instance as usize)?;
        let own_slice = own_item.properties.slice(page.properties())?;
        let keep_ink = own_slice.iter().any(|p| {
            p.action.is_none()
                && matches!(p.key, 67 | 125)
                && !matches!(p.value, Value::Null)
        });
        w.byte(own_item.kind)?;
        let count_pos = w.0.len();
        w.u32(0)?;
        let mut count = 0u32;
        for p in own_slice {
            if p.action.is_none() && is_text_measure_key(p.key, keep_ink) {
                count = count.checked_add(1)?;
                w.put(&p.key.to_le_bytes())?;
                w.value(page.values(), p.value, 0)?;
            }
        }
        w.0[count_pos..count_pos + 4].copy_from_slice(&count.to_le_bytes());

        let mut next = own_item.parent;
        let mut depth = 1usize;
        while let Some(at) = next {
            depth += 1;
            if depth > 512 {
                return None;
            }
            let item = page.instances().get(at as usize)?;
            let slice = item.properties.slice(page.properties())?;
            next = item.parent;
            let mut anc_count = 0u32;
            let mut anc_pos = 0usize;
            for p in slice {
                if p.action.is_none() && is_text_inherited(p.key, keep_ink) {
                    if anc_count == 0 {
                        w.byte(item.kind)?;
                        anc_pos = w.0.len();
                        w.u32(0)?;
                    }
                    anc_count = anc_count.checked_add(1)?;
                    w.put(&p.key.to_le_bytes())?;
                    w.value(page.values(), p.value, 0)?;
                }
            }
            if anc_count > 0 {
                w.0[anc_pos..anc_pos + 4].copy_from_slice(&anc_count.to_le_bytes());
            }
        }
        Some(())
    })();
    *bytes = w.0;
    result
}

pub(crate) fn lettered(instance: u32, copy: u8) -> Option<u32> {
    (instance < 1 << COPY_SHIFT && copy < 64).then_some(SHOWN_LETTERS | u32::from(copy) << COPY_SHIFT | instance)
}

pub(crate) fn shown_element(page: &Snapshot<'_, '_>, instance: u32, labels: &[Vec<u8>]) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(512);
    shown_element_into(page, instance, labels, &mut bytes)?;
    Some(bytes)
}

pub(crate) fn shown_element_into(
    page: &Snapshot<'_, '_>,
    instance: u32,
    labels: &[Vec<u8>],
    bytes: &mut Vec<u8>,
) -> Option<()> {
    if instance & (SHOWN_LETTERS | CONTROL_RESOURCE) == CONTROL_RESOURCE {
        bytes.clone_from(labels.get((instance ^ CONTROL_RESOURCE) as usize)?);
        return Some(());
    }
    if instance & SHOWN_LETTERS == 0 {
        return element_into(page, instance, bytes);
    }
    let copy = (instance & !SHOWN_LETTERS) >> COPY_SHIFT;
    let instance = instance & ((1 << COPY_SHIFT) - 1);
    let letters = page.layout.letters(page.layout.element(instance as usize)?)?;
    let color = if copy == 0 { None } else { Some(&*letters.color.as_ref()?.0) };
    bytes.clear();
    append_rows(page.session, instance, Some((&letters.text, color)), None, turned(page, instance), Rows::Element, bytes)
}

fn turned(page: &Snapshot<'_, '_>, instance: u32) -> bool {
    let says = page.session.instances().get(instance as usize).is_some_and(|i| [Kind::Text as u8, Kind::StepSlider as u8, Kind::Segments as u8].contains(&i.kind));
    says && page.layout.element(instance as usize).is_some_and(|e| page.layout.indents_from_right(e))
}

fn content_override(page: &Snapshot<'_, '_>, instance: u32) -> Option<(u16, Value)> {
    let item = page.session.instances().get(instance as usize)?;
    match Kind::from_code(item.kind) {
        Some(Kind::Segments) => {
            let element = page.layout.element(instance as usize)?;
            let position = page.display.drawing().and_then(|s| s.moved_selection(page.layout, element));
            position.map(|p| (POSITION_KEY, Value::Double(p)))
        }
        Some(Kind::StepSlider) => {
            let place = page.display.thumb(item.identity);
            place.map(|p| (VALUE_KEY, Value::Int(StepSlider::index(p.position, usize::MAX) as i64)))
        }
        Some(Kind::Text | Kind::Image) => page.layout.content_override(page.session, item),
        _ => None,
    }
}

fn drawn_on_parent(key: u16) -> bool {
    matches!(key, KEYFRAMES_KEY | 59 | 75 | 85..=87 | 115 | 177..=180 | 288)
}

pub(crate) fn element_into(page: &Snapshot<'_, '_>, instance: u32, bytes: &mut Vec<u8>) -> Option<()> {
    let moved = content_override(page, instance);
    bytes.clear();
    append_rows(page.session, instance, None, moved, turned(page, instance), Rows::Element, bytes)
}

pub(crate) fn metal_shader(page: &Session<'_>, spec: Value, arguments: &[[f32; 4]]) -> Option<Vec<u8>> {
    let mut w = Writer(vec![255]);
    w.value(page.values(), spec, 0)?;
    for row in arguments {
        w.floats(&row.map(f64::from))?;
    }
    Some(w.0)
}

pub(crate) fn counter_text(page: &Snapshot<'_, '_>, instance: u32, text: &str, phase: Option<f64>) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let indent = phase.map(|x| (216, Value::Double(x)));
    append_rows(page.session, instance, Some((text, None)), indent, false, Rows::Counter, &mut bytes)?;
    Some(bytes)
}

enum Rows { Element, Press, Counter }

fn append_rows(
    page: &Session<'_>,
    instance: u32,
    letters: Option<(&str, Option<&str>)>,
    moved: Option<(u16, Value)>,
    turned: bool,
    rows: Rows,
    bytes: &mut Vec<u8>,
) -> Option<()> {
    let counter = matches!(rows, Rows::Counter);
    let replaced = |key: u16| {
        letters.is_some_and(|(_, color)| OWN_TEXT.contains(&key) || key == INK_KEY && color.is_some())
    };
    let shown = letters.map_or([None, None], |(text, color)| [Some((TEXT_KEY, text)), color.map(|color| (INK_KEY, color))]);
    let mut w = Writer(std::mem::take(bytes));
    let result = (|| -> Option<()> {
        let mut next = Some(instance);
        let mut depth = 0;
        while let Some(at) = next {
            depth += 1;
            if depth > 512 {
                return None;
            }
            let item = page.instances().get(at as usize)?;
            let own = at == instance;
            let is_drawn_still = matches!(Kind::from_code(item.kind), Some(Kind::Text | Kind::Image));
            let slice = item.properties.slice(page.properties())?;
            next = item.parent;
            let mut count = 0u32;
            let mut count_pos = 0usize;
            if own {
                let is_text = item.kind == Kind::Text as u8;
                w.byte(item.kind)?;
                count_pos = w.0.len();
                w.u32(0)?;
                if counter {
                    let monospaced = slice.iter().rev().find(|p| p.key == 53 && p.action.is_none()).is_some_and(|p| p.value == Value::Bool(true));
                    if !monospaced {
                        w.put(&53u16.to_le_bytes())?;
                        w.byte(5)?;
                        w.string("digits")?;
                        count += 1;
                    }
                    w.put(&27u16.to_le_bytes())?;
                    w.byte(3)?;
                    w.u64(1)?;
                    count += 1;
                }
                for p in slice {
                    if counter && (matches!(p.key, 27 | 131..=134 | 145 | 216 | 271) || p.key == 28 && moved.is_some() || p.key == 53 && p.value != Value::Bool(true)) { continue; }
                    if p.action.is_none() && !replaced(p.key) && !(is_text && p.key == DIRECTION_KEY)
                        && !(is_drawn_still && drawn_on_parent(p.key))
                    {
                        count = count.checked_add(1)?;
                        w.put(&p.key.to_le_bytes())?;
                        w.value(page.values(), p.value, 0)?;
                    }
                }
                for (key, text) in shown.into_iter().flatten() {
                    count = count.checked_add(1)?;
                    w.put(&key.to_le_bytes())?;
                    w.byte(5)?;
                    w.string(text)?;
                }
                if turned {
                    count = count.checked_add(1)?;
                    w.put(&DIRECTION_KEY.to_le_bytes())?;
                    w.byte(5)?;
                    w.string("rightToLeft")?;
                }
                if let Some((key, value)) = moved {
                    count = count.checked_add(1)?;
                    w.put(&key.to_le_bytes())?;
                    w.value(page.values(), value, 0)?;
                }
                w.0[count_pos..count_pos + 4].copy_from_slice(&count.to_le_bytes());
            } else {
                for p in slice {
                    if p.action.is_none() && (is_inherited(p.key) || matches!(rows, Rows::Press) && p.key == 48) {
                        if count == 0 {
                            w.byte(item.kind)?;
                            count_pos = w.0.len();
                            w.u32(0)?;
                        }
                        count = count.checked_add(1)?;
                        w.put(&p.key.to_le_bytes())?;
                        w.value(page.values(), p.value, 0)?;
                    }
                }
                if count > 0 {
                    w.0[count_pos..count_pos + 4].copy_from_slice(&count.to_le_bytes());
                }
            }
        }
        Some(())
    })();
    *bytes = w.0;
    result
}

pub(crate) fn named(name: &str) -> Option<Vec<u8>> {
    let mut w = Writer(Vec::with_capacity(name.len() + 4));
    w.string(name)?;
    Some(w.0)
}

pub(crate) fn segment_picture(name: &str) -> Option<Vec<u8>> {
    let mut w = Writer(Vec::new());
    w.byte(Kind::Image as u8)?;
    w.count(1)?;
    w.put(&29u16.to_le_bytes())?;
    w.byte(5)?;
    w.string(name)?;
    Some(w.0)
}

pub(super) fn panel(session: &Session<'_>, instance: u32) -> Option<Vec<u8>> {
    let item = session.instances().get(instance as usize)?;
    let props = item.properties.slice(session.properties())?;
    if item.kind != Kind::Segments as u8 {
        let surface = props.iter().filter(|p| p.action.is_none() && matches!(p.key, 19 | 80 | 87 | 109 | 199));
        let mut w = Writer(Vec::new());
        w.byte(item.kind)?;
        w.count(surface.clone().count())?;
        for p in surface {
            w.put(&p.key.to_le_bytes())?;
            w.value(session.values(), p.value, 0)?;
        }
        return Some(w.0);
    }
    let backdrop = props.iter().rev().find(|p| p.key == 87 && p.action.is_none()).map(|p| p.value);
    let values = session.values();
    let mut fields = Vec::new();
    if let Some(Value::Record(id)) = backdrop {
        let (keys, items) = values.record(id).ok()?;
        for (&key, &value) in keys.iter().zip(items) {
            let name = values.string(key).ok()?;
            if name != "material" { fields.push((name, value)); }
        }
    }
    if !fields.iter().any(|(key, _)| matches!(*key, "radius" | "cornerRadius")) {
        fields.push(("radius", Value::Int(999)));
    }
    let mut w = Writer(Vec::new());
    w.byte(Kind::Rect as u8)?;
    w.count(1)?;
    w.put(&87u16.to_le_bytes())?;
    w.byte(7)?;
    w.count(fields.len() + 1)?;
    w.string("material")?;
    w.byte(5)?;
    w.string("glass")?;
    for (name, value) in fields {
        w.string(name)?;
        w.value(values, value, 1)?;
    }
    Some(w.0)
}

pub(crate) fn append_title(title: &str, size: f32, weight: Option<&str>, design: Option<&str>, color: Option<u32>, limit_one: bool, bytes: &mut Vec<u8>) -> Option<()> {
    let mut w = Writer(std::mem::take(bytes));
    let result = (|| -> Option<()> {
        w.byte(3)?;
        let centered = design == Some("rounded") && title.chars().nth(1).is_none();
        let fields = [
            Some((0u16, title)), weight.map(|name| (26, name)), design.map(|name| (172, name)),
            centered.then_some((28, "center")),
        ];
        w.count(1 + fields.iter().flatten().count() + usize::from(color.is_some() || limit_one) + usize::from(color.is_some()))?;
        if color.is_some() || limit_one {
            w.put(&27u16.to_le_bytes())?;
            w.byte(3)?;
            w.u64(1)?;
        }
        if let Some(tint) = color {
            w.put(&INK_KEY.to_le_bytes())?;
            w.byte(5)?;
            w.string(&format!("#{tint:08x}"))?;
        }
        for (key, text) in fields.into_iter().flatten() {
            w.put(&key.to_le_bytes())?;
            w.byte(5)?;
            w.string(text)?;
        }
        w.put(&25u16.to_le_bytes())?;
        w.byte(4)?;
        w.floats(&[size.into()])?;
        Some(())
    })();
    *bytes = w.0;
    result
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static ASKED: AtomicUsize = AtomicUsize::new(0);
    static REFUSED: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn native(host: u64, kind: u32, request: u64, length: usize) {
        let question = crate::find::<Vec<u8>>(request).unwrap();
        assert_eq!(question.len(), length);
        if kind == REFUSAL {
            REFUSED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        ASKED.fetch_add(1, Ordering::Relaxed);
        let mut w = Writer(b"LPI1".to_vec());
        if kind == LINE_CARETS && host == 14 {
            w.byte(6).unwrap();
            w.count(6).unwrap();
            for value in [40., 16., 0., 8.25, 16.5, 24.75] {
                w.byte(4).unwrap();
                w.floats(&[value]).unwrap();
            }
            assert!(answer(request, Some(&w.0)));
            return;
        }
        if kind == FUNCTION && host == 3 {
            assert_eq!(**question, [&10u32.to_le_bytes(), b"time.media".as_slice(), &[0; 4]].concat());
            w.byte(4).unwrap();
            w.floats(&[1.75]).unwrap();
            assert!(answer(request, Some(&w.0)));
            return;
        }
        let image_size = host == 15 && kind == BUILTIN && question.first() == Some(&IMAGE_SIZE);
        if !image_size && (!matches!(kind, TEXT | PICTURE | CONTROL) || host == 2) {
            return;
        }
        w.byte(6).unwrap();
        w.count(2).unwrap();
        for side in [if host == 4 { 8. } else { 40. }, 16.] {
            w.byte(4).unwrap();
            w.floats(&[side]).unwrap();
        }
        assert!(answer(request, Some(&w.0)));
    }

    fn opening() -> Vec<u8> { opening_flags(0) }

    fn opening_flags(flags: i64) -> Vec<u8> {
        let mut w = Writer(b"LPI1".to_vec());
        w.byte(6).unwrap();
        w.count(5).unwrap();
        w.byte(6).unwrap();
        w.count(8).unwrap();
        for side in [320., 480., 0., 1., 2.] {
            w.byte(4).unwrap();
            w.floats(&[side]).unwrap();
        }
        w.byte(3).unwrap();
        w.put(&flags.to_le_bytes()).unwrap();
        w.byte(0).unwrap();
        w.byte(3).unwrap();
        w.put(&1i64.to_le_bytes()).unwrap();
        for tag in [6, 6, 7] {
            w.byte(tag).unwrap();
            w.count(0).unwrap();
        }
        w.byte(6).unwrap();
        w.count(7).unwrap();
        for whole in [0i64, 3] {
            w.byte(3).unwrap();
            w.put(&whole.to_le_bytes()).unwrap();
        }
        for part in [0., 50., 0., 0.] {
            w.byte(4).unwrap();
            w.floats(&[part]).unwrap();
        }
        for count in [1, 4] {
            w.byte(6).unwrap();
            w.count(count).unwrap();
        }
        for part in [0.1, 0.2, 0.3, 1.] {
            w.byte(4).unwrap();
            w.floats(&[part]).unwrap();
        }
        w.0
    }

    pub(crate) fn hosted(hex: &str, host: u64) -> u64 {
        let document: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        hosted_document(&document, host)
    }

    pub(crate) fn hosted_document(document: &[u8], host: u64) -> u64 {
        hosted_surface(document, host, 0)
    }

    pub(crate) fn hosted_surface(document: &[u8], host: u64, flags: i64) -> u64 {
        let page = super::super::open_hosted(Some(document), 2, Some(&opening_flags(flags)), Asker::new(host, native));
        assert_eq!(page.state, crate::DONE);
        page.id
    }

    #[test]
    fn only_trusted_registered_text_asks_for_accessible_link_frames() {
        use loom_runtime::{access::{AccessHost, ToldRole}, model::Frame};
        struct Links;
        impl AccessHost for Links {
            fn hosted_links(&self, _: &loom_runtime::session::Session<'_>, _: u32, inner: Frame) -> Vec<(String, String, Frame)> {
                let rect = Frame { x: inner.x + 2., y: inner.y, width: 8., height: 8. };
                vec![("one".into(), "first".into(), rect), ("two".into(), "second".into(), Frame { x: inner.x + 18., ..rect })]
            }
        }
        let document = crate::page::motion_tests::test_document(r#"VStack {
            Text(spans: [["text": "one and two", "host": "label", "gen": 1]]).frame(width: 24, height: 20)
            Text("plain")
        }"#);
        for trust in [0, 2] {
            let id = crate::page::open_hosted(Some(&document), trust, Some(&opening()), Asker::new(1, native)).id;
            let handle = crate::find::<crate::page::PageHandle>(id).unwrap();
            let mut guard = handle.lock().unwrap();
            let page = &mut guard.as_mut().unwrap().page;
            page.ensure_display().unwrap();
            let area = Frame { x: 0., y: 0., width: 320., height: 480. };
            let rows = page.told(&Links, area).unwrap().unwrap();
            assert_eq!(rows.len(), if trust == 2 { 4 } else { 2 });
            if trust == 2 {
                let clip = Frame { x: rows[1].frame.x, width: 20., ..area };
                let clipped = page.told(&Links, clip).unwrap().unwrap();
                assert_eq!((clipped[1].role, clipped[1].part, clipped[1].link.as_deref()), (ToldRole::Link, 1, Some("first")));
                assert_eq!((clipped[2].part, clipped[2].link.as_deref()), (2, Some("second")));
                assert_eq!((clipped[1].frame.width, clipped[2].frame.width), (8., 4.));
            }
            drop(guard);
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_page_asks_its_host_for_sizes_and_reports_why_it_refused() {
        let document = include_bytes!("../../../../Tests/Fixtures/format/format.v6.loomb");
        let open = |host| {
            super::super::open_hosted(
                Some(document),
                2,
                Some(&opening()),
                Asker::new(host, native),
            )
        };
        let page = open(1);
        assert_eq!(page.state, crate::DONE);
        assert!(ASKED.load(Ordering::Relaxed) > 0);
        assert_eq!(REFUSED.load(Ordering::Relaxed), 0);
        assert!(super::super::motion(page.id).length >= 9);
        let expected = super::super::element(page.id, 0);
        assert!(expected.length > 0);
        let expected_bytes = (*crate::find::<Vec<u8>>(expected.id).unwrap()).clone();
        assert!(crate::free(expected.id));
        let mut inline = vec![0u8; expected_bytes.len() + 16];
        let fast = super::super::element_into(page.id, 0, &mut inline);
        assert_eq!(fast.state, crate::DONE);
        assert_eq!(fast.id, 0);
        assert_eq!(fast.length, expected_bytes.len());
        assert_eq!(&inline[..fast.length], expected_bytes.as_slice());
        let mut tiny = [0u8; 2];
        let spilled = super::super::element_into(page.id, 0, &mut tiny);
        assert_eq!(spilled.state, crate::DONE);
        assert_ne!(spilled.id, 0);
        assert_eq!(spilled.length, expected_bytes.len());
        assert_eq!(*crate::find::<Vec<u8>>(spilled.id).unwrap(), expected_bytes);
        assert!(crate::free(spilled.id));
        assert_eq!(super::super::element_into(page.id, u32::MAX, &mut inline).state, crate::REFUSED);
        assert_eq!(super::super::element(page.id, u32::MAX).state, crate::REFUSED);
        assert!(crate::free(page.id));
        assert_eq!(open(2).state, crate::REFUSED);
        assert_eq!(REFUSED.load(Ordering::Relaxed), 1);
        assert!(!answer(u64::MAX, Some(b"")));
        assert!(ANSWERS.lock().unwrap().is_empty());
    }

    #[test]
    fn segment_wheel_keeps_the_hit_identity_and_moves_accessibility_slots() {
        use super::super::{motion_tests, segment_target, turn_segments};
        let doc = motion_tests::test_document(r#"Segments(titles: ["A", "B", "C", "D", "E", "F", "G"], selected: 0, fit: true).frame(width: 112, height: 40)"#);
        let page = super::super::open_hosted(Some(&doc), 2, Some(&opening()), Asker::new(1, native));
        assert_eq!(page.state, crate::DONE);
        let id = page.id;
        let center = crate::with_page_snapshot(id, |s| {
            let index = s.session.instances().iter().position(|n| n.kind == 0x1a).unwrap();
            let r = s.layout.layout.tree.n(s.layout.element(index).unwrap()).frame;
            (r.x + r.width / 2., r.y + r.height / 2.)
        }).unwrap();
        let target = || segment_target(id, center.0, center.1, Default::default()).unwrap();
        let offset = || crate::with_page_snapshot(id, |s| {
            let index = s.session.instances().iter().position(|n| n.kind == 0x1a).unwrap();
            s.display.drawing().unwrap().segment_offset(s.layout, s.layout.element(index).unwrap())
        }).unwrap();
        assert!(target().limit > 0.);
        assert!(segment_target(id, -100., -100., Default::default()).is_none());
        assert_eq!(turn_segments(target(), 0., -15., false), None);
        assert_eq!(turn_segments(target(), -15., 0., false), Some(2));
        assert_eq!(offset(), 15.);
        assert_eq!(turn_segments(target(), 0., 20., true), Some(2));
        assert_eq!(offset(), 0.);
        let stale = target();
        assert!(crate::free(id));
        assert_eq!(turn_segments(stale, -15., 0., false), None);
    }

    #[test]
    fn segment_children_recheck_the_label_slot_and_live_identity() {
        use super::super::{SpokenItem, motion_tests, spoken_segment};
        use crate::with_page_snapshot;
        let document = motion_tests::test_document(r#"Segments(titles: ["Chats", "Files"], selected: 1, fit: true).frame(width: 180, height: 32)"#);
        let page = super::super::open_hosted(Some(&document), 2, Some(&opening()), Asker::new(1, native));
        assert_eq!(page.state, crate::DONE);
        let id = page.id;
        let (instance, identity) = with_page_snapshot(id, |s| {
            let (i, e) = s.session.instances().iter().enumerate()
                .find(|(_, n)| n.kind == loom_runtime::layout::tree::Kind::Segments as u8).unwrap();
            (i as u32, e.identity.0)
        }).unwrap();
        let item = |identity| SpokenItem { page: id, identity, instance, focused: false, linked: false };
        let a = spoken_segment(item(identity), 0, "Chats").unwrap();
        let b = spoken_segment(item(identity), 1, "Files").unwrap();
        assert!(a.present && a.press && !a.selected && b.selected);
        assert!(a.frame.width > 0. && b.frame.x > a.frame.x);
        assert!(spoken_segment(item(identity), 1, "Chats").is_none());
        assert!(spoken_segment(item(identity), 2, "Files").is_none());
        assert!(spoken_segment(item(identity ^ 1), 0, "Chats").is_none());
        assert!(crate::free(id));
        assert!(spoken_segment(item(identity), 1, "Files").is_none());
    }

    #[test]
    fn the_width_of_segments_comes_from_the_width_of_their_titles() {
        let hex = "4c4f4f4d040004000141014201430000000000021a0003410006030501050205031e000300e000020000000001000100000700";
        let document: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let page = super::super::open_hosted(Some(&document), 2, Some(&opening()), Asker::new(1, native));
        assert_eq!(page.state, crate::DONE);
        let width = crate::with_page_snapshot(page.id, |s| {
            let at = s.session.instances().iter().position(|i| i.kind == 0x1a).unwrap();
            s.layout.layout.tree.n(s.layout.element(at).unwrap()).frame.width
        });
        assert_eq!(width, Some(3. * (40. + 16.) + 8.));
        assert!(crate::free(page.id));
    }

    #[test]
    fn a_field_of_the_app_is_as_tall_as_the_app_says() {
        let hex = "4c4f4f4d04000500046e616d6501610448696e7405776869746500010105020000000209000321000503250200110005040000000001000100000700";
        let document: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let prompt = crate::page::motion_tests::test_document(r#"
            state name = ""
            VStack { TextField("A placeholder that wraps", text: $name).placeholderLines(2) }
        "#);
        for document in [document, prompt] {
            for (host, height) in [(1, 16.), (2, 28.)] {
                let page = super::super::open_hosted(Some(&document), 2, Some(&opening()), Asker::new(host, native));
                let shown = crate::with_page_snapshot(page.id, |s| {
                    let at = s.session.instances().iter().position(|i| i.kind == loom_runtime::layout::tree::Kind::TextField as u8).unwrap();
                    s.layout.layout.tree.n(s.layout.element(at).unwrap()).frame.height
                });
                assert_eq!(shown, Some(height));
                assert!(crate::free(page.id));
            }
        }
    }

    #[test]
    fn a_painted_page_has_the_texts_of_its_fields_before_a_click_and_after_a_change() {
        use crate::page::{motion_tests::{packet, test_document}, Output, step};
        use loom_runtime::controls::field_label::FieldLabel;
        let shown = |id| {
            crate::with_painted_page(id, |s| {
                let texts = |layer| FieldLabel::read(s.layout, s.session, layer).unwrap().map(|label| label.text);
                (s.display.layers.len(), s.display.layers.iter().filter_map(texts).collect::<Vec<_>>())
            })
            .unwrap()
        };
        for (source, before, after) in [
            (r#"VStack { TextField("Name", text: $name); Toggle("On", isOn: $on) }"#, vec!["Ada"], vec!["Ada"]),
            (r#"VStack { if on { TextField("Name", text: $name) }; Text(name) }"#, vec![], vec!["Ada"]),
            (r#"VStack { Text(name); if on { Text("On") } }"#, vec![], vec![]),
        ] {
            let has_field = source.contains("TextField");
            let document = test_document(&format!("state on = false\nstate name = \"Ada\"\n{source}"));
            let page = super::super::open_hosted(Some(&document), 2, Some(&opening()), Asker::new(1, native));
            let (layers, texts) = shown(page.id);
            assert_eq!((layers > 0, texts), (has_field, before.iter().map(|text| text.to_string()).collect()), "{source}");
            assert_eq!(step(page.id, Some(&packet(Some(true), None)), Output::Advance).state, crate::DONE);
            let (layers, texts) = shown(page.id);
            assert_eq!((layers > 0, texts), (has_field, after.iter().map(|text| text.to_string()).collect()), "{source}");
            assert!(crate::free(page.id));
        }
    }

    #[test]
    fn keyframes_with_a_start_follow_the_media_clock_of_the_app() {
        let reads_clock = "4c4f4f4d060009000573696e63650a74696d652e6d65646961086475726174696f6e047465787401410142056c6174657206617070656172010303010400010103000102020301000003000609010d0000010100000105030004000005000a0003500b000328480008000302030206020505050600030001000005070013000001010f00012601000102000000020003040108000000070000";
        let has_start = "4c4f4f4d060007000141086475726174696f6e0573696e636504746578740574696d65730142010402030405000000000002030003000005011900032848000800030204000000000000f43f0602050105060602030004000000000000e03f000200000100010000070000";
        for (hex, host, shown) in [(reads_clock, 3, "B"), (reads_clock, 1, "A"), (has_start, 3, "B"), (has_start, 1, "A")] {
            let page = hosted(hex, host);
            let text = crate::with_page_snapshot(page, |s| {
                let at = s.session.instances().iter().position(|i| i.kind == Kind::Text as u8).unwrap();
                s.layout.letters(s.layout.element(at).unwrap()).unwrap().text.to_string()
            });
            assert_eq!(text.as_deref(), Some(shown));
            assert!(crate::free(page));
        }
    }

    static REQUESTS: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());

    extern "C" fn titles(host: u64, kind: u32, request: u64, length: usize) {
        if kind == TEXT {
            let question = crate::find::<Vec<u8>>(request).unwrap();
            REQUESTS.lock().unwrap().push(question.to_vec());
        }
        native(host, kind, request, length);
    }

    fn touch(kind: i64, x: f64, y: f64, end: &[Option<bool>]) -> Vec<u8> {
        let mut w = Writer(Vec::new());
        w.byte(6).unwrap();
        w.count(3 + end.len()).unwrap();
        w.byte(3).unwrap();
        w.put(&kind.to_le_bytes()).unwrap();
        for side in [x, y] {
            w.byte(4).unwrap();
            w.floats(&[side]).unwrap();
        }
        for part in end {
            w.byte(part.map_or(0, |on| 1 + u8::from(on))).unwrap();
        }
        w.0
    }

    fn send(page: u64, input: &[u8]) {
        let mut w = Writer(b"LPI1".to_vec());
        w.byte(6).unwrap();
        w.count(4).unwrap();
        w.put(&opening()[9..78]).unwrap();
        w.byte(6).unwrap();
        w.count(0).unwrap();
        w.byte(6).unwrap();
        w.count(3).unwrap();
        for whole in [0i64; 3] {
            w.byte(3).unwrap();
            w.put(&whole.to_le_bytes()).unwrap();
        }
        w.byte(6).unwrap();
        w.count(1).unwrap();
        w.put(input).unwrap();
        let answer = super::super::interaction::dispatch(page, Some(&w.0));
        assert_eq!(answer.state, crate::DONE);
        assert!(crate::free(answer.id));
    }

    #[test]
    fn choices_answer_when_the_host_measures_and_the_host_sees_where_they_are() {
        let text = include_str!("../../../runtime/tests/fixtures/choices.txt").trim();
        let document: Vec<_> = (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect();
        let asker = Asker::new(4, titles);
        let page = super::super::open_hosted(Some(&document), 2, Some(&opening()), asker);
        assert_eq!(page.state, crate::DONE);
        let asked = |text: &[u8]| {
            let requests = REQUESTS.lock().unwrap();
            requests.iter().filter(|r| r.windows(text.len()).any(|w| w == text)).count()
        };
        assert_eq!(asked(b"Archived messages"), 1);
        assert!(asked(b"medium") > 1);
        let state = |slot: usize| {
            crate::with_page_snapshot(page.id, |s| s.session.state()[slot]).unwrap()
        };
        let rows = |kind: Kind| {
            crate::with_page_snapshot(page.id, |s| {
                let items = s.session.instances();
                let at = items.iter().position(|i| i.kind == kind as u8).unwrap();
                let mut bytes = Vec::new();
                element_into(&s, at as u32, &mut bytes).unwrap();
                bytes
            })
            .unwrap()
        };
        let whole = |key: u16, n: i64| [&key.to_le_bytes()[..], &[3], &n.to_le_bytes()].concat();
        let has = |rows: &[u8], part: &[u8]| rows.windows(part.len()).any(|w| w == part);
        let place = [&POSITION_KEY.to_le_bytes()[..], &[4]].concat();
        let (at, end) = (70. + 150., [None, Some(false)]);
        let resting = rows(Kind::Segments);
        assert!(!has(&resting, &place));
        let press = |x, y| [touch(0, x, y, &[]), vec![3, 1, 0, 0, 0, 0, 0, 0, 0]].concat();
        let drag = |x, y| [touch(6, x, y, &[]), vec![3, 3, 0, 0, 0, 0, 0, 0, 0]].concat();
        let counted = |mut packet: Vec<u8>| {
            packet[1] += 1;
            packet
        };
        send(page.id, &counted(press(at, 105.)));
        send(page.id, &counted(drag(at - 40., 105.)));
        assert!(has(&rows(Kind::Segments), &place));
        send(page.id, &touch(1, at - 40., 105., &end));
        assert_eq!(state(2), Value::Int(1));
        let before = rows(Kind::StepSlider);
        assert!(!has(&before, &whole(VALUE_KEY, 3)));
        send(page.id, &counted(press(70. + 20., 214.)));
        send(page.id, &counted(drag(70. + 160., 214.)));
        send(page.id, &touch(1, 70. + 160., 214., &end));
        assert!(has(&rows(Kind::StepSlider), &whole(VALUE_KEY, 3)));
        assert_eq!(state(5), Value::Int(0));
        assert!(crate::free(page.id));
    }

    #[test]
    fn the_host_receives_only_the_visible_image_and_no_parent_hover_paint() {
        let doc = crate::page::motion_tests::test_document(
            r#"Image("rest").hoverImage("over").pressImage("down").hoverColor(.accent).frame(width: 24, height: 24)"#,
        );
        let hex = doc.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let page = hosted(&hex, 1);
        crate::with_page_snapshot(page, |s| {
            let mut bytes = Vec::new();
            element_into(&s, 0, &mut bytes).unwrap();
            assert!(bytes.windows(4).any(|w| w == b"rest"));
            assert!(!bytes.windows(4).any(|w| w == b"over" || w == b"down"));
            assert!(!bytes.windows(6).any(|w| w == b"accent"));
        }).unwrap();
        assert!(crate::free(page));
    }

    #[test]
    fn a_layer_anchor_neither_changes_the_text_resource_nor_invalidates_its_look() {
        let page = hosted_document(&crate::page::motion_tests::test_document(r#"
            VStack {
                Text("Title").scale(0.8).anchor(.center)
                Text("Title").scale(0.8).anchor(.leading)
                Text("Other").scale(0.8).anchor(.leading)
            }
        "#), 1);
        crate::with_page_snapshot(page, |s| {
            let mut looks = Looks::default();
            looks.begin(&s);
            let [first, moved, different] = [1, 2, 3].map(|at| {
                let mut bytes = Vec::new();
                element_into(&s, at, &mut bytes).unwrap();
                (looks.of(&s, s.layout.element(at as usize).unwrap(), at), bytes)
            });
            assert_ne!(first.0, 0);
            assert_eq!(first, moved);
            assert_ne!(first.0, different.0);
            assert_ne!(first.1, different.1);
        }).unwrap();
        assert!(crate::free(page));
    }

    #[test]
    fn element_look_tracks_controls_and_cached_ancestors() {
        let text = include_str!("../../../runtime/tests/fixtures/choices.txt").trim();
        let document: Vec<_> = (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect();
        let page = super::super::open_hosted(Some(&document), 2, Some(&opening()), Asker::new(4, native));
        assert_eq!(page.state, crate::DONE);
        let looks = std::cell::RefCell::new(Looks::default());
        let look = |kind: Kind| {
            crate::with_page_snapshot(page.id, |s| {
                let items = s.session.instances();
                let mut looks = looks.borrow_mut();
                looks.begin(&s);
                for at in (0..items.len() as u32).chain(0..items.len() as u32) {
                    let cached = looks.of(&s, s.layout.element(at as usize).unwrap(), at);
                    let mut fresh = Looks::default();
                    assert_ne!(cached, 0);
                    assert_eq!(cached, fresh.of(&s, s.layout.element(at as usize).unwrap(), at));
                }
                let at = items.iter().position(|i| i.kind == kind as u8).unwrap() as u32;
                looks.of(&s, s.layout.element(at as usize).unwrap(), at)
            })
            .unwrap()
        };
        let resting_segments = look(Kind::Segments);
        let resting_slider = look(Kind::StepSlider);
        let (at, end) = (70. + 150., [None, Some(false)]);
        let press = |x, y| [touch(0, x, y, &[]), vec![3, 1, 0, 0, 0, 0, 0, 0, 0]].concat();
        let drag = |x, y| [touch(6, x, y, &[]), vec![3, 3, 0, 0, 0, 0, 0, 0, 0]].concat();
        let counted = |mut packet: Vec<u8>| {
            packet[1] += 1;
            packet
        };
        send(page.id, &counted(press(at, 105.)));
        send(page.id, &counted(drag(at - 40., 105.)));
        assert_ne!(look(Kind::Segments), resting_segments);
        send(page.id, &touch(1, at - 40., 105., &end));
        send(page.id, &counted(press(70. + 20., 214.)));
        send(page.id, &counted(drag(70. + 160., 214.)));
        send(page.id, &touch(1, 70. + 160., 214., &end));
        assert_ne!(look(Kind::StepSlider), resting_slider);
        assert!(crate::free(page.id));
    }

    fn opening_with(insets: Option<[f64; 2]>, palette: &[(&str, &[f64])]) -> Vec<u8> {
        let mut w = Writer(b"LPI1".to_vec());
        w.byte(6).unwrap();
        w.count(5).unwrap();
        w.byte(6).unwrap();
        w.count(8 + if insets.is_some() { 2 } else { 0 }).unwrap();
        for side in [320., 480., 0., 1., 2.] {
            w.byte(4).unwrap();
            w.floats(&[side]).unwrap();
        }
        w.byte(3).unwrap();
        w.put(&0i64.to_le_bytes()).unwrap();
        w.byte(0).unwrap();
        w.byte(3).unwrap();
        w.put(&1i64.to_le_bytes()).unwrap();
        if let Some(edges) = insets {
            for side in edges {
                w.byte(4).unwrap();
                w.floats(&[side]).unwrap();
            }
        }
        for _ in 0..2 {
            w.byte(6).unwrap();
            w.count(0).unwrap();
        }
        w.byte(7).unwrap();
        w.count(palette.len()).unwrap();
        for &(name, rgba) in palette {
            w.string(name).unwrap();
            w.byte(6).unwrap();
            w.count(rgba.len()).unwrap();
            for &part in rgba {
                w.byte(4).unwrap();
                w.floats(&[part]).unwrap();
            }
        }
        w.byte(6).unwrap();
        w.count(7).unwrap();
        for whole in [0i64, 3] {
            w.byte(3).unwrap();
            w.put(&whole.to_le_bytes()).unwrap();
        }
        for part in [0., 50., 0., 0.] {
            w.byte(4).unwrap();
            w.floats(&[part]).unwrap();
        }
        for count in [1, 4] {
            w.byte(6).unwrap();
            w.count(count).unwrap();
        }
        for part in [0.1, 0.2, 0.3, 1.] {
            w.byte(4).unwrap();
            w.floats(&[part]).unwrap();
        }
        w.0
    }

    extern "C" fn hosted_check(host: u64, kind: u32, request: u64, length: usize) {
        if kind == REFUSAL {
            return;
        }
        native(host, kind, request, length);
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn hosted_open_fits_a_tenth_of_a_worker_stack() {
        let document = include_bytes!("../../../../Tests/Fixtures/format/format.v6.loomb");
        let config = opening_with(None, &[]);
        std::thread::Builder::new()
            .stack_size(48 * 1024)
            .spawn(move || {
                let page = super::super::open_hosted(Some(document), 2, Some(&config), Asker::new(1, hosted_check));
                assert_eq!(page.state, crate::DONE);
                assert!(crate::free(page.id));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn hosted_open_applies_insets_and_wallpaper_in_one_pass_and_rejects_bad_inputs() {
        let document = include_bytes!("../../../../Tests/Fixtures/format/format.v6.loomb");
        let config = opening_with(Some([48., 32.]), &[("accent", &[0.2, 0.4, 0.6, 1.0])]);
        let page = super::super::open_hosted(Some(document), 2, Some(&config), Asker::new(1, hosted_check));
        assert_eq!(page.state, crate::DONE);
        let revision = crate::with_page_snapshot(page.id, |s| s.revision);
        assert_eq!(revision, Some(1));
        assert!(crate::free(page.id));
        for bad in [[-1., 0.], [f64::NAN, 0.], [1e8, 0.]] {
            let bad_config = opening_with(Some(bad), &[]);
            let refused = super::super::open_hosted(Some(document), 2, Some(&bad_config), Asker::new(1, hosted_check));
            assert_eq!(refused.state, crate::REFUSED);
        }
        let short_color = opening_with(None, &[("accent", &[0.2, 0.4, 0.6])]);
        assert_eq!(
            super::super::open_hosted(Some(document), 2, Some(&short_color), Asker::new(1, hosted_check)).state,
            crate::REFUSED
        );
    }

    extern "C" fn streamed_host(host: u64, kind: u32, request: u64, length: usize) {
        if kind == SLOT_CHUNK {
            if host == 99 {
                return;
            }
            let question = crate::find::<Vec<u8>>(request).unwrap();
            assert_eq!(question.len(), 12);
            let slot = u32::from_le_bytes(question[0..4].try_into().unwrap());
            let start = u32::from_le_bytes(question[4..8].try_into().unwrap()) as usize;
            let count = u32::from_le_bytes(question[8..12].try_into().unwrap()) as usize;
            assert_eq!(slot, 0);
            let mut w = Writer(b"LPI1".to_vec());
            w.byte(6).unwrap();
            w.count(count).unwrap();
            for i in start..start + count {
                w.byte(7).unwrap();
                w.count(2).unwrap();
                w.string("id").unwrap();
                w.byte(3).unwrap();
                w.put(&(i as i64).to_le_bytes()).unwrap();
                w.string("label").unwrap();
                w.byte(5).unwrap();
                w.string("row").unwrap();
            }
            assert!(answer(request, Some(&w.0)));
            return;
        }
        hosted_check(host, kind, request, length);
    }

    #[test]
    fn hosted_open_streams_slot_chunks_and_rejects_missing_chunks() {
        let text = include_str!("../../../runtime/tests/fixtures/choices.txt").trim();
        let document: Vec<_> = (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect();
        let mut w = Writer(b"LPI1".to_vec());
        w.byte(6).unwrap();
        w.count(5).unwrap();
        w.byte(6).unwrap();
        w.count(8).unwrap();
        for side in [320., 480., 0., 1., 2.] {
            w.byte(4).unwrap();
            w.floats(&[side]).unwrap();
        }
        w.byte(3).unwrap();
        w.put(&0i64.to_le_bytes()).unwrap();
        w.byte(0).unwrap();
        w.byte(3).unwrap();
        w.put(&1i64.to_le_bytes()).unwrap();
        w.byte(6).unwrap();
        w.count(0).unwrap();
        w.byte(6).unwrap();
        w.count(1).unwrap();
        w.byte(6).unwrap();
        w.count(3).unwrap();
        w.byte(3).unwrap();
        w.put(&0i64.to_le_bytes()).unwrap();
        w.byte(0).unwrap();
        w.byte(3).unwrap();
        w.put(&300i64.to_le_bytes()).unwrap();
        w.byte(7).unwrap();
        w.count(0).unwrap();
        w.byte(0).unwrap();

        let page = super::super::open_hosted(Some(&document), 2, Some(&w.0), Asker::new(1, streamed_host));
        assert_eq!(page.state, crate::DONE);
        let len_and_last = crate::with_page_snapshot(page.id, |s| {
            let Value::List(range) = s.session.state()[0] else {
                panic!()
            };
            let values = s.session.values();
            let items = values.list(range).unwrap();
            let Value::Record(rec) = items[299] else {
                panic!()
            };
            let (keys, vals) = values.record(rec).unwrap();
            let id_pos = keys.iter().position(|&k| values.string(k).ok() == Some("id")).unwrap();
            (items.len(), vals[id_pos])
        });
        assert_eq!(len_and_last, Some((300, Value::Int(299))));
        assert!(crate::free(page.id));

        let refused = super::super::open_hosted(Some(&document), 2, Some(&w.0), Asker::new(99, streamed_host));
        assert_eq!(refused.state, crate::REFUSED);
        assert!(ANSWERS.lock().unwrap().is_empty());
    }

    #[test]
    fn symbol_lookup_sends_only_a_bounded_name_and_accepts_one_byte() {
        extern "C" fn symbols(host: u64, kind: u32, request: u64, _: usize) {
            if kind != SYMBOL_LOOKUP || with_fast_request(request, |bytes| bytes == b"\x04\0\0\0star") != Some(true) {
                return;
            }
            answer(request, Some(match host { 1 => &[1], 2 => &[1, 0], _ => &[0] }));
        }
        let host = Asker::new(1, symbols);
        assert!(host.draws_symbol("star"));
        assert!(!host.draws_symbol(""));
        assert!(!host.draws_symbol(&"x".repeat(129)));
        assert!(!Asker::new(2, symbols).draws_symbol("star"));
        assert!(!Asker::new(3, symbols).draws_symbol("star"));
    }

    #[test]
    fn raw_icon_metrics_take_a_name_and_validate_both_dimensions() {
        extern "C" fn metrics(host: u64, kind: u32, request: u64, _: usize) {
            if kind != IMAGE_DIMENSIONS
                || with_fast_request(request, |bytes| bytes == b"\x04\0\0\0star") != Some(true)
            {
                return;
            }
            let mut w = Writer(b"LPI1\x06\x02\0\0\0".to_vec());
            for side in [18.5, if host == 1 { 24.0 } else { -1.0 }] {
                w.byte(4).unwrap();
                w.floats(&[side]).unwrap();
            }
            answer(request, Some(&w.0));
        }
        let host = Asker::new(1, metrics);
        assert_eq!(host.image_dimensions("star"), Some([18.5, 24.0]));
        assert_eq!(host.image_dimensions(""), None);
        assert_eq!(host.image_dimensions("unknown"), None);
        assert_eq!(Asker::new(2, metrics).image_dimensions("star"), None);
    }

    #[test]
    fn fast_asks_handle_inline_heap_reentrant_and_refused_replies() {
        extern "C" fn reentrant(host: u64, kind: u32, request: u64, length: usize) {
            assert!(is_fast_id(request));
            let mut copy = vec![0u8; length];
            let read_ok = with_fast_request(request, |bytes| {
                copy.copy_from_slice(bytes);
                bytes.len() == length
            })
            .unwrap_or(false);
            assert!(read_ok);
            match host {
                1 => {
                    assert!(answer(request, Some(b"ok")));
                }
                2 => {
                    let big = vec![0x5au8; 200];
                    assert!(answer(request, Some(&big)));
                }
                3 => {
                    let inner = Asker::new(1, reentrant);
                    let mut nested = b"inner".to_vec();
                    let got = inner.ask_with(kind, &mut nested, |reply| Some(reply.to_vec()));
                    assert_eq!(got.as_deref(), Some(b"ok".as_slice()));
                    assert_eq!(nested, b"inner");
                    assert!(answer(request, Some(&copy)));
                }
                _ => {}
            }
        }

        let mut buf = b"hello".to_vec();
        let out = Asker::new(1, reentrant).ask_with(TEXT, &mut buf, |reply| Some(reply.to_vec()));
        assert_eq!(out.as_deref(), Some(b"ok".as_slice()));
        assert_eq!(buf, b"hello");

        let out = Asker::new(2, reentrant).ask_with(TEXT_BATCH, &mut buf, |reply| Some(reply.len()));
        assert_eq!(out, Some(200));
        assert_eq!(buf, b"hello");

        let out = Asker::new(3, reentrant).ask_with(FUNCTION, &mut buf, |reply| Some(reply.to_vec()));
        assert_eq!(out.as_deref(), Some(b"hello".as_slice()));
        assert_eq!(buf, b"hello");

        let out = Asker::new(4, reentrant).ask_with(TEXT, &mut buf, |reply| Some(reply.to_vec()));
        assert_eq!(out, None);
        assert_eq!(buf, b"hello");
        assert!(ANSWERS.lock().unwrap().is_empty());
    }

    #[test]
    fn a_text_of_a_right_to_left_page_says_its_direction_to_the_host() {
        use loom_compiler::{Options, Trust, libraries::Libraries};
        let source = "state i = 0\nVStack { Text(\"Hi\") Text(\"Hi\").layoutDirection(.leftToRight) StepSlider(value: $i, steps: [\"a\", \"b\"]) }";
        let options = Options {
            trust: Trust::App,
            prelude: None,
            libraries: &Libraries::standard(),
            resolver: None,
            source_id: None,
            lints: false,
            pixels: false,
        };
        let document = loom_compiler::compile(source, &options).unwrap().document.encoded().unwrap();
        let says = |flags: u8| {
            let surface = opening_flags(i64::from(flags));
            let page = super::super::open_hosted(Some(&document), 2, Some(&surface), Asker::new(1, native));
            assert_eq!(page.state, crate::DONE);
            let said = [1, 2, 3].map(|instance| {
                let row = super::super::element(page.id, instance);
                let bytes = crate::find::<Vec<u8>>(row.id).unwrap();
                assert!(crate::free(row.id));
                bytes.windows(11).any(|word| word == b"rightToLeft")
            });
            assert!(crate::free(page.id));
            said
        };
        assert_eq!(says(0), [false, false, false]);
        assert_eq!(says(2), [true, false, true]);
    }
}
