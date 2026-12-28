#![forbid(unsafe_code)]

pub(crate) mod audio;
pub(crate) mod expression;
mod frame;
mod state;
mod text_hit;
#[cfg(test)]
mod state_tests;
pub(crate) mod host;
mod input;
pub(crate) mod interaction;
pub use interaction::{TypingHost, set_typing_host};
mod library;
mod list_moves;
mod measurements;
mod media_slots;
mod queries;
mod row_ways;
mod offscreen;
mod scene_keys;
mod swipes;
pub(crate) mod selection;
use super::{LoomBridgeAnswer, bytes, find, keep};
use input::{integer, list, number, packet, text};
use loom_runtime::{
    access::AccessHost,
    controls::field_style::FieldHost,
    display::{Exits, Grid},
    hashing::Map,
    host::{Kind, NamedBinding},
    identity::InstanceId,
    layout::{
        box_model::Size,
        engine::TextAnswer,
        page::{TextHost, TextItem, TextPrep, TextPress, TextSpot},
    },
    model::{SlotId, Trust, Value},
    page::{Page, Scroll, Surface},
    session::{EvaluatedProperty, Event, HostRows, Input, ListOp},
    values::Values,
};
use loom_motion::{Curve, CurveKind};
use loom_runtime::session::Session;
use std::{collections::HashMap, sync::Mutex};

#[derive(Default)]
struct ScrollPlaces {
    revision: u64,
    range: std::ops::Range<u32>,
}

struct LivePage {
    audio: audio::Audio,
    selection: Option<selection::Selection>,
    scene_keys: [scene_keys::Keys; 2],
    scrolls: ScrollPlaces,
    moves: list_moves::Moves,
    swipe_calls: Vec<swipes::Call>,
    key_calls: Vec<swipes::KeyCall>,
    token_calls: Vec<swipes::TokenCall>,
    element_scratch: Vec<u8>,
    control_resources: Vec<Vec<u8>>,
    metrics: Measurements,
    library: std::sync::Arc<library::Library>,
    page: Page<'static>,
    surface: Surface,
    shown: (f64, f64),
}

type PageHandle = Mutex<Option<Box<LivePage>>>;

fn trust(code: u32) -> Option<Trust> {
    match code {
        0 => Some(Trust::Untrusted),
        1 => Some(Trust::User),
        2 => Some(Trust::App),
        _ => None,
    }
}

fn surface(value: Input<'_>) -> Option<Surface> {
    let &[
        width,
        height,
        now,
        factor,
        backing,
        flags,
        row_keep,
        resources,
        ..,
    ] = list(value)?
    else {
        return None;
    };
    let flags: u8 = integer(flags)?;
    Some(Surface {
        viewport: Size {
            width: number(width)?,
            height: number(height)?,
        },
        now: number(now)?,
        grid: Grid {
            factor: number(factor)?,
            backing: number(backing)?,
        },
        dark: flags & 1 != 0,
        right_to_left: flags & 2 != 0,
        reduces_motion: flags & 4 != 0,
        accessibility: flags & 8 != 0,
        reduces_transparency: flags & 32 != 0,
        inactive: flags & 64 != 0,
        fields: fields(value, flags & 128 != 0)?,
        row_keep: match row_keep {
            Input::Null => None,
            value => Some(number(value)?),
        },
        resources: integer(resources)?,
    })
}

fn looks_ahead(value: Input<'_>) -> bool {
    list(value).and_then(|all| integer::<u8>(*all.get(5)?)).is_some_and(|flags| flags & 16 != 0)
}

fn fields(value: Input<'_>, hosts_text_fields: bool) -> Option<FieldHost> {
    let host = FieldHost { hosts_text_fields, ..FieldHost::PLAIN };
    let Some(&own) = list(value)?.get(11) else {
        return Some(host);
    };
    let &[inset, Input::Bool(aligns_by_writing_direction), ref rest @ ..] = list(own)? else {
        return None;
    };
    let empty_secret_host = match rest {
        [] => false,
        [Input::Bool(empty)] => *empty,
        _ => return None,
    };
    Some(FieldHost { text_field_inset: number(inset)?, aligns_by_writing_direction, empty_secret_host, ..host })
}

fn insets(value: Input<'_>) -> Option<Option<[f64; 2]>> {
    match list(value)?.get(8..)? {
        &[] | &[Input::Null, Input::Null, _] | &[Input::Null, Input::Null, _, _] => Some(None),
        &[top, bottom] | &[top, bottom, _] | &[top, bottom, _, _] => Some(Some([number(top)?, number(bottom)?])),
        _ => None,
    }
}

fn host_rows(value: Input<'_>) -> Option<Vec<HostRows>> {
    let Some(&entry) = list(value)?.get(10) else {
        return Some(Vec::new());
    };
    list(entry)?.iter().map(|&entry| match list(entry)? {
        &[node, start, end] => {
            let range = integer(start)?..integer(end)?;
            (range.start <= range.end).then_some(HostRows { node: integer(node)?, range, retained: Vec::new() })
        }
        &[node, indices] => {
            let indices = list(indices)?.iter().copied().map(integer).collect::<Option<_>>()?;
            HostRows::sparse(integer(node)?, indices)
        }
        _ => None,
    }).collect()
}

#[derive(Default)]
struct Measurements {
    presses: Vec<Option<TextSpot>>,
    pointer_hit: Option<text_hit::TextHit>,
    texts: HashMap<String, HashMap<(u32, i64, u64), TextAnswer>>,
    images: HashMap<String, Size>,
    bytes: usize,
    missing: bool,
    requests: Option<measurements::Requests>,
    hosted: Option<Hosted>,
}

#[derive(Clone, Copy)]
struct TextSample {
    raw_width: f64,
    floored_width: f64,
    answer: TextAnswer,
    broke: Option<bool>,
}

impl TextSample {
    #[inline]
    fn matches(&self, width: f64, floored: f64) -> bool {
        if self.raw_width.to_bits() == width.to_bits() {
            return true;
        }
        if let Some(broke) = self.broke {
            if !floored.is_nan() && self.floored_width.to_bits() == floored.to_bits() {
                return true;
            }
            if !broke {
                let w = self.answer.size.width;
                if floored >= w && (floored <= self.floored_width || w < self.floored_width) {
                    return true;
                }
            }
        }
        false
    }

    #[inline]
    fn is_ideal(&self) -> bool {
        self.floored_width.is_infinite()
            || (self.broke == Some(false) && self.answer.size.width < self.floored_width)
    }
}

struct TextCache {
    first: TextSample,
    extra: Vec<TextSample>,
    next_evict: u8,
}

impl TextCache {
    #[inline]
    fn new(sample: TextSample) -> Self {
        Self {
            first: sample,
            extra: Vec::new(),
            next_evict: 0,
        }
    }

    #[inline]
    fn find(&self, width: f64, floored: f64) -> Option<(TextAnswer, Option<bool>)> {
        if self.first.matches(width, floored) {
            return Some((self.first.answer, self.first.broke));
        }
        for sample in &self.extra {
            if sample.matches(width, floored) {
                return Some((sample.answer, sample.broke));
            }
        }
        None
    }

    #[inline]
    fn find_ideal(&self) -> Option<(TextAnswer, Option<bool>)> {
        if self.first.is_ideal() {
            return Some((self.first.answer, self.first.broke));
        }
        for sample in &self.extra {
            if sample.is_ideal() {
                return Some((sample.answer, sample.broke));
            }
        }
        None
    }

    fn put(&mut self, sample: TextSample) {
        if self.extra.len() < 4 {
            self.extra.push(sample);
        } else {
            let slot = (self.next_evict as usize) & 3;
            self.next_evict = self.next_evict.wrapping_add(1);
            self.extra[slot] = sample;
        }
    }
}

#[inline]
fn floored_text_width(width: f64) -> f64 {
    if width.is_finite() {
        width.floor().max(0.0)
    } else if width.is_infinite() && width.is_sign_positive() {
        f64::INFINITY
    } else {
        f64::NAN
    }
}

#[inline]
fn bytes_hash(line_limit: i64, bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ (line_limit as u64);
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

struct Hosted {
    asker: host::Asker,
    raw_inputs: bool,
    resources: u64,
    bytes: usize,
    texts: Map<Box<[u8]>, TextCache>,
    pictures: Map<Box<[u8]>, Size>,
    controls: Map<Box<[u8]>, Option<Size>>,
    scratch: Vec<u8>,
    last_broke: Option<(InstanceId, Option<bool>)>,
    learned_widths: Map<u32, f64>,
    batch_supported: bool,
    deferring: bool,
    deferred: Vec<(u32, i64, f64)>,
    prep_req: Vec<u8>,
    prep_elem: Vec<u8>,
    prep_entries: Vec<(u64, u32, i64, usize, usize, bool, Option<f64>)>,
}

impl Hosted {
    fn media_time(&self) -> Option<f64> {
        let mut request = host::named("time.media")?;
        request.extend(0u32.to_le_bytes());
        self.asker.ask_with(host::FUNCTION, &mut request, |reply| packet(reply, number))
    }

    fn sizes(&mut self, kind: u32) -> Option<[f64; 2]> {
        self.asker.ask_with(kind, &mut self.scratch, input::size)
    }

    fn text_sizes(&mut self) -> Option<([f64; 2], Option<bool>)> {
        self.asker.ask_with(host::TEXT, &mut self.scratch, input::text_size)
    }

    fn charge(&mut self, size: usize) {
        self.bytes += size + 96;
        if self.bytes > 16 << 20 {
            self.texts.clear();
            self.pictures.clear();
            self.controls.clear();
            self.bytes = size + 96;
        }
    }

    fn reset_scratch(&mut self) {
        if self.scratch.capacity() > 4096 {
            self.scratch = Vec::with_capacity(512);
        } else {
            self.scratch.clear();
        }
    }

    fn note_wrapped_width(&mut self, node: u32, width: f64) {
        if !width.is_finite() {
            return;
        }
        match self.learned_widths.get(&node).copied() {
            None => {
                self.learned_widths.insert(node, width);
            }
            Some(known) if known == width || known.is_nan() => {}
            Some(_) => {
                self.learned_widths.insert(node, f64::NAN);
            }
        }
    }

    fn text(&mut self, item: &TextItem<'_>, width: f64, session: &Session<'_>) -> Option<TextAnswer> {
        let key_width = if width.is_finite() { width.floor().max(0.0) } else { f64::INFINITY };
        let floored = floored_text_width(width);
        self.reset_scratch();
        self.scratch.extend_from_slice(&key_width.to_le_bytes());
        self.scratch.extend_from_slice(&item.line_limit.to_le_bytes());
        host::append_text_measure(session, item.instance, &mut self.scratch)?;
        let inst = session.instances().get(item.instance as usize);
        let id = inst.map(|i| i.identity);
        let body = &self.scratch[8..];
        if let Some(cache) = self.texts.get(body) {
            if let Some((answer, broke)) = cache.find(width, floored) {
                self.last_broke = id.map(|id| (id, broke));
                return Some(answer);
            }
            if key_width.is_finite()
                && self.deferring
                && let Some((ideal, _)) = cache.find_ideal()
                && ideal.size.height > 0.0
            {
                self.deferred.push((item.instance, item.line_limit, key_width));
                let mut lines = (ideal.size.width / key_width.max(1.0)).ceil().max(1.0);
                if item.line_limit > 0 {
                    lines = lines.min(item.line_limit as f64);
                }
                self.last_broke = id.map(|id| (id, None));
                return Some(TextAnswer {
                    size: Size {
                        width: ideal.size.width.min(key_width),
                        height: ideal.size.height * lines,
                    },
                    reusable: false,
                });
            }
        }
        if self.deferring {
            self.deferred.push((item.instance, item.line_limit, key_width));
            self.last_broke = id.map(|id| (id, None));
            let est_w = if key_width.is_finite() { key_width.min(180.0) } else { 40.0 };
            return Some(TextAnswer {
                size: Size { width: est_w, height: 18.0 },
                reusable: false,
            });
        }
        let ([w, h], broke) = self.text_sizes()?;
        let answer = TextAnswer {
            size: Size { width: w, height: h },
            reusable: true,
        };
        let sample = TextSample {
            raw_width: width,
            floored_width: floored,
            answer,
            broke,
        };
        if let Some(cache) = self.texts.get_mut(&self.scratch[8..]) {
            cache.put(sample);
        } else {
            let key: Box<[u8]> = self.scratch[8..].into();
            self.charge(key.len());
            self.texts.insert(key, TextCache::new(sample));
        }
        if key_width.is_finite()
            && broke == Some(true)
            && let Some(inst) = inst
        {
            self.note_wrapped_width(inst.node.0, key_width);
        }
        self.last_broke = id.map(|id| (id, broke));
        Some(answer)
    }

    fn prepare_texts(&mut self, items: &[TextPrep], session: &Session<'_>) {
        if !self.batch_supported || items.is_empty() {
            return;
        }
        let mut req = std::mem::take(&mut self.prep_req);
        let mut elem_buf = std::mem::take(&mut self.prep_elem);
        let mut entries = std::mem::take(&mut self.prep_entries);
        req.clear();
        elem_buf.clear();
        entries.clear();
        req.extend_from_slice(&0u32.to_le_bytes());
        let mut expected_results = 0usize;
        let instances = session.instances();
        for &item in items {
            let start = elem_buf.len();
            if host::append_text_measure(session, item.instance, &mut elem_buf).is_none() {
                elem_buf.truncate(start);
                continue;
            }
            let end = elem_buf.len();
            let node = instances.get(item.instance as usize).map_or(u32::MAX, |i| i.node.0);
            let mut finite_w = if item.width.is_finite() {
                Some(item.width.floor().max(0.0))
            } else if !item.exact {
                self.learned_widths.get(&node).copied().filter(|w| w.is_finite())
            } else {
                None
            };
            let mut needs_ideal = finite_w.is_none();
            self.reset_scratch();
            self.scratch.extend_from_slice(&item.line_limit.to_le_bytes());
            self.scratch.extend_from_slice(&elem_buf[start..end]);
            if let Some(cache) = self.texts.get(self.scratch.as_slice()) {
                if cache.find_ideal().is_some() {
                    needs_ideal = false;
                }
                if let Some(w) = finite_w
                    && cache.find(w, w).is_some()
                {
                    finite_w = None;
                }
            }
            if !needs_ideal && finite_w.is_none() {
                elem_buf.truncate(start);
                continue;
            }
            let elem_len = end - start;
            let hash = bytes_hash(item.line_limit, &elem_buf[start..end]);
            let mut dup = false;
            for &(ph, _, ll, s, e, pi, pw) in &entries {
                if ph == hash
                    && ll == item.line_limit
                    && e - s == elem_len
                    && elem_buf[s..e] == elem_buf[start..end]
                {
                    if pi {
                        needs_ideal = false;
                    }
                    if pw == finite_w {
                        finite_w = None;
                    }
                    if !needs_ideal && finite_w.is_none() {
                        dup = true;
                        break;
                    }
                }
            }
            if dup {
                elem_buf.truncate(start);
                continue;
            }
            let wc = u8::from(finite_w.is_some());
            req.push(wc);
            req.push(u8::from(needs_ideal));
            if let Some(w) = finite_w {
                req.extend_from_slice(&w.to_le_bytes());
            }
            let Ok(len_u32) = u32::try_from(elem_len) else {
                elem_buf.truncate(start);
                continue;
            };
            req.extend_from_slice(&len_u32.to_le_bytes());
            req.extend_from_slice(&elem_buf[start..end]);
            expected_results += usize::from(needs_ideal) + usize::from(wc);
            entries.push((hash, node, item.line_limit, start, end, needs_ideal, finite_w));
        }
        if !entries.is_empty()
            && let Ok(count_u32) = u32::try_from(entries.len())
        {
            req[0..4].copy_from_slice(&count_u32.to_le_bytes());
            let asker = self.asker;
            let replied = asker.ask_with(host::TEXT_BATCH, &mut req, |reply| {
                if reply.len() != expected_results * 17 {
                    return Some(());
                }
                let mut at = 0usize;
                let mut take_one =
                    |hosted: &mut Self, node: u32, line_limit: i64, req_w: f64, elem: &[u8]| {
                        let w = f64::from_le_bytes(reply[at..at + 8].try_into().unwrap());
                        let h = f64::from_le_bytes(reply[at + 8..at + 16].try_into().unwrap());
                        let tag = reply[at + 16];
                        at += 17;
                        if !(0.0..=1e7).contains(&w) || !(0.0..=1e7).contains(&h) || tag > 2 {
                            return;
                        }
                        let broke = match tag {
                            1 => Some(false),
                            2 => Some(true),
                            _ => None,
                        };
                        let answer = TextAnswer {
                            size: Size { width: w, height: h },
                            reusable: true,
                        };
                        let sample = TextSample {
                            raw_width: req_w,
                            floored_width: req_w,
                            answer,
                            broke,
                        };
                        hosted.reset_scratch();
                        hosted.scratch.extend_from_slice(&line_limit.to_le_bytes());
                        hosted.scratch.extend_from_slice(elem);
                        if let Some(cache) = hosted.texts.get_mut(hosted.scratch.as_slice()) {
                            cache.put(sample);
                        } else {
                            let key: Box<[u8]> = hosted.scratch.as_slice().into();
                            hosted.charge(key.len());
                            hosted.texts.insert(key, TextCache::new(sample));
                        }
                        if req_w.is_finite() && broke == Some(true) && node != u32::MAX {
                            hosted.note_wrapped_width(node, req_w);
                        }
                    };
                for &(_, node, line_limit, start, end, needs_ideal, finite_w) in &entries {
                    let elem = &elem_buf[start..end];
                    if needs_ideal {
                        take_one(self, node, line_limit, f64::INFINITY, elem);
                    }
                    if let Some(fw) = finite_w {
                        take_one(self, node, line_limit, fw, elem);
                    }
                }
                Some(())
            });
            if replied.is_none() {
                self.batch_supported = false;
            }
        }
        if req.capacity() <= 65_536 {
            self.prep_req = req;
        }
        if elem_buf.capacity() <= 65_536 {
            self.prep_elem = elem_buf;
        }
        if entries.capacity() <= 512 {
            self.prep_entries = entries;
        }
    }

    fn title(&mut self, title: &str, size: f32, weight: Option<&str>, design: Option<&str>) -> Option<Size> {
        self.title_at(title, size, weight, design, None)
    }

    fn title_at(&mut self, title: &str, size: f32, weight: Option<&str>, design: Option<&str>, room: Option<f64>) -> Option<Size> {
        let offered = room.unwrap_or(f64::INFINITY);
        self.reset_scratch();
        self.scratch.extend_from_slice(&offered.to_le_bytes());
        self.scratch.extend_from_slice(&1i64.to_le_bytes());
        host::append_title(title, size, weight, design, None, room.is_some(), &mut self.scratch)?;
        let body = &self.scratch[8..];
        if let Some(cache) = self.texts.get(body)
            && let Some((known, _)) = cache.find(offered, offered)
        {
            return Some(known.size);
        }
        let ([width, height], broke) = self.text_sizes()?;
        let size = Size { width, height };
        let sample = TextSample {
            raw_width: offered,
            floored_width: offered,
            answer: TextAnswer {
                size,
                reusable: true,
            },
            broke,
        };
        if let Some(cache) = self.texts.get_mut(&self.scratch[8..]) {
            cache.put(sample);
        } else {
            let key: Box<[u8]> = self.scratch[8..].into();
            self.charge(key.len());
            self.texts.insert(key, TextCache::new(sample));
        }
        Some(size)
    }

    fn icon(&mut self, name: &str) -> Option<Size> {
        let [width, height] = if self.raw_inputs {
            self.asker.image_dimensions(name)?
        } else {
            let mut request = frame::Writer(vec![host::IMAGE_SIZE]);
            request.count(1)?;
            request.byte(5)?;
            request.string(name)?;
            self.asker.ask_with(host::BUILTIN, &mut request.0, input::size)?
        };
        Some(Size { width, height }).filter(|s| s.width > 0. && s.height > 0.)
    }

    fn picture(&mut self, instance: u32, session: &Session<'_>) -> Option<Size> {
        self.reset_scratch();
        host::append_element(session, instance, &mut self.scratch)?;
        if let Some(&known) = self.pictures.get(self.scratch.as_slice()) {
            return Some(known);
        }
        let [width, height] = self.sizes(host::PICTURE)?;
        let size = Size { width, height };
        let key: Box<[u8]> = self.scratch.as_slice().into();
        self.charge(key.len());
        self.pictures.insert(key, size);
        Some(size)
    }

    fn control_metric(&mut self, kind: u32, instance: u32, extent: f64, session: &Session<'_>) -> Option<Size> {
        self.reset_scratch();
        self.scratch.extend_from_slice(&extent.to_le_bytes());
        host::append_element(session, instance, &mut self.scratch)?;
        self.scratch.push(kind as u8);
        if let Some(&known) = self.controls.get(self.scratch.as_slice()) {
            return known;
        }
        self.scratch.pop();
        let size = self.sizes(kind).map(|[width, height]| Size { width, height });
        self.scratch.push(kind as u8);
        let key: Box<[u8]> = self.scratch.as_slice().into();
        self.charge(key.len());
        self.controls.insert(key, size);
        size
    }

    fn media(&self, instance: u32, offered: Size, session: &Session<'_>) -> Option<Size> {
        let instances = session.instances();
        let node = instances.get(instance as usize)?.node;
        let before = instances[..instance as usize].iter().filter(|other| other.node == node).count();
        let mut request = Vec::with_capacity(256);
        request.extend_from_slice(&offered.width.to_le_bytes());
        request.extend_from_slice(&offered.height.to_le_bytes());
        request.extend_from_slice(&node.0.to_le_bytes());
        request.extend_from_slice(&u32::try_from(before).ok()?.to_le_bytes());
        host::append_element(session, instance, &mut request)?;
        let [width, height] = self.asker.ask_with(host::MEDIA, &mut request, input::size)?;
        Some(Size { width, height })
    }
}

impl Measurements {
    fn new(value: Input<'_>) -> Option<Self> {
        let mut host = Self::default();
        for &entry in list(value)? {
            let size = |w, h| {
                let (width, height) = (number(w)?, number(h)?);
                ((0.0..=1e7).contains(&width) && (0.0..=1e7).contains(&height))
                    .then_some(Size { width, height })
            };
            match list(entry)? {
                &[
                    Input::Int(0),
                    instance,
                    Input::Text(s),
                    lines,
                    width,
                    w,
                    h,
                    Input::Bool(reusable),
                ] => {
                    let width = number(width)?;
                    if !(width >= 0.) {
                        return None;
                    }
                    let key = (integer(instance)?, integer(lines)?, width.to_bits());
                    host.bytes += 96 + s.len();
                    if host
                        .texts
                        .entry(s.to_owned())
                        .or_default()
                        .insert(
                            key,
                            TextAnswer {
                                size: size(w, h)?,
                                reusable,
                            },
                        )
                        .is_some()
                    {
                        return None;
                    }
                }
                &[Input::Int(1), Input::Text(name), w, h] => {
                    host.bytes += 64 + name.len();
                    if host.images.insert(name.to_owned(), size(w, h)?).is_some() {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        (host.bytes <= 16 << 20).then_some(host)
    }

    fn size_with(&self, updates: &Self, reset: bool) -> Option<usize> {
        if reset {
            return Some(updates.bytes);
        }
        if updates.bytes == 0 {
            return Some(self.bytes);
        }
        let mut added = 0;
        for (text, values) in &updates.texts {
            let prior = self.texts.get(text);
            for key in values.keys() {
                if prior.is_none_or(|p| !p.contains_key(key)) {
                    added += 96 + text.len();
                }
            }
        }
        for key in updates.images.keys() {
            if !self.images.contains_key(key) {
                added += 64 + key.len();
            }
        }
        let total = self.bytes.checked_add(added)?;
        if total > 16 << 20 {
            return None;
        }
        Some(total)
    }

    fn install(&mut self, updates: Self, reset: bool, total: usize) {
        if reset {
            *self = Self {
                hosted: self.hosted.take(),
                ..updates
            };
            return;
        }
        for (text, values) in updates.texts {
            self.texts.entry(text).or_default().extend(values);
        }
        self.images.extend(updates.images);
        self.bytes = total;
    }
}

impl AccessHost for Measurements {}
impl Measurements {
    fn measure(&mut self, item: TextItem<'_>, width: f64, style: Option<(Values<'_>, &[EvaluatedProperty])>) -> TextAnswer {
        self.texts
            .get(item.text)
            .and_then(|sizes| sizes.get(&(item.instance, item.line_limit, width.to_bits())))
            .copied()
            .unwrap_or_else(|| {
                self.missing = true;
                if let Some(requests) = &mut self.requests {
                    requests.text(item, width, style);
                }
                TextAnswer {
                    size: Size::default(),
                    reusable: false,
                }
            })
    }

}

impl Measurements {
    fn covered(&mut self, spot: &TextSpot, session: &Session<'_>) -> bool {
        if spot.uncovered > 0. || spot.spans == Value::Null && !spot.text.contains("||") {
            return false;
        }
        let Some(host) = self.hosted.as_mut() else { return false };
        host.reset_scratch();
        let area = spot.inner;
        for v in [spot.point.x - area.x, spot.point.y - area.y, area.width, area.height] {
            host.scratch.extend_from_slice(&v.to_le_bytes());
        }
        host::append_text_measure(session, spot.instance, &mut host.scratch).is_some()
            && host.asker.ask_with(host::SPOILER_HIT, &mut host.scratch, |reply| Some(reply == [1])).unwrap_or(false)
    }
}

impl TextHost for Measurements {
    fn pointer_action(&self) -> Option<&loom_runtime::controls::text_actions::TextActionHit> {
        self.pointer_hit.as_ref()?.action()
    }

    fn text_press(&mut self, spot: TextSpot, session: &Session<'_>) -> Option<TextPress> {
        if let Some(hit) = &self.pointer_hit && hit.instance == spot.instance {
            return hit.press.clone();
        }
        if self.covered(&spot, session) {
            return Some(TextPress::Hidden);
        }
        self.text_link(spot, session).map(TextPress::Link)
    }

    fn text_link(&mut self, spot: TextSpot, _: &Session<'_>) -> Option<String> {
        if self.hosted.is_some() && let Some(index) = spot.press_index {
            self.presses.resize_with(index + 1, || None);
            self.presses[index] = Some(spot);
        }
        None
    }

    fn media_time(&mut self) -> Option<f64> {
        self.hosted.as_ref()?.media_time()
    }

    fn segment_width(&mut self, title: &str, size: f32) -> Option<f64> {
        self.hosted.as_mut()?.title(title, size, Some("medium"), None).map(|s| s.width)
    }

    fn weighted_width(&mut self, title: &str, size: f32, weight: &str) -> Option<f64> {
        self.hosted.as_mut()?.title(title, size, Some(weight), None).map(|s| s.width)
    }

    fn line_size(&mut self, text: &str, size: f32, weight: f32, room: Option<f64>) -> Option<Size> {
        let weight = match weight {
            400. => None,
            500. => Some("medium"),
            _ => return None,
        };
        self.hosted.as_mut()?.title_at(text, size, weight, None, room)
    }

    fn icon_size(&mut self, name: &str) -> Option<Size> {
        match &mut self.hosted {
            Some(hosted) => hosted.icon(name),
            None => Some(self.image(name)).filter(|s| s.width > 0. && s.height > 0.),
        }
    }

    fn marker_width(&mut self, size: f32) -> Option<f64> {
        self.hosted.as_mut()?.title("A", size, None, None).map(|s| s.width)
    }

    fn text(&mut self, item: TextItem<'_>, width: f64) -> TextAnswer {
        self.measure(item, width, None)
    }

    fn field_prompt(&mut self, item: TextItem<'_>, width: f64, session: &loom_runtime::session::Session<'_>, props: &[EvaluatedProperty]) -> Option<TextAnswer> {
        if self.hosted.is_some() && session.instances().get(item.instance as usize)?.kind == loom_runtime::layout::tree::Kind::TextField as u8 {
            return None;
        }
        Some(self.styled_text(item, width, session.values(), props))
    }

    fn styled_text(&mut self, item: TextItem<'_>, width: f64, values: Values<'_>, props: &[EvaluatedProperty]) -> TextAnswer {
        self.measure(item, width, Some((values, props)))
    }

    fn text_size_only(&self) -> bool {
        self.hosted.is_some()
    }

    fn page_text_uses_session(&self) -> bool {
        self.hosted.is_some()
    }

    fn page_image_uses_session(&self) -> bool {
        self.hosted.is_some()
    }

    fn wants_prepare_texts(&self) -> bool {
        self.hosted.as_ref().is_some_and(|h| h.batch_supported)
    }

    fn prepare_texts(&mut self, items: &[TextPrep], session: &Session<'_>) {
        if let Some(hosted) = self.hosted.as_mut() {
            hosted.prepare_texts(items, session);
        }
    }

    fn set_deferring_texts(&mut self, deferring: bool) {
        if let Some(hosted) = self.hosted.as_mut() {
            hosted.deferring = deferring;
            if deferring {
                hosted.deferred.clear();
            }
        }
    }

    fn take_deferred_texts(&mut self) -> Vec<(u32, i64, f64)> {
        self.hosted.as_mut().map_or_else(Vec::new, |h| std::mem::take(&mut h.deferred))
    }

    fn text_baseline(&mut self, session: &Session<'_>, instance: u32) -> Option<f64> {
        Some(self.hosted.as_mut()?.control_metric(host::BASELINE, instance, 0.0, session)?.height)
    }

    fn field_baseline(&mut self, session: &Session<'_>, instance: u32, height: f64) -> Option<f64> {
        Some(self.hosted.as_mut()?.control_metric(host::BASELINE, instance, height, session)?.height)
    }

    fn text_broke(&mut self, id: InstanceId) -> Option<bool> {
        self.hosted
            .as_ref()?
            .last_broke
            .filter(|&(known, _)| known == id)
            .and_then(|(_, broke)| broke)
    }

    fn page_text(&mut self, item: TextItem<'_>, width: f64, session: &Session<'_>, props: &[EvaluatedProperty], _: loom_runtime::model::Value) -> TextAnswer {
        if let Some(answer) = self.hosted.as_mut().and_then(|h| h.text(&item, width, session)) {
            return answer;
        }
        self.styled_text(item, width, session.values(), props)
    }

    fn page_media(&mut self, instance: u32, offered: Size, session: &Session<'_>) -> Option<Size> {
        self.hosted.as_ref()?.media(instance, offered, session)
    }

    fn page_control(&mut self, instance: u32, width: f64, session: &Session<'_>) -> Option<Size> {
        self.hosted.as_mut()?.control_metric(host::CONTROL, instance, width, session)
    }

    fn page_image(&mut self, item: loom_runtime::layout::page::ImageItem<'_>, session: &Session<'_>) -> Size {
        if let Some(size) = self.hosted.as_mut().and_then(|h| h.picture(item.instance, session)) {
            return size;
        }
        self.image(item.name)
    }

    fn image(&mut self, name: &str) -> Size {
        self.images.get(name).copied().unwrap_or_else(|| {
            self.missing = true;
            if let Some(requests) = &mut self.requests {
                requests.image(name);
            }
            Size::default()
        })
    }
}

fn binding(value: Input<'_>) -> Option<NamedBinding<'_, 'static>> {
    let &[Input::Text(name), kind, access, min, max] = list(value)? else {
        return None;
    };
    Some(NamedBinding {
        name,
        kind: match integer::<u8>(kind)? {
            0 => Kind::Pure,
            1 => Kind::Action,
            2 => Kind::Source,
            3 => Kind::Async,
            _ => return None,
        },
        access: trust(integer(access)?)?,
        min_arguments: integer(min)?,
        max_arguments: integer(max)?,
        replies: &[],
    })
}

pub(crate) fn translations(data: Option<&[u8]>) -> LoomBridgeAnswer {
    keep(
        |_| 0,
        || {
            packet(data?, |root| {
                let Input::Record(entries) = root else {
                    return None;
                };
                let pairs = entries
                    .iter()
                    .map(|&(key, value)| Some((key, text(value)?)))
                    .collect::<Option<Vec<_>>>()?;
                loom_runtime::environment::Translations::new(pairs).ok()
            })
        },
    )
}

fn environment(
    fields: &[Input<'_>],
    discover: bool,
) -> Option<(
    std::sync::Arc<library::Library>,
    loom_runtime::environment::Environment<'static>,
)> {
    let (fields, palette) = match fields.split_last() {
        Some((Input::Record(tokens), rest)) => (rest, Some(*tokens)),
        _ => (fields, None),
    };
    let (replies, translations) = match fields {
        [replies @ .., source] if replies.len() == 2 => (
            replies,
            Some(find::<loom_runtime::environment::Translations>(integer(
                *source,
            )?)?),
        ),
        _ => (fields, None),
    };
    let library = std::sync::Arc::new(library::Library::new(
        library::Replies::read(replies)?,
        discover,
    )?);
    let mut env = library.environment();
    if let Some(palette) = palette {
        let colors = palette
            .iter()
            .map(|&(name, value)| {
                let &[r, g, b, a] = list(value)? else {
                    return None;
                };
                Some((name, [number(r)?, number(g)?, number(b)?, number(a)?]))
            })
            .collect::<Option<Vec<_>>>()?;
        env = env.with_palette(colors).ok()?;
    }
    if let Some(translations) = translations {
        env = env.with_translations(translations);
    }
    Some((library, env))
}

fn configured(
    document: Option<&[u8]>,
    access: u32,
    config: Option<&[u8]>,
    discover: bool,
) -> Option<(
    Result<(Box<LivePage>, bool, Option<measurements::Requests>), loom_runtime::session::OpenError>,
    std::sync::Arc<library::Library>,
)> {
    let document = document?;
    let access = trust(access)?;
    packet(config?, |root| {
        let [settings, metrics, bindings, slots, rest @ ..] = list(root)? else {
            return None;
        };
        let (library, mut env) = environment(rest, discover)?;
        let surface = surface(*settings)?;
        let mut host = Measurements::new(*metrics)?;
        host.requests = discover.then(Default::default);
        let bindings = list(*bindings)?
            .iter()
            .copied()
            .map(binding)
            .collect::<Option<Vec<_>>>()?;
        let mut initial = Vec::new();
        let mut source_answers = Vec::new();
        for &entry in list(*slots)? {
            match list(entry)? {
                &[id, value] => initial.push((SlotId(integer(id)?), value)),
                [Input::Text("source"), row @ ..] if row.len() == 3 => {
                    source_answers.push(Input::List(row))
                }
                _ => return None,
            }
        }
        if !source_answers.is_empty() {
            let sources = library::Library::new(
                library::Replies::read(&[Input::List(&source_answers)])?,
                false,
            )?;
            env = env.with_opening_sources(std::sync::Arc::new(sources));
        }
        let page = Page::open_owned_with_environment(
            document, access, &initial, &bindings, env, surface, &mut host,
        );
        Some((
            page.map(|page| {
                let requests = host.requests.take();
                let missing = host.missing;
                (
                    Box::new(LivePage {
                        audio: audio::Audio::default(),
                        selection: None,
                        scene_keys: Default::default(),
                        scrolls: ScrollPlaces::default(),
                        moves: Default::default(),
                        element_scratch: Vec::new(),
                        control_resources: Vec::new(),
                        swipe_calls: Vec::new(),
                        key_calls: Vec::new(),
                        token_calls: Vec::new(),
                        page,
                        surface,
                        shown: (f64::NAN, 0.),
                        metrics: host,
                        library: library.clone(),
                    }),
                    missing,
                    requests,
                )
            }),
            library,
        ))
    })
}

fn wallpaper(value: Input<'_>) -> Option<(loom_runtime::display::HostWallpaper, i64)> {
    use loom_runtime::display::HostWallpaper::{Color, Gradient, Pattern, Plain};
    if matches!(value, Input::Null) {
        return Some((Plain, 0));
    }
    let &[kind, phase, rotation, intensity, width, height, colors] = list(value)? else {
        return None;
    };
    let unit = |n| number(n).filter(|n| (0.0..=1.0).contains(n));
    let colors = list(colors)?
        .iter()
        .map(|&color| {
            let &[r, g, b, a] = list(color)? else {
                return None;
            };
            Some([unit(r)?, unit(g)?, unit(b)?, unit(a)?])
        })
        .collect::<Option<Vec<[f64; 4]>>>()?;
    let finite = |n| number(n).filter(|n| n.is_finite());
    let rotation = finite(rotation)?;
    let look = match integer(kind)? {
        0 => Color(*colors.first()?),
        1 => Gradient { colors, rotation },
        2 => Pattern {
            size: [finite(width)?, finite(height)?],
            colors,
            intensity: finite(intensity)?,
            rotation,
        },
        _ => return None,
    };
    Some((look, integer(phase)?))
}

pub(crate) fn open_hosted(
    document: Option<&[u8]>,
    access: u32,
    config: Option<&[u8]>,
    asker: host::Asker,
) -> LoomBridgeAnswer {
    let refuse = |reason: String| {
        asker.refuse(reason);
        None
    };
    keep(
        |_| 0,
        || {
            let (Some(document), Some(access), Some(config)) = (document, trust(access), config)
            else {
                return refuse("the opening call is incomplete".into());
            };
            let opened = packet(config, |root| {
                let &[settings, bindings, slots, colors, backdrop, ref mode @ ..] = list(root)? else {
                    return None;
                };
                let (mode, draws_pins, host_animates) = match mode {
                    [Input::Text("drawsPins")] => (&[][..], true, false),
                    [Input::Text("drawsPins"), Input::Bool(animates)] => (&[][..], true, *animates),
                    _ => (mode, false, false),
                };
                let (deferred, lookup) = match mode {
                    [] => (false, false),
                    [Input::Bool(true)] => (true, false),
                    [Input::Bool(deferred), Input::Text("rawInputs" | "translations")] => (*deferred, true),
                    _ => return None,
                };
                let edges = insets(settings)?;
                let rows = host_rows(settings)?;
                let surface = surface(settings)?;
                let bindings = list(bindings)?
                    .iter()
                    .copied()
                    .map(binding)
                    .collect::<Option<Vec<_>>>()?;
                let mut initial = Vec::new();
                let mut streamed = Vec::new();
                let mut snapshots = Vec::new();
                for &slot in list(slots)? {
                    match list(slot)? {
                        &[id, value] => initial.push((SlotId(integer(id)?), value)),
                        &[id, Input::Null, total, Input::Bool(true)] => {
                            let slot = SlotId(integer(id)?);
                            snapshots.push(slot);
                            streamed.push((slot, integer(total)?));
                        }
                        &[id, Input::Null, total] => {
                            streamed.push((SlotId(integer(id)?), integer(total)?))
                        }
                        _ => return None,
                    }
                }
                let Input::Record(colors) = colors else {
                    return None;
                };
                let colors = colors
                    .iter()
                    .map(|&(name, color)| {
                        let &[r, g, b, a] = list(color)? else {
                            return None;
                        };
                        Some((name, [number(r)?, number(g)?, number(b)?, number(a)?]))
                    })
                    .collect::<Option<Vec<(&str, [f64; 4])>>>()?;
                let (backdrop, phase) = wallpaper(backdrop)?;
                let library = std::sync::Arc::new(library::Library::hosted(asker, lookup));
                let mut metrics = Measurements {
                    hosted: Some(Hosted {
                        asker,
                        raw_inputs: lookup,
                        resources: surface.resources,
                        bytes: 0,
                        texts: Map::default(),
                        pictures: Map::default(),
                        controls: Map::default(),
                        scratch: Vec::with_capacity(512),
                        last_broke: None,
                        learned_widths: Map::default(),
                        batch_supported: true,
                        deferring: false,
                        deferred: Vec::new(),
                        prep_req: Vec::new(),
                        prep_elem: Vec::new(),
                        prep_entries: Vec::new(),
                    }),
                    ..Default::default()
                };
                let request = move |kind, slot: SlotId, start, count, req: &mut Vec<u8>, buf: &mut Vec<u8>| {
                    let (Ok(start), Ok(count)) = (u32::try_from(start), u32::try_from(count)) else {
                        return false;
                    };
                    req.clear();
                    req.extend_from_slice(&u32::from(slot.0).to_le_bytes());
                    req.extend_from_slice(&start.to_le_bytes());
                    req.extend_from_slice(&count.to_le_bytes());
                    asker.ask_into(kind, req, buf)
                };
                let mut env = library.environment().with_palette(colors).ok()?;
                if !snapshots.is_empty() {
                    env = env.with_snapshot(std::sync::Arc::new(move |slot, start, count| {
                        if !snapshots.contains(&slot) {
                            return None;
                        }
                        let mut req = Vec::with_capacity(12);
                        let mut buf = Vec::new();
                        request(host::SLOT_SNAPSHOT, slot, start, count, &mut req, &mut buf)
                            .then_some(buf)
                    }));
                }
                let mut req = Vec::with_capacity(12);
                let mut fetch = |slot, start, count, buf: &mut Vec<u8>| {
                    request(host::SLOT_CHUNK, slot, start, count, &mut req, buf)
                };
                let chunks = (!streamed.is_empty()).then_some(loom_runtime::session::StreamedSlots {
                    slots: &streamed,
                    fetch: &mut fetch,
                });
                let page = Page::prepare_hosted(
                    document,
                    access,
                    &initial,
                    chunks,
                    &bindings,
                    env,
                    surface,
                    edges,
                    rows,
                    (backdrop, phase),
                    deferred,
                    draws_pins,
                    host_animates,
                    &mut metrics,
                );
                Some(page.map(|page| Box::new(LivePage {
                    audio: audio::Audio::default(),
                    selection: None,
                    scene_keys: Default::default(),
                    scrolls: ScrollPlaces::default(),
                    moves: Default::default(),
                    swipe_calls: Vec::new(),
                    key_calls: Vec::new(),
                    token_calls: Vec::new(),
                    element_scratch: Vec::new(),
                    control_resources: Vec::new(),
                    page,
                    surface,
                    shown: (f64::NAN, 0.),
                    metrics,
                    library,
                })))
            });
            match opened {
                None => refuse("the opening packet is malformed".into()),
                Some(Err(error)) => refuse(format!("{error:?}")),
                Some(Ok(live)) if live.metrics.missing => {
                    refuse("a text or a picture was not measured".into())
                }
                Some(Ok(live)) => Some(Mutex::new(Some(live))),
            }
        },
    )
}

pub(crate) struct ControlResources<'a> {
    hosted: Option<&'a mut Hosted>,
    entries: &'a mut Vec<Vec<u8>>,
    next: usize,
}

impl ControlResources<'_> {
    pub(crate) fn clear(&mut self) {
        self.next = 0;
    }

    pub(crate) fn glass_waves(&self) -> bool {
        self.hosted.as_ref().is_some_and(|host| {
            host.asker.ask_with(host::GLASS_WAVES, &mut Vec::new(), |bytes| Some(bytes == [1])).unwrap_or(false)
        })
    }

    pub(crate) fn icon(&mut self, name: &str) -> Option<Size> {
        self.hosted.as_mut()?.icon(name)
    }

    pub(crate) fn measure(&mut self, text: &str, size: f32, weight: Option<&str>, design: Option<&str>) -> Option<Size> {
        self.hosted.as_mut()?.title(text, size, weight, design)
    }

    pub(crate) fn line_carets(&mut self, mut bytes: Vec<u8>) -> Option<Vec<f64>> {
        let host = self.hosted.as_mut()?;
        host.asker.ask_with(host::LINE_CARETS, &mut bytes, |reply| {
            packet(reply, |raw| {
                let values = list(raw)?;
                if values.len() > 130 { return None; }
                values.iter().map(|&v| number(v).filter(|x| x.is_finite())).collect()
            })
        })
    }

    pub(crate) fn panel(&mut self, session: &Session<'_>, instance: u32) -> Option<(u32, u64)> {
        use std::hash::{Hash, Hasher};
        let bytes = host::panel(session, instance)?;
        let mut key = loom_runtime::hashing::WordHasher::default();
        bytes.hash(&mut key);
        Some((self.keep(bytes)?, key.finish()))
    }

    pub(crate) fn store(&mut self, text: &str, size: f32, weight: Option<&str>, design: Option<&str>, color: u32) -> Option<u32> {
        let mut bytes = Vec::new();
        host::append_title(text, size, weight, design, Some(color), false, &mut bytes)?;
        self.keep(bytes)
    }

    pub(crate) fn keep(&mut self, bytes: Vec<u8>) -> Option<u32> {
        self.write_entry(|entry| *entry = bytes)
    }

    pub(crate) fn keep_copy(&mut self, bytes: &[u8]) -> Option<u32> {
        self.write_entry(|entry| {
            entry.clear();
            entry.extend_from_slice(bytes);
        })
    }

    fn write_entry(&mut self, write: impl FnOnce(&mut Vec<u8>)) -> Option<u32> {
        let index = u32::try_from(self.next).ok().filter(|&i| i < host::CONTROL_RESOURCE)?;
        if self.next == self.entries.len() {
            self.entries.push(Vec::new());
        }
        write(&mut self.entries[self.next]);
        self.next += 1;
        Some(host::CONTROL_RESOURCE | index)
    }
}

pub(crate) fn with_display<T>(
    id: u64,
    work: impl FnOnce(loom_runtime::page::Snapshot<'_, 'static>, &mut ControlResources<'_>) -> T,
) -> Option<T> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    let live = guard.as_mut()?;
    let entries = &mut live.control_resources;
    let mut labels = ControlResources { hosted: live.metrics.hosted.as_mut(), next: entries.len(), entries };
    let result = work(live.page.snapshot().ok()?, &mut labels);
    labels.entries.truncate(labels.next);
    Some(result)
}

pub(crate) fn element(id: u64, instance: u32) -> LoomBridgeAnswer {
    bytes(|| {
        let handle = find::<PageHandle>(id)?;
        let guard = handle.try_lock().ok()?;
        let live = guard.as_ref()?;
        host::shown_element(&live.page.snapshot().ok()?, instance, &live.control_resources)
    })
}

pub(crate) fn element_into(id: u64, instance: u32, dst: &mut [u8]) -> LoomBridgeAnswer {
    let Some(handle) = find::<PageHandle>(id) else {
        return super::REFUSED_ANSWER;
    };
    let Ok(mut guard) = handle.try_lock() else {
        return super::REFUSED_ANSWER;
    };
    let Some(live) = guard.as_mut() else {
        return super::REFUSED_ANSWER;
    };
    let mut scratch = std::mem::take(&mut live.element_scratch);
    let ok = live
        .page
        .snapshot()
        .ok()
        .and_then(|snapshot| host::shown_element_into(&snapshot, instance, &live.control_resources, &mut scratch))
        .is_some();
    if !ok {
        live.element_scratch = scratch;
        return super::REFUSED_ANSWER;
    }
    if scratch.len() <= dst.len() {
        let length = scratch.len();
        dst[..length].copy_from_slice(&scratch);
        live.element_scratch = scratch;
        return LoomBridgeAnswer {
            id: 0,
            length,
            state: super::DONE,
        };
    }
    drop(guard);
    bytes(|| Some(scratch))
}

#[repr(C)]
#[derive(Default)]
pub struct RevealLocation {
    pub frame: crate::scroll::ControlRect,
    offset: f64,
    node: u32,
    ordinal: u32,
    found: bool,
}

#[repr(C)]
#[derive(Default)]
pub struct SegmentTarget {
    pub(crate) page: u64,
    identity: u64,
    limit: f64,
}

#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Slide {
    distance: f64,
    instance: u32,
}

impl Slide {
    pub(crate) fn scroll(self) -> Option<loom_runtime::page::Scroll> {
        (self.distance != 0. && self.distance.is_finite())
            .then_some(loom_runtime::page::Scroll { instance: self.instance, distance: self.distance })
    }
}

pub(crate) fn segment_target(id: u64, x: f64, y: f64, slide: Slide) -> Option<SegmentTarget> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    let (identity, limit) = guard.as_mut()?.page.segment_wheel_at(loom_runtime::controls::Point { x, y }, slide.scroll()).ok()??;
    Some(SegmentTarget { page: id, identity, limit })
}

pub(crate) fn turn_segments(target: SegmentTarget, x: f64, y: f64, shift: bool) -> Option<u8> {
    let handle = find::<PageHandle>(target.page)?;
    let mut guard = handle.try_lock().ok()?;
    guard.as_mut()?.page.turn_segment_wheel(target.identity, x, y, shift).map(|changed| if changed { 2 } else { 1 })
}

pub(crate) fn swipe_target(id: u64, x: f64, y: f64, row: bool, slide: Slide) -> Option<u64> {
    wheel_target(id, x, y, Some(row), slide)
}

pub(crate) fn wheel_target(id: u64, x: f64, y: f64, swipe: Option<bool>, slide: Slide) -> Option<u64> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    let page = &mut guard.as_mut()?.page;
    let point = loom_runtime::controls::Point { x, y };
    let index = match swipe {
        Some(row) => page.swipe_target(point, row, slide.scroll()),
        None => page.wheel_handler(point, slide.scroll()),
    }.ok()??;
    element_name(page, index)
}

pub(crate) fn pinch_handler(id: u64, x: f64, y: f64, rotate: bool, slide: Slide) -> Option<u64> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    let page = &mut guard.as_mut()?.page;
    let kind = if rotate { loom_runtime::controls::batch::Pinch::Rotate } else { loom_runtime::controls::batch::Pinch::Magnify };
    let index = page.pinch_handler(kind, loom_runtime::controls::Point { x, y }, slide.scroll()).ok()??;
    element_name(page, index)
}

fn element_name(page: &loom_runtime::page::Page<'_>, index: u32) -> Option<u64> {
    let index = index as usize;
    let instances = page.snapshot().ok()?.session.instances();
    let node = instances.get(index)?.node.0;
    Some((u64::from(node) << 32) | u64::from(crate::mac_display::name(instances, index)))
}

#[test]
fn swipe_targets_separate_button_strips_from_view_gestures() {
    let id = motion_tests::test_page(r##"state n = 0
VStack(spacing: 0) {
    Rect().frame(width: 80, height: 40).reveal(leading: [["id": "read", "title": "Read", "color": "#8e8e93"]]) { n += 1 }
    Rect().frame(width: 80, height: 40).onSwipe { n += direction }
    Rect().frame(width: 80, height: 40).onSwipe { n += direction }.disabled(true)
}"##);
    assert!(swipe_target(id, 210., 640., true, Slide::default()).is_some());
    assert!(swipe_target(id, 210., 640., false, Slide::default()).is_none());
    assert!(swipe_target(id, 210., 680., false, Slide::default()).is_some());
    assert!(swipe_target(id, 210., 680., true, Slide::default()).is_none());
    assert!(swipe_target(id, 210., 720., false, Slide::default()).is_none());
    assert!(crate::free(id));
}

#[test]
fn a_slid_page_finds_the_wheel_target_that_is_drawn_under_the_pointer() {
    let id = motion_tests::test_page(r##"state n = 0
ScrollView {
    VStack(spacing: 0) {
        Rect().frame(height: 190)
        ScrollView { Rect().frame(height: 600) }.frame(height: 120)
        Rect().frame(height: 40).fillWidth().onSwipe { n += direction }
        Segments(titles: ["One", "Two"], selected: 0).onChange { n += 1 }.fillWidth().frame(height: 40)
        Rect().frame(height: 40).fillWidth().onScroll { n += 1 }
        ZStack { Rect().fillWidth().fillHeight() }.fillWidth().frame(height: 40).swallowsScroll()
        Rect().frame(height: 3000)
    }.fillWidth()
}.fillWidth().fillHeight()"##);
    let hit = |y, slide| wheel_hit(id, 80., y, false, false, slide).unwrap();
    let still = Slide::default();
    let (outer, inner) = (hit(20., still), hit(250., still));
    assert!(outer >= 0 && inner > outer);
    let slide = Slide { distance: 90., instance: outer as u32 };
    let places = |slide| {
        let shown = |found: &dyn Fn(f64) -> bool| (0..12).map(|row| f64::from(row) * 40. + 10.).filter(|&y| found(y)).collect::<Vec<_>>();
        [
            shown(&|y| hit(y, slide) == inner),
            shown(&|y| swipe_target(id, 80., y, false, slide).is_some()),
            shown(&|y| segment_target(id, 80., y, slide).is_some()),
            shown(&|y| wheel_target(id, 80., y, None, slide).is_some()),
            shown(&|y| wheel_blocked(id, 80., y, false, slide).unwrap()),
        ]
    };
    for _ in 0..2 {
        assert_eq!(places(slide), [vec![130., 170., 210.], vec![250.], vec![290.], vec![330.], vec![370.]]);
        assert_eq!(places(still), [vec![210., 250., 290.], vec![330.], vec![370.], vec![410.], vec![450.]]);
    }
    assert!(crate::free(id));
}

#[cfg(test)]
fn blocking_page(strip: &str, right_to_left: bool) -> u64 {
    let source = format!("state page = 0
ZStack(alignment: .topLeading) {{
    Pager(selection: $page) {{ Rect(); Rect() }}.frame(width: 200, height: 200)
    {strip}
}}.frame(width: 200, height: 200)");
    let mut config = motion_tests::packet(None, None);
    if right_to_left {
        config[60] = 2;
    }
    let answer = open(Some(&motion_tests::test_document(&source)), 2, Some(&config));
    assert_eq!(answer.state, crate::DONE);
    answer.id
}

#[cfg(test)]
fn pager_blocked_at(id: u64, x: f64, y: f64) -> bool {
    paging_blocked(id, x, y, Slide::default()).unwrap()
}

#[cfg(test)]
const STRIP: &str = "HStack { Rect().frame(width: 40, height: 30) }.frame(width: 200, height: 40).background(.card)";

#[test]
fn a_swipe_over_a_strip_that_blocks_paging_does_not_page() {
    let id = blocking_page(&format!("{STRIP}.blocksPaging()"), false);
    assert!(pager_blocked_at(id, 100., 20.));
    assert!(!pager_blocked_at(id, 100., 100.));
    assert!(crate::free(id));
    let id = blocking_page(STRIP, false);
    assert!(!pager_blocked_at(id, 100., 20.));
    assert!(crate::free(id));
}

#[test]
fn a_swipe_beside_the_strip_that_blocks_paging_still_pages() {
    let id = blocking_page("HStack { Rect().frame(width: 40, height: 30) }.frame(width: 100, height: 40).background(.card).blocksPaging()", false);
    assert!(pager_blocked_at(id, 50., 20.));
    assert!(!pager_blocked_at(id, 150., 20.));
    assert!(!pager_blocked_at(id, 50., 100.));
    assert!(crate::free(id));
}

#[test]
fn a_decoration_drawn_above_the_strip_hides_blocks_paging() {
    let id = blocking_page(&format!("{STRIP}.blocksPaging()\n    Rect().frame(width: 100, height: 40)"), false);
    assert!(!pager_blocked_at(id, 50., 20.));
    assert!(pager_blocked_at(id, 150., 20.));
    assert!(crate::free(id));
    let id = blocking_page(&format!("{STRIP}.blocksPaging()\n    Rect().frame(width: 100, height: 40).hitThrough()"), false);
    assert!(!pager_blocked_at(id, 50., 20.));
    assert!(pager_blocked_at(id, 150., 20.));
    assert!(crate::free(id));
}

#[test]
fn blocks_paging_with_a_false_condition_does_not_block() {
    let id = blocking_page(&format!("{STRIP}.blocksPaging(false)"), false);
    assert!(!pager_blocked_at(id, 100., 20.));
    assert!(crate::free(id));
    let id = blocking_page(&format!("{STRIP}.blocksPaging(true)"), false);
    assert!(pager_blocked_at(id, 100., 20.));
    assert!(crate::free(id));
}

#[test]
fn a_strip_that_blocks_paging_is_found_where_a_right_to_left_page_draws_it() {
    let strip = "HStack { Rect().frame(width: 40, height: 30) }.frame(width: 100, height: 40).background(.card).blocksPaging()";
    let id = blocking_page(strip, true);
    // The 200 wide page sits at the right edge of the 420 wide viewport, so its leading strip is the right half of it.
    assert!(pager_blocked_at(id, 370., 20.));
    assert!(!pager_blocked_at(id, 270., 20.));
    assert!(!pager_blocked_at(id, 370., 100.));
    assert!(crate::free(id));
}

#[test]
fn a_scroll_view_is_where_a_slid_page_shows_it() {
    let id = motion_tests::test_page(r##"ScrollView {
    VStack(spacing: 0) {
        Rect().frame(height: 190)
        ScrollView { Rect().frame(height: 600) }.frame(height: 120).fillWidth()
        Rect().frame(height: 3000)
    }.fillWidth()
}.fillWidth().fillHeight()"##);
    let hit = |y| wheel_hit(id, 80., y, false, false, Slide::default()).unwrap() as u32;
    let (outer, inner) = (hit(20.), hit(250.));
    let top = |scroll, distance, instance| scroll_frame(id, scroll, Slide { distance, instance }).unwrap().y;
    let rows = |scroll, distance, instance| crate::navigation::row_content(id, scroll, Slide { distance, instance }).unwrap().y;
    let (page, list) = (top(outer, 0., 0), top(inner, 0., 0));
    assert_eq!(list - page, 190.);
    assert_eq!([top(inner, 90., outer), top(outer, 90., outer), top(inner, 90., inner)], [list - 90., page, list]);
    assert_eq!([rows(inner, 0., 0), rows(inner, 90., outer), rows(inner, 90., inner)], [list, list - 90., list - 90.]);
    assert_eq!(rows(outer, 90., outer), page - 90.);
    assert!(scroll_frame(id, u32::MAX, Slide::default()).is_none());
    assert!(crate::free(id));
}

pub(crate) fn wheel_blocked(id: u64, x: f64, y: f64, paging: bool, slide: Slide) -> Option<bool> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    guard.as_mut()?.page.wheel_blocked(loom_runtime::controls::Point { x, y }, paging, slide.scroll()).ok()
}

pub(crate) fn paging_blocked(id: u64, x: f64, y: f64, slide: Slide) -> Option<bool> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    guard.as_mut()?.page.paging_blocked(loom_runtime::controls::Point { x, y }, slide.scroll()).ok()
}

pub(crate) fn wheel_hit(id: u64, x: f64, y: f64, horizontal: bool, bounce: bool, slide: Slide) -> Option<isize> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    let point = (x.is_finite() && y.is_finite()).then_some(loom_runtime::controls::Point { x, y });
    let found = guard.as_mut()?.page.wheel_hit(point, horizontal, bounce, slide.scroll()).ok()?;
    Some(found.map_or(-1, |index| index as isize))
}

pub(crate) fn scroll_frame(id: u64, scroll: u32, slide: Slide) -> Option<crate::scroll::ControlRect> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    let f = guard.as_mut()?.page.scroll_frame(scroll, slide.scroll()).ok()??;
    Some(crate::scroll::ControlRect { x: f.x, y: f.y, width: f.width, height: f.height })
}

pub(crate) fn scroll_instance(id: u64, name: Option<&str>) -> Option<isize> {
    let handle = find::<PageHandle>(id)?;
    let guard = handle.try_lock().ok()?;
    guard.as_ref()?.page.scroll_instance(name).map(|i| i as isize)
}

pub(crate) fn popover_anchor(id: u64, name: &str, visible: crate::scroll::ControlRect) -> Option<crate::scroll::ControlRect> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    let f = guard.as_mut()?.page.popover_anchor(name).ok()??;
    Some(crate::menu::clip(crate::scroll::ControlRect {
        x: f.x,
        y: f.y,
        width: f.width,
        height: f.height,
    }, visible))
}

pub(crate) fn menu_frame(id: u64, row: usize) -> Option<crate::scroll::ControlRect> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    let f = guard.as_mut()?.page.menu_frame(row)?;
    Some(crate::scroll::ControlRect { x: f.x, y: f.y, width: f.width, height: f.height })
}

pub(crate) fn menu_rows(id: u64, entries: &[loom_runtime::controls::submenu::Entry], point: loom_runtime::controls::Point, highlight: bool) -> Option<loom_runtime::controls::submenu::Rows> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    guard.as_mut()?.page.menu_rows(entries, point, highlight).ok()
}

pub(crate) fn reveal_ready(id: u64, name: &str) -> Option<bool> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    Some(guard.as_mut()?.page.reveal_ready(name))
}

pub(crate) fn reveal_location(id: u64, name: &str, scroll: u32) -> Option<RevealLocation> {
    if name.is_empty() { return None; }
    let handle = find::<PageHandle>(id)?;
    let guard = handle.try_lock().ok()?;
    let page = &guard.as_ref()?.page;
    let instance = page.named_instance(name)?;
    let snapshot = page.snapshot().ok()?;
    let (frame, offset) = snapshot.layout.reveal_location(instance, scroll)?;
    let instances = snapshot.session.instances();
    let node = instances.get(instance as usize)?.node.0;
    let ordinal = crate::mac_display::name(instances, instance as usize);
    Some(RevealLocation {
        frame: crate::scroll::ControlRect { x: frame.x, y: frame.y, width: frame.width, height: frame.height },
        node, ordinal, offset, found: true,
    })
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollJump {
    edge: f64,
    scroll: isize,
    taken: bool,
}

impl Default for ScrollJump {
    fn default() -> Self {
        Self { edge: 0., scroll: -1, taken: false }
    }
}

pub(crate) fn request_scroll(id: u64, request: loom_runtime::layout::request::ScrollRequest, previous: Option<&str>, queues: bool) -> Option<ScrollJump> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    let page = &mut guard.as_mut()?.page;
    if queues {
        page.request_scroll_after(request, previous);
        return Some(ScrollJump { taken: true, ..Default::default() });
    }
    let (scroll, edge) = page.scroll_moved_by(&request)?;
    Some(ScrollJump { edge, scroll: scroll as isize, taken: false })
}

pub(crate) fn motion(id: u64) -> LoomBridgeAnswer {
    use loom_runtime::layout::tree::Kind as Element;
    bytes(|| {
        let handle = find::<PageHandle>(id)?;
        let mut guard = handle.try_lock().ok()?;
        let live = guard.as_mut()?;
        let slides = live.page.slide_targets();
        let (moving, due) = live.page.motion_schedule();
        let is_busy = live.page.shows_busy().ok()?;
        let snapshot = live.page.snapshot().ok()?;
        let mut w = frame::Writer(vec![moving.into()]);
        w.floats(&[due])?;
        let instances = snapshot.session.instances();
        let revision = snapshot.session.revision();
        let scan = if live.scrolls.revision == revision {
            live.scrolls.range.clone()
        } else {
            0..u32::try_from(instances.len()).ok()?
        };
        let mut range = 0..0;
        for at in scan {
            let instance = &instances[at as usize];
            if !matches!(Element::from_code(instance.kind), Some(Element::Scroll | Element::HScroll)) {
                continue;
            }
            if range.is_empty() {
                range.start = at;
            }
            range.end = at + 1;
            let Some(e) = snapshot.layout.element(at as usize) else {
                continue;
            };
            let offset = snapshot.layout.layout.tree.offset(e);
            let content = snapshot.layout.layout.tree.content(e);
            let frame = snapshot.layout.layout.tree.n(e).frame;
            w.u32(at)?;
            w.u32(instance.node.0)?;
            let x = slides.iter().find(|(strip, _)| *strip == e).map_or(offset.x, |slide| slide.1);
            w.floats(&[x, offset.y, content.width, content.height, frame.width, frame.height])?;
            if let Some((node, row, place)) = snapshot.layout.row_in_view(e) {
                w.u32(u32::MAX)?;
                w.u32(node)?;
                w.u32(u32::try_from(row).ok()?)?;
                w.floats(&[place])?;
            }
        }
        w.0[0] |= u8::from(is_busy) << 1 | u8::from(snapshot.layout.is_moving()) << 2 | u8::from(snapshot.layout.has_swiped_rows()) << 3;
        live.scrolls.revision = revision;
        live.scrolls.range = range;
        Some(w.0)
    })
}

pub(crate) fn schema(document: Option<&[u8]>, access: u32) -> LoomBridgeAnswer {
    use loom_runtime::{
        binary::DecodeProfile,
        document::{VectorLimits, decode, decode_with_vector_limits},
    };
    bytes(|| {
        let document = document?;
        let doc = match trust(access)? {
            Trust::App => decode(document, DecodeProfile::Bundled),
            _ => decode_with_vector_limits(
                document,
                DecodeProfile::Standard,
                VectorLimits::UNTRUSTED,
            ),
        }
        .ok()?;
        let mut w = frame::Writer(Vec::new());
        w.put(b"LPS1")?;
        w.count(doc.slots.len())?;
        for slot in &doc.slots {
            w.string(doc.constants.string(slot.name)?)?;
        }
        w.count(doc.functions.len())?;
        for &id in &doc.functions {
            w.string(doc.constants.string(id)?)?;
        }
        Some(w.0)
    })
}

pub(crate) fn open(
    document: Option<&[u8]>,
    access: u32,
    config: Option<&[u8]>,
) -> LoomBridgeAnswer {
    keep(
        |_| 0,
        || {
            let (live, missing, _) = configured(document, access, config, false)?.0.ok()?;
            (!missing).then(|| Mutex::new(Some(live)))
        },
    )
}

pub(crate) fn requirements(
    document: Option<&[u8]>,
    access: u32,
    config: Option<&[u8]>,
) -> LoomBridgeAnswer {
    bytes(|| {
        let (result, library) = configured(document, access, config, true)?;
        if let Some(requests) = library.requests()? {
            return Some(requests);
        }
        match result {
            Ok((live, _, requests)) => requests?.encode(live.page.snapshot().ok()?),
            Err(error) => {
                let mut message = b"LPE1".to_vec();
                message.extend_from_slice(format!("{error:?}").as_bytes());
                Some(message)
            }
        }
    })
}

fn optional_integer<T: TryFrom<i64>>(value: Input<'_>) -> Option<Option<T>> {
    match value {
        Input::Null => Some(None),
        value => Some(Some(integer(value)?)),
    }
}

fn list_operation(value: Input<'_>) -> Option<ListOp<'_>> {
    Some(match list(value)? {
        &[Input::Int(0), at, record] => ListOp::Insert {
            at: integer(at)?,
            record,
        },
        &[Input::Int(1), key, record, at] => ListOp::Update {
            key,
            record,
            at: optional_integer(at)?,
        },
        &[Input::Int(2), key, Input::Record(fields), at] => ListOp::Patch {
            key,
            fields,
            at: optional_integer(at)?,
        },
        &[Input::Int(3), key, at] => ListOp::Remove {
            key,
            at: optional_integer(at)?,
        },
        &[Input::Int(4), key, to, from] => ListOp::Move {
            key,
            to: integer(to)?,
            from: optional_integer(from)?,
        },
        &[Input::Int(5), at, count, Input::List(records)] => ListOp::Splice {
            at: integer(at)?,
            count: integer(count)?,
            records,
        },
        _ => return None,
    })
}

fn event<'a>(
    value: Input<'a>,
    batches: &mut impl Iterator<Item = &'a [ListOp<'a>]>,
) -> Option<Event<'a>> {
    Some(match list(value)? {
        &[Input::Int(0), id, v] => Event::Set(SlotId(integer(id)?), v),
        &[Input::Int(1), name, args] => Event::Handler(text(name)?, list(args)?),
        &[Input::Int(2), time] => Event::Clock(number(time)?),
        &[Input::Int(3), instance, property, args] => Event::ActivateWith {
            instance: integer(instance)?,
            property: integer(property)?,
            arguments: list(args)?,
        },
        &[Input::Int(4), id, generation, value] => Event::Source {
            slot: SlotId(integer(id)?),
            generation: integer(generation)?,
            value,
        },
        &[Input::Int(5), request, branch, Input::Bool(success), value] => Event::Reply {
            request: integer(request)?,
            branch: integer(branch)?,
            answer: if success { Ok(value) } else { Err(value) },
        },
        &[Input::Int(6), instance, from, to] => Event::Move {
            instance: integer(instance)?,
            from: integer(from)?,
            to: integer(to)?,
        },
        &[Input::Int(7), slot, field, generation, _] => Event::ListOps {
            slot: SlotId(integer(slot)?),
            field: match field {
                Input::Null => None,
                name => Some(text(name)?),
            },
            generation: optional_integer(generation)?,
            ops: batches.next()?,
        },
        &[Input::Int(8), slot, generation, name, args] => Event::SourceHandler {
            slot: SlotId(integer(slot)?),
            generation: integer(generation)?,
            name: text(name)?,
            arguments: list(args)?,
        },
        &[Input::Int(10)] => Event::Refresh,
        &[Input::Int(11), duration, delay, name, shape] => Event::Animate(Curve::new(
            curve_kind(text(name)?, list(shape)?)?,
            number(duration).filter(|&duration| duration > 0.)?,
            number(delay)?,
        )),
        _ => return None,
    })
}

fn curve_kind(name: &str, shape: &[Input<'_>]) -> Option<CurveKind> {
    let &[a, b, c, d] = shape else {
        return shape.is_empty().then(|| Curve::named(name, 0., 0.).kind);
    };
    let (a, b, c, d) = (number(a)?, number(b)?, number(c)?, number(d)?);
    Some(match name {
        "spring" => CurveKind::Spring { mass: a, stiffness: b, damping: c, spring_duration: d },
        "bezier" => CurveKind::Bezier([a, b, c, d]),
        _ => return None,
    })
}

pub fn with_page_snapshot<T>(
    id: u64,
    work: impl FnOnce(loom_runtime::page::Snapshot<'_, 'static>) -> T,
) -> Option<T> {
    let handle = find::<PageHandle>(id)?;
    let guard = handle.try_lock().ok()?;
    let snapshot = guard.as_ref()?.page.snapshot().ok()?;
    Some(work(snapshot))
}

pub fn with_painted_page<T>(
    id: u64,
    work: impl FnOnce(loom_runtime::page::Snapshot<'_, 'static>) -> T,
) -> Option<T> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    let page = &mut guard.as_mut()?.page;
    page.ensure_field_labels().ok()?;
    Some(work(page.snapshot().ok()?))
}

pub(crate) fn scene_pointer(id: u64, phase: u32, x: f64, y: f64) -> LoomBridgeAnswer {
    bytes(|| {
        if phase >= 4 {
            let (name, label, fields) = with_page_snapshot(id, |s| {
                s.display.drawing()?.physics_pointer(phase, [x, y], |key| {
                    let index = s.session.instances().iter().position(|i| i.identity == key)?;
                    Some(s.layout.element_origin(s.layout.element(index)?))
                })
            })??;
            let mut out = frame::Writer(Vec::new());
            out.string(name)?;
            let named = matches!(name, "drag" | "drop");
            let n = match name { "tap" | "drag" => 2, "drop" => 4, _ => 0 };
            out.count(n + usize::from(named))?;
            if named {
                out.byte(5)?;
                out.string(&label)?;
            }
            for &field in &fields[..n] {
                out.byte(4)?;
                out.floats(&[field])?;
            }
            return Some(out.0);
        }
        let (name, point) = with_page_snapshot(id, |s| s.session.scene_pointer([x, y], phase))??;
        let mut out = frame::Writer(Vec::new());
        out.string(&name)?;
        out.floats(&point)?;
        Some(out.0)
    })
}

pub(crate) fn scene_call(id: u64, data: Option<&[u8]>) -> LoomBridgeAnswer {
    bytes(|| packet(data?, |request| {
        let [Input::Text(name), Input::List(args), Input::Bool(action)] = list(request)? else { return None };
        if matches!(*name, "p2d.keys" | "g3d.keys") {
            let handle = find::<PageHandle>(id)?;
            let mut guard = handle.try_lock().ok()?;
            let live = guard.as_mut()?;
            let keys = &mut live.scene_keys[usize::from(*name == "g3d.keys")];
            return keys.command(live.page.snapshot().ok()?, name, args);
        }
        if *action && name.starts_with("audio.") {
            let handle = find::<PageHandle>(id)?;
            let mut guard = handle.try_lock().ok()?;
            let live = guard.as_mut()?;
            return live.audio.command(&live.page.snapshot().ok()?, name, args);
        }
        with_page_snapshot(id, |snapshot| {
            if !*action && *name == "p2d.events" {
                let events = snapshot.display.drawing()?.physics_events(args);
                let mut writer = frame::Writer(Vec::new());
                writer.byte(6)?;
                writer.count(events.len())?;
                for (name, ids, value) in events {
                    writer.byte(6)?;
                    writer.count(1 + ids.len() + usize::from(value.is_some()))?;
                    writer.byte(5)?;
                    writer.string(name)?;
                    for id in ids {
                        writer.byte(5)?;
                        writer.string(&id)?;
                    }
                    if let Some(v) = value {
                        writer.byte(4)?;
                        writer.floats(&[v])?;
                    }
                }
                return Some(writer.0);
            }
            snapshot.session.scene_call(name, args, *action, |values, value| {
                let mut out = frame::Writer(Vec::new());
                out.value(values, value, 0)?;
                Some(out.0)
            }).ok().flatten()
        }).flatten()
    }))
}

pub fn page_wait(id: u64, host_time: f64) -> Option<f64> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    let live = guard.as_mut()?;
    let now = live.surface.now;
    if live.shown.0 != now {
        live.shown = (now, host_time);
    }
    let (moving, due) = live.page.motion_schedule();
    Some(if moving { 0. } else { (due - now + live.shown.1 - host_time).max(0.) })
}

pub(crate) fn vectors(id: u64) -> LoomBridgeAnswer {
    bytes(|| {
        with_page_snapshot(id, |snapshot| {
            let pictures = snapshot.session.document().vectors();
            let mut w = frame::Writer(b"LPV1".to_vec());
            w.count(pictures.len())?;
            for picture in pictures {
                let data = picture.encode();
                w.count(data.len())?;
                w.put(&data)?;
            }
            Some(w.0)
        })
        .flatten()
    })
}

pub(crate) fn observe(id: u64, request: Option<&[u8]>) -> LoomBridgeAnswer {
    bytes(|| {
        packet(request?, |input| {
            let request = list(input)?;
            let &[Input::Bool(metadata), slots] = request else {
                return queries::query(id, request);
            };
            let slots = list(slots)?;
            with_page_snapshot(id, |snapshot| {
                let session = snapshot.session;
                let values = session.values();
                let mut w = frame::Writer(b"LPO1".to_vec());
                w.put(&snapshot.revision.to_le_bytes())?;
                let meta = metadata.then_some(session.document().meta).flatten();
                w.value(values, meta.unwrap_or(loom_runtime::model::Value::Null), 0)?;
                w.count(slots.len())?;
                for &slot in slots {
                    w.value(values, *session.state().get(integer::<usize>(slot)?)?, 0)?;
                }
                Some(w.0)
            })?
        })
    })
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SpokenSurface {
    bounds: crate::scroll::ControlRect,
    shown: f64,
    slide: u32,
}

#[repr(C)]
pub struct SpokenItem {
    page: u64,
    identity: u64,
    instance: u32,
    focused: bool,
    linked: bool,
}

#[repr(C)]
#[derive(Default)]
pub struct SpokenRights {
    press: u8,
    adjust: u8,
    menu: bool,
    focus: bool,
    reveal: bool,
    selected: i8,
    changes: bool,
    value: f64,
}

#[repr(C)]
#[derive(Default)]
pub struct SpokenSegment {
    frame: crate::scroll::ControlRect,
    present: bool,
    selected: bool,
    press: bool,
    menu: bool,
}

pub(crate) fn spoken_segment(item: SpokenItem, index: usize, title: &str) -> Option<SpokenSegment> {
    use loom_runtime::access::{Allowed, Segments};
    with_page_snapshot(item.page, |s| {
        let node = s.session.instances().get(item.instance as usize)?;
        if node.identity.0 != item.identity || node.kind != loom_runtime::layout::tree::Kind::Segments as u8 {
            return None;
        }
        let tabs = Segments::for_item(s.session, s.layout, s.display.drawing(), item.instance, item.focused, item.linked).ok()?;
        let tab = tabs.items.get(index).filter(|t| t.title == title)?;
        let f = tab.frame.unwrap_or_default();
        Some(SpokenSegment {
            frame: crate::scroll::ControlRect { x: f.x, y: f.y, width: f.width, height: f.height },
            present: true, selected: tab.is_selected,
            press: tabs.allowed.has(Allowed::PRESS), menu: tabs.allowed.has(Allowed::MENU),
        })
    })?
}

pub(crate) fn spoken_rights(item: SpokenItem, direction: i32) -> Option<SpokenRights> {
    use loom_runtime::{access::Allowed, layout::tree::Kind, model::{Trust, Value}};
    with_page_snapshot(item.page, |s| {
        let current = s.session.instances().get(item.instance as usize)?;
        if current.identity.0 != item.identity { return None; }
        let allowed = Allowed::for_item(s.session, item.instance, item.focused, item.linked).ok()?;
        let properties = current.properties.slice(s.session.properties())?;
        let property = |key| properties.iter().rev().find(|p| p.key == key);
        let action = |key| property(key).is_some_and(|p| p.action.is_some());
        let kind = Kind::from_code(current.kind)?;
        let focus = allowed.has(Allowed::FOCUS);
        let press = if focus { 5 } else if allowed.has(Allowed::PRESS) {
            crate::access::press(false, false, false, s.session.trust() == Trust::App && action(223), item.linked, false, kind == Kind::Toggle)
        } else { 0 };
        let adjust = if !allowed.has(Allowed::ADJUST) { 0 } else if action(255) && direction.unsigned_abs() <= 1 { 1 } else if kind == Kind::StepSlider { 2 } else { 3 };
        let selected = match property(218).map(|p| p.value) {
            None | Some(Value::Null) => -1,
            Some(value) => i8::from(s.session.values().truth(value).ok()?),
        };
        use loom_runtime::{controls::{actions::Actions, widgets}, session::Input};
        let mut value = None;
        if adjust >= 2 && direction != 0 {
            let control = if adjust == 2 { widgets::Kind::StepSlider } else { widgets::Kind::Slider };
            value = match Actions::default().adjustment(s.session, item.instance, control, direction.signum()).ok()? {
                Some(Input::Int(i)) => Some(i as f64),
                Some(Input::Double(x)) => Some(x),
                _ => None,
            };
        }
        Some(SpokenRights { changes: value.is_some(), value: value.unwrap_or_default(), press, adjust, menu: allowed.has(Allowed::MENU), focus, reveal: allowed.has(Allowed::REVEAL), selected })
    })?
}

pub(crate) fn spoken_commands(item: SpokenItem) -> Option<Vec<u8>> {
    use loom_runtime::page::AccessAction;
    let handle = find::<PageHandle>(item.page)?;
    let mut guard = handle.try_lock().ok()?;
    let snapshot = guard.as_mut()?.page.snapshot().ok()?;
    let instances = snapshot.session.instances();
    let current = instances.get(item.instance as usize)?;
    if current.identity.0 != item.identity {
        return None;
    }
    let mut offered = Vec::new();
    loom_runtime::access::visit_actions(snapshot.session, snapshot.layout, item.instance, |action, swipe| {
        offered.push((action, swipe));
    }).ok()?;
    use loom_runtime::access::{ControlAction, control_actions};
    let controls = control_actions(snapshot.session, snapshot.layout, item.instance).ok()?;
    let charts = snapshot.layout.spoken_chart_commands(snapshot.session, item.instance).ok()?;
    let split = offered.iter().take_while(|(offer, _)| !matches!(offer.action, AccessAction::Named(_))).count();
    let mut out = frame::Writer(Vec::new());
    out.count(split.checked_add(controls.len())?.checked_add(charts.len())?)?;
    let mut named = Vec::new();
    for control in controls {
        let (code, name, index) = match control {
            ControlAction::Slider(up) => (if up { 5 } else { 6 }, String::from(if up { "Up" } else { "Down" }), 0),
            ControlAction::Segment { index, changed, title } => (if changed { 7 } else { 8 }, title, index),
        };
        named.push((code, name, index, String::new(), item.identity));
    }
    for (index, name) in charts.into_iter().enumerate() {
        named.push((9, name, index.try_into().ok()?, String::new(), item.identity));
    }
    let mut commands = Vec::new();
    for (offer, swipe) in offered {
        let (code, index, key, identity) = match offer.action {
            AccessAction::MoveBack => (1, 0, String::new(), item.identity),
            AccessAction::MoveForward => (2, 0, String::new(), item.identity),
            AccessAction::Swipe(_) => {
                let (row, key) = swipe?;
                let target = instances.get(row as usize)?;
                (3, target.node.0, key, target.identity.0)
            }
            AccessAction::Named(index) => (4, index, String::new(), item.identity),
            _ => return None,
        };
        commands.push((code, offer.name, index, key, identity));
    }
    commands.splice(split..split, named);
    for (code, name, index, key, identity) in commands {
        out.byte(code)?;
        out.string(&name)?;
        out.u32(index)?;
        out.string(&key)?;
        out.put(&identity.to_le_bytes())?;
    }
    Some(out.0)
}

pub(crate) fn spoken_chart(item: SpokenItem, index: u32) -> Option<Vec<u8>> {
    use loom_runtime::access::SpokenChartChange;
    let handle = find::<PageHandle>(item.page)?;
    let mut guard = handle.try_lock().ok()?;
    let page = &mut guard.as_mut()?.page;
    let current = page.snapshot().ok()?.session.instances().get(item.instance as usize)?;
    if current.identity.0 != item.identity { return None; }
    let mut out = frame::Writer(Vec::new());
    match page.spoken_chart_step(item.instance, index as usize).ok()?? {
        SpokenChartChange::Range([lower, upper]) => {
            out.byte(0)?;
            out.put(&lower.to_le_bytes())?;
            out.put(&upper.to_le_bytes())?;
        }
        SpokenChartChange::Series(ids) => {
            out.byte(1)?;
            for id in ids { out.string(&id)?; }
        }
    }
    Some(out.0)
}

pub(crate) fn spoken_bounds(item: SpokenItem, surface: SpokenSurface, clipped: bool) -> Option<crate::scroll::ControlRect> {
    let handle = find::<PageHandle>(item.page)?;
    let mut guard = handle.try_lock().ok()?;
    let live = guard.as_mut()?;
    let rect = live.page.spoken_frame(
        item.instance, loom_runtime::identity::InstanceId(item.identity),
        (surface.slide, surface.shown), surface.bounds.into(), clipped,
    ).ok()??;
    Some(crate::scroll::ControlRect { x: rect.x, y: rect.y, width: rect.width, height: rect.height })
}

pub(crate) fn spoken_tree(id:u64,sensitive:bool,surface:SpokenSurface,x:f64,y:f64)->LoomBridgeAnswer {
    bytes(||{
        let handle=find::<PageHandle>(id)?;
        let mut guard=handle.try_lock().ok()?;
        let live=guard.as_mut()?;
        live.page.snapshot().ok()?;
        let nodes=live.page.spoken_nodes(&Spoken(sensitive, None)).ok()?;
        let mut hit = u32::MAX;
        let mut local = None;
        if x.is_finite() && y.is_finite() {
            let mut inside = Vec::with_capacity(nodes.len());
            for (i, node) in nodes.iter().enumerate() {
                let identity = live.page.snapshot().ok()?.session.instances().get(node.instance as usize)?.identity;
                let offered = node.parent.is_none_or(|parent| inside.get(parent as usize) == Some(&true));
                let found = offered && live.page.spoken_frame(
                    node.instance, identity, (surface.slide, surface.shown), surface.bounds.into(), true,
                ).ok()?.is_some_and(|r| x >= r.x && y >= r.y && x < r.x + r.width && y < r.y + r.height);
                if found {
                    local = live.page.spoken_frame(node.instance, identity, (surface.slide, surface.shown), surface.bounds.into(), false)
                        .ok()?.map(|f| (x - f.x, y - f.y));
                }
                inside.push(found);
                if found { hit = i.try_into().ok()?; }
            }
        }
        let snapshot=live.page.snapshot().ok()?;
        let instances=snapshot.session.instances();
        let mut out=frame::Writer(Vec::new());
        out.count(nodes.len())?;
        out.u32(hit)?;
        for (row, node) in nodes.iter().enumerate() {
            use loom_runtime::access::Role;
            let index=node.instance as usize;
            let instance=instances.get(index)?;
            out.u32(instance.node.0)?;
            out.u32(crate::mac_display::name(instances,index))?;
            out.put(&instance.identity.0.to_le_bytes())?;
            out.u32(node.instance)?;
            out.u32(node.parent.unwrap_or(u32::MAX))?;
            let role=if node.role==Role::Toggle {Role::CheckBox} else {node.role};
            out.byte(role as u8)?;
            out.byte(u8::from(node.enabled))?;
            out.byte(u8::from(node.focused))?;
            out.byte(u8::from(node.link.is_some()))?;
            out.string(&node.help)?;
            if let Some(on)=node.on {
                let mut label=node.label.clone();
                if let Some(value)=node.value.as_ref().filter(|v| !v.is_empty()) {
                    if !label.is_empty(){label.push_str(", ");}
                    label.push_str(value);
                }
                out.string(&label)?;
                out.byte(if on {4}else{3})?;
            }else{
                out.string(&node.label)?;
                if let Some(value)=&node.value{
                    out.byte(1)?;
                    out.string(value)?;
                }else if let Some(number)=node.number{
                    out.byte(2)?;
                    out.floats(&[number])?;
                }else if role==Role::StaticText {
                    out.byte(1)?;
                    out.string(&node.label)?;
                }else{
                    out.byte(0)?;
                }
            }
            if instance.kind == loom_runtime::layout::tree::Kind::Segments as u8 {
                let tabs = loom_runtime::access::segments(snapshot.session, snapshot.layout, snapshot.display.drawing(), node).ok()?;
                out.count(tabs.items.len())?;
                let picked = local.filter(|_| hit as usize == row).and_then(|(x, y)| tabs.items.iter().position(|tab| {
                    tab.frame.is_some_and(|r| x >= r.x && y >= r.y && x < r.x + r.width && y < r.y + r.height)
                }));
                for (i, tab) in tabs.items.iter().enumerate() {
                    out.string(&tab.title)?;
                    out.byte(u8::from(picked == Some(i)))?;
                }
            } else if instance.kind == loom_runtime::layout::tree::Kind::Text as u8 && node.link.is_none()
                && matches!(role, Role::Group | Role::StaticText)
            {
                let links = loom_runtime::access::text_links(snapshot.session, snapshot.layout, node).ok()?;
                out.count(links.len())?;
                for link in links {
                    out.string(&link.text)?;
                    out.string(&link.target)?;
                    out.count(link.range.start)?;
                    out.count(link.range.len())?;
                }
            } else {
                out.count(0)?;
            }
        }
        Some(out.0)
    })
}

pub(crate) fn accessibility(id: u64) -> LoomBridgeAnswer {
    bytes(|| {
        let handle = find::<PageHandle>(id)?;
        let mut guard = handle.try_lock().ok()?;
        let live = guard.as_mut()?;
        live.page.ensure_display().ok()?;
        frame::accessibility(live.page.snapshot().ok()?)
    })
}

struct Spoken<'a>(bool, Option<&'a host::Asker>);

impl AccessHost for Spoken<'_> {
    fn hosted_links(&self, session: &Session<'_>, instance: u32, inner: loom_runtime::model::Frame) -> Vec<(String, String, loom_runtime::model::Frame)> {
        let Some(asker) = self.1 else { return Vec::new() };
        let mut request = Vec::new();
        for number in [inner.x, inner.y, inner.width, inner.height] {
            request.extend_from_slice(&number.to_le_bytes());
        }
        if host::append_text_measure(session, instance, &mut request).is_none() {
            return Vec::new();
        }
        asker.ask_with(host::HOSTED_LINKS, &mut request, |reply| packet(reply, |value| {
            list(value)?.iter().map(|&item| {
                let &[label, target, x, y, width, height] = list(item)? else { return None };
                let (x, y, width, height) = (number(x)?, number(y)?, number(width)?, number(height)?);
                if ![x, y, width, height].into_iter().all(f64::is_finite) || width < 0. || height < 0. { return None; }
                Some((text(label)?.to_owned(), text(target)?.to_owned(), loom_runtime::model::Frame { x, y, width, height }))
            }).collect()
        })).unwrap_or_default()
    }

    fn marks_media(&self) -> bool {
        true
    }

    fn reads_sensitive(&self) -> bool {
        self.0
    }
}

pub(crate) fn told(id: u64, reads_sensitive: bool, area: loom_runtime::model::Frame) -> LoomBridgeAnswer {
    bytes(|| {
        let handle = find::<PageHandle>(id)?;
        let mut guard = handle.try_lock().ok()?;
        let live = guard.as_mut()?;
        let page = &mut live.page;
        page.ensure_display().ok()?;
        let host = Spoken(reads_sensitive, live.metrics.hosted.as_ref().map(|host| &host.asker));
        let rows = page.told(&host, area).ok()??;
        frame::told(&rows, page.snapshot().ok()?.session.instances())
    })
}

pub(crate) fn follow_told(id: u64, identity: u64, part: Option<u32>, name: Option<u32>) -> Option<bool> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    let live = guard.as_mut()?;
    live.page.follow_told(identity, part, name, &mut live.metrics).ok()
}

pub(crate) fn told_place(id: u64, identity: u64) -> Option<u64> {
    with_page_snapshot(id, |s| {
        let instances = s.session.instances();
        let index = instances.iter().position(|instance| instance.identity.0 == identity)?;
        Some(u64::from(instances[index].node.0) << 32 | u64::from(crate::mac_display::name(instances, index)))
    })?
}

pub(crate) fn speech(id: u64, frame: u32, time: f64, is_covered: bool) -> LoomBridgeAnswer {
    bytes(|| {
        let handle = find::<PageHandle>(id)?;
        let mut guard = handle.try_lock().ok()?;
        frame::speech(&guard.as_mut()?.page.speech(frame, time, is_covered).ok()?)
    })
}

pub(crate) fn announce(id: u64, text: &str) -> Option<()> {
    let handle = find::<PageHandle>(id)?;
    let mut guard = handle.try_lock().ok()?;
    guard.as_mut()?.page.announce(text);
    Some(())
}

pub(crate) fn frame(id: u64) -> LoomBridgeAnswer {
    bytes(|| {
        let page = find::<PageHandle>(id)?;
        let mut guard = page.try_lock().ok()?;
        let live = guard.as_mut()?;
        live.page.ensure_display().ok()?;
        frame::encode(live.page.snapshot().ok()?)
    })
}

pub(crate) fn refresh_environment(id: u64, config: Option<&[u8]>) -> LoomBridgeAnswer {
    bytes(|| {
        let (surface, mut metrics, library, env) = packet(config?, |root| {
            let [settings, metrics, replies @ ..] = list(root)? else {
                return None;
            };
            let (library, env) = environment(replies, false)?;
            Some((
                surface(*settings)?,
                Measurements::new(*metrics)?,
                library,
                env,
            ))
        })?;
        let handle = find::<PageHandle>(id)?;
        let mut guard = handle.try_lock().ok()?;
        let live = guard.as_mut()?;
        let result = live.page.refresh_environment(env, surface, &mut metrics);
        if result.is_err() || metrics.missing {
            *guard = None;
            return None;
        }
        live.surface = surface;
        live.metrics = metrics;
        live.library = library;
        live.page.ensure_display().ok()?;
        let snap = live.page.snapshot().ok()?;
        selection::check(&mut live.selection, &snap, &live.metrics);
        frame::encode(snap)
    })
}

#[derive(Clone, Copy)]
pub(crate) enum Output {
    Display,
    Host,
    Advance,
}

pub(crate) fn step(id: u64, commands: Option<&[u8]>, output: Output) -> LoomBridgeAnswer {
    if let Some(data) = commands.and_then(|v| v.strip_prefix(b"LPS1"))
        && matches!(output, Output::Advance)
    {
        return state::request(id, data);
    }
    let result = (|| {
        let data = commands?;
        let handle = find::<PageHandle>(id)?;
        let mut guard = handle.try_lock().ok()?;
        let live = guard.as_mut()?;
        let result = if data.is_empty() && matches!(output, Output::Host) {
            frame::host(live.page.snapshot().ok()?).map(Some)
        } else if let Some(time) = data.strip_prefix(b"LPI0") {
            let now = f64::from_le_bytes(time.try_into().ok()?);
            let surface = Surface {
                now,
                ..live.surface
            };
            let needs_clock = live
                .page
                .snapshot()
                .ok()?
                .session
                .next_deadline()
                .is_some_and(|due| due <= now);
            let clock = [Event::Clock(now)];
            perform(
                live,
                surface,
                if needs_clock { &clock } else { &[] },
                &[],
                output,
            )
        } else {
            let result = packet(data, |root| {
                let [settings, metrics, events, scrolls, extra @ ..] = list(root)? else {
                    return None;
                };
                let replies = library::Replies::read(extra)?;
                let edges = insets(*settings)?;
                let rows = host_rows(*settings)?;
                let surface = surface(*settings)?;
                let metrics = Measurements::new(*metrics)?;
                let inputs = list(*events)?;
                let mut batches = Vec::new();
                for &value in inputs {
                    if let &[Input::Int(7), _, _, _, ops] = list(value)? {
                        batches.push(
                            list(ops)?
                                .iter()
                                .copied()
                                .map(list_operation)
                                .collect::<Option<Vec<_>>>()?,
                        );
                    }
                }
                let mut batches = batches.iter().map(Vec::as_slice);
                let mut events = inputs
                    .iter()
                    .copied()
                    .map(|value| event(value, &mut batches))
                    .collect::<Option<Vec<_>>>()?;
                let scrolls = list(*scrolls)?
                    .iter()
                    .map(|&entry| {
                        let &[instance, distance] = list(entry)? else {
                            return None;
                        };
                        Some(Scroll {
                            instance: integer(instance)?,
                            distance: number(distance)?,
                        })
                    })
                    .collect::<Option<Vec<_>>>()?;
                let reset = surface.resources != live.surface.resources;
                let total = live.metrics.size_with(&metrics, reset)?;
                if live.library.replace(replies)? {
                    events.push(Event::Refresh);
                }
                live.page.set_host_insets(edges).ok()?;
                live.page.set_host_rows(rows);
                live.page.set_looks_ahead(looks_ahead(*settings));
                live.metrics.install(metrics, reset, total);
                Some(perform(live, surface, &events, &scrolls, output))
            })?;
            result
        };
        if result.is_none() {
            *guard = None;
        }
        result
    })();
    match result {
        Some(None) => LoomBridgeAnswer {
            id: 0,
            length: 0,
            state: super::DONE,
        },
        other => bytes(|| other.flatten()),
    }
}

fn perform(
    live: &mut LivePage,
    surface: Surface,
    events: &[Event<'_>],
    scrolls: &[Scroll],
    output: Output,
) -> Option<Option<Vec<u8>>> {
    let before = live.page.snapshot().ok()?.revision;
    let asker = live.metrics.hosted.as_mut().map(|hosted| {
        if hosted.resources != surface.resources {
            hosted.resources = surface.resources;
            hosted.bytes = 0;
            hosted.texts.clear();
            hosted.pictures.clear();
            hosted.controls.clear();
            hosted.last_broke = None;
            hosted.learned_widths.clear();
            hosted.deferred.clear();
        }
        hosted.asker
    });
    live.page.set_scene_only(!matches!(output, Output::Display));
    live.page.set_exits(match output {
        Output::Display => Exits::Drawn,
        Output::Advance => Exits::Hosted,
        Output::Host => Exits::Skipped,
    });
    if let Some(point) = live.page.typing().and_then(|typing| typing.drag.take_scroll(surface.now)) {
        interaction::select_to(live, point, surface);
    }
    let snap = live
        .page
        .step(events, scrolls, surface, &mut live.metrics)
        .map_err(|error| {
            if let Some(asker) = asker {
                asker.refuse(format!("{error:?}"));
            }
        })
        .ok()?;
    if live.metrics.missing {
        if let Some(asker) = asker {
            asker.refuse("a text or a picture was not measured".into());
        }
        return None;
    }
    live.surface = surface;
    if before == snap.revision && snap.session.effects().is_empty() {
        return Some(None);
    }
    selection::check(&mut live.selection, &snap, &live.metrics);
    match output {
        Output::Advance => Some(None),
        Output::Host => frame::host(snap).map(Some),
        Output::Display => {
            live.page.ensure_display().ok()?;
            frame::encode(live.page.snapshot().ok()?).map(Some)
        }
    }
}

pub(crate) fn fill(arguments: u64, input: &[u8]) -> LoomBridgeAnswer {
    bytes(|| {
        let count = usize::try_from(arguments).ok()?;
        if count > loom_runtime::values::COLLECTION_LIMIT || input.len() > loom_runtime::values::STATE_BYTES { return None; }
        let mut strings = input.split(|byte| *byte == u8::MAX);
        let format = str::from_utf8(strings.next()?).ok()?;
        let values = strings.take(count + 1)
            .map(|value| str::from_utf8(value).map(str::to_owned))
            .collect::<Result<Vec<_>, _>>().ok()?;
        if values.len() != count { return None; }
        loom_runtime::format::fill(format, &values).map(String::into_bytes)
    })
}

#[test]
fn page_fill_keeps_empty_fields_and_embedded_nuls() {
    let answer = fill(2, b"%2$@/{0}\xff\xffa\0b");
    assert_eq!(find::<Vec<u8>>(answer.id).unwrap().as_slice(), b"a\0b/");
    assert!(crate::free(answer.id));
    assert_eq!(fill(1, b"%d"), crate::REFUSED_ANSWER);
    assert_eq!(fill(1, b"%d\xff\x80"), crate::REFUSED_ANSWER);
    assert_eq!(fill(0, &vec![b'x'; loom_runtime::values::STRING_BYTES + 1]), crate::REFUSED_ANSWER);
}

pub(crate) fn compile_plan(name_length: u64, input: &[u8]) -> LoomBridgeAnswer {
    use loom_compiler::{Options, libraries::Libraries};
    bytes(|| {
        let (name, source) = str::from_utf8(input).ok()?.split_at_checked(name_length.try_into().ok()?)?;
        let options = Options {
            trust: loom_compiler::Trust::App,
            prelude: None,
            libraries: &Libraries::standard(),
            resolver: None,
            source_id: Some(name),
            lints: false,
            pixels: false,
        };
        let (plan, _) = loom_compiler::compile_with_source_map(source, &options, None, false)
            .inspect_err(|error| eprintln!("{name}: {error}"))
            .ok()?;
        plan.document.encoded().ok()
    })
}

#[test]
fn compile_plan_returns_a_page_document() {
    let answer = compile_plan(4, b"teststate plan = nil\non change() { plan = true }\nSpacer()");
    let bytes = find::<Vec<u8>>(answer.id).unwrap();
    assert!(crate::free(answer.id));
    let opened = open(Some(&bytes), 2, Some(&motion_tests::packet(None, None)));
    assert_eq!(opened.state, crate::DONE);
    assert!(crate::free(opened.id));
    assert_eq!(compile_plan(5, b"test"), crate::REFUSED_ANSWER);
    assert_eq!(compile_plan(4, b"teststate ="), crate::REFUSED_ANSWER);
}

#[cfg(test)]
pub(crate) mod motion_tests {
    use super::*;

    pub(crate) fn test_document(source: &str) -> Vec<u8> {
        use loom_compiler::{Options, libraries::Libraries};
        loom_compiler::compile(
            source,
            &Options {
                trust: loom_compiler::Trust::App,
                prelude: None,
                libraries: &Libraries::standard(),
                resolver: None,
                source_id: None,
                lints: false,
                pixels: false,
            },
        ).unwrap().document.encoded().unwrap()
    }

    pub(crate) fn test_page(source: &str) -> u64 {
        let bytes = test_document(source);
        let answer = super::open(Some(&bytes), 2, Some(&packet(None, None)));
        assert_eq!(answer.state, crate::DONE);
        answer.id
    }

    pub(crate) fn show_with_image(id: u64, name: &str, size: Size) {
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        live.metrics.images.insert(name.to_owned(), size);
        perform(live, live.surface, &[Event::Set(SlotId(0), Input::Bool(true))], &[], Output::Advance).unwrap();
    }

    pub(crate) fn packet(shown: Option<bool>, scroll: Option<u32>) -> Vec<u8> {
        viewport_packet(420, 1360, shown, scroll)
    }

    fn viewport_packet(width: i64, height: i64, shown: Option<bool>, scroll: Option<u32>) -> Vec<u8> {
        let mut bytes = b"LPI1".to_vec();
        let list = |out: &mut Vec<u8>, count: u32| {
            out.push(6);
            out.extend(count.to_le_bytes());
        };
        let int = |out: &mut Vec<u8>, value: i64| {
            out.push(3);
            out.extend(value.to_le_bytes());
        };
        list(&mut bytes, 4);
        list(&mut bytes, 8);
        for n in [width, height, 0, 1, 2, 0, 1, 1] {
            int(&mut bytes, n);
        }
        list(&mut bytes, 0);
        list(&mut bytes, u32::from(shown.is_some()));
        if let Some(value) = shown {
            list(&mut bytes, 3);
            int(&mut bytes, 0);
            int(&mut bytes, 0);
            bytes.push(if value { 2 } else { 1 });
        }
        list(&mut bytes, u32::from(scroll.is_some()));
        if let Some(instance) = scroll {
            list(&mut bytes, 2);
            int(&mut bytes, i64::from(instance));
            int(&mut bytes, 23);
        }
        bytes
    }

    fn check(id: u64, count: usize) -> Vec<u8> {
        use loom_runtime::layout::tree::Kind;
        let expected = with_page_snapshot(id, |s| {
            let wake = s.display.drawing().and_then(|scene| scene.wake);
            let due = wake.map_or(f64::INFINITY, |wake| s.seconds + wake);
            let mut bytes = vec![u8::from(s.moves_on && wake.is_none())];
            bytes.extend(s.session.next_deadline().unwrap_or(f64::INFINITY).min(due).to_le_bytes());
            for (at, instance) in s.session.instances().iter().enumerate() {
                if instance.kind == Kind::Scroll as u8 || instance.kind == Kind::HScroll as u8 {
                    let e = s.layout.element(at).unwrap();
                    let offset = s.layout.layout.offset(e);
                    let content = s.layout.layout.tree.content(e);
                    let frame = s.layout.layout.tree.n(e).frame;
                    bytes.extend((at as u32).to_le_bytes());
                    bytes.extend(instance.node.0.to_le_bytes());
                    bytes.extend(offset.x.to_le_bytes());
                    bytes.extend(offset.y.to_le_bytes());
                    bytes.extend(content.width.to_le_bytes());
                    bytes.extend(content.height.to_le_bytes());
                    bytes.extend(frame.width.to_le_bytes());
                    bytes.extend(frame.height.to_le_bytes());
                }
            }
            bytes
        }).unwrap();
        assert_eq!(expected.len(), 9 + 56 * count);
        for _ in 0..2 {
            let answer = motion(id);
            let bytes = crate::find::<Vec<u8>>(answer.id).unwrap();
            assert_eq!(*bytes, expected);
            assert!(crate::free(answer.id));
        }
        expected
    }

    pub(crate) fn page(hex: &str) -> u64 {
        let doc: Vec<_> = (0..hex.len()).step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let answer = open(Some(&doc), 2, Some(&packet(None, None)));
        assert_eq!(answer.state, crate::DONE);
        answer.id
    }

    pub(crate) fn hosted(id: u64) -> u64 {
        let handle = find::<PageHandle>(id).unwrap();
        handle.lock().unwrap().as_mut().unwrap().page.set_native_loops();
        id
    }

    #[test]
    fn a_hosted_field_can_take_focus_before_the_panel_gets_its_size() {
        use loom_runtime::display::Step;
        let id = hosted(test_page(r#"state name = ""
            VStack {
                TextField("First", text: $name).id("first").frame(height: 30)
                VStack { TextField("Hidden", text: $name) }.hidden(true)
            }"#));
        let fields = |width, height| {
            let packet = viewport_packet(width, height, None, None);
            assert_eq!(step(id, Some(&packet), Output::Host).state, crate::DONE);
            crate::with_page_snapshot(id, |s| {
                s.display.drawing().unwrap().commands.iter().filter_map(|cmd| {
                    matches!(cmd.step, Step::Control { kind: loom_runtime::layout::tree::Kind::TextField, .. }).then_some(cmd.instance)
                }).collect::<Vec<_>>()
            }).unwrap()
        };
        let first = fields(0, 0);
        assert_eq!(first.len(), 1);
        assert_eq!(fields(300, 200), first);
        assert!(crate::free(id));
    }

    #[test]
    fn motion_reports_busy_content_except_below_hidden_ancestors() {
        let id = test_page("state hide = false\nVStack { Rect().busy(true) }.hidden(hide)");
        for hide in [false, true, false] {
            assert_eq!(step(id, Some(&packet(Some(hide), None)), Output::Advance).state, crate::DONE);
            let answer = motion(id);
            let bytes = crate::find::<Vec<u8>>(answer.id).unwrap();
            assert_eq!(bytes[0] & 2 != 0, !hide);
            assert!(crate::free(answer.id));
        }
        assert!(crate::free(id));
    }

    fn frames(source: &str, changes: &[(usize, &[Input<'_>])]) -> Vec<String> {
        let id = test_page(source);
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        let frames = (0..16)
            .map(|frame| {
                let given = changes.iter().filter(|change| change.0 == frame).flat_map(|change| change.1);
                let events: Vec<_> = given.map(|&value| event(value, &mut std::iter::empty()).unwrap()).collect();
                let surface = Surface { now: frame as f64 * 0.05, ..live.surface };
                perform(live, surface, &events, &[], Output::Advance).unwrap();
                let scene = live.page.snapshot().unwrap().display.drawing().unwrap();
                format!("{:?} {:?}", scene.commands, scene.exits.samples.len())
            })
            .collect();
        drop(guard);
        assert!(crate::free(id));
        frames
    }

    #[test]
    fn a_change_from_the_host_takes_the_time_and_the_curve_sent_with_it() {
        let source = "state on = false
            on turn() { withAnimation(0.4) { on = !on } }
            ZStack { Rect().fill(\"#ff0000\").frame(width: 40, height: 40).offset(x: on ? 90 : 0).opacity(on ? 1 : 0.2)
            if on { Rect().fill(\"#ff0000\").frame(width: 20, height: 20).transition(\"|fade\") } }";
        let change = |on| Input::List(if on { &[Input::Int(0), Input::Int(0), Input::Bool(true)] } else { &[Input::Int(0), Input::Int(0), Input::Bool(false)] });
        let turn = [Input::Int(1), Input::Text("turn"), Input::List(&[])];
        let turn = [Input::List(&turn)];
        let timed = [Input::Int(11), Input::Double(0.4), Input::Double(0.), Input::Text("easeOut"), Input::List(&[])];
        let (shown, hidden) = ([Input::List(&timed), change(true)], [Input::List(&timed), change(false)]);
        let moved = frames(source, &[(1, &shown), (4, &hidden)]);
        assert!(moved == frames(source, &[(1, &turn), (4, &turn)]));
        let plain = frames(source, &[(1, &[change(true)])]);
        let shape = [Input::Double(1.), Input::Double(150.), Input::Double(12.), Input::Double(0.6)];
        let sprung = [Input::Int(11), Input::Double(0.6), Input::Double(0.), Input::Text("spring"), Input::List(&shape)];
        let sprung = frames(source, &[(1, &[Input::List(&sprung), change(true)])]);
        assert!(plain[10] == plain[15] && sprung[15] == plain[15] && moved[3] != moved[2]);
        assert!(sprung[3] != plain[3] && sprung[3] != moved[3] && moved[3] != plain[3]);
        let unknown = [Input::Int(11), Input::Double(0.4), Input::Double(0.), Input::Text("wave"), Input::List(&shape)];
        assert!(event(Input::List(&unknown), &mut std::iter::empty()).is_none());
    }

    #[test]
    fn spoken_bounds_clip_to_the_view_and_reject_discarded_rows() {
        use crate::scroll::ControlRect;
        let id = test_page("Rect().frame(width: 80, height: 80)");
        let handle = find::<PageHandle>(id).unwrap();
        let identity = handle.try_lock().unwrap().as_ref().unwrap().page
            .snapshot().unwrap().session.instances()[0].identity.0;
        let item = |identity| SpokenItem { page: id, identity, instance: 0, focused: false, linked: false };
        assert!(spoken_rights(item(u64::MAX), 0).is_none());
        let rights = spoken_rights(item(identity), 0).unwrap();
        assert_eq!((rights.press, rights.adjust, rights.menu, rights.selected), (0, 0, false, -1));
        let mut surface = SpokenSurface {
            bounds: ControlRect { width: 400., height: 400., ..Default::default() },
            slide: u32::MAX, shown: 0.,
        };
        let full = spoken_bounds(item(identity), surface, false).unwrap();
        assert!(full.width > 0. && full.height > 0.);
        surface.bounds = ControlRect { width: full.width / 2., ..full };
        assert_eq!(spoken_bounds(item(identity), surface, true).unwrap().width, full.width / 2.);
        assert!(spoken_bounds(item(u64::MAX), surface, true).is_none());
        assert!(spoken_commands(item(u64::MAX)).is_none());
        assert_eq!(spoken_commands(item(identity)).unwrap(), 0u32.to_le_bytes());
        assert!(crate::free(id));
    }

    #[test]
    fn the_host_sees_queued_scrolls_until_the_page_consumes_them() {
        let id = page("4c4f4f4d040002000573686f776e00010101000101010000051100020a0003500b0003904e000c00010b0003e802010013000001010f0001260100010200000001030400000700");
        let request = crate::scroll::request("missing", 2, "", 20., false).unwrap();
        assert_eq!(request_scroll(id, request.clone(), None, false), None);
        assert!(request_scroll(id, request.clone(), None, true).unwrap().taken);
        let queued = motion(id);
        assert_eq!(crate::find::<Vec<u8>>(queued.id).unwrap()[0] & 4, 4);
        assert!(crate::free(queued.id));
        assert_eq!(step(id, Some(&packet(Some(true), None)), Output::Advance).state, crate::DONE);
        check(id, 1);
        assert!(crate::free(id));
        assert_eq!(request_scroll(id, request, None, true), None);
    }

    #[test]
    fn motion_finds_the_first_scroll_after_an_empty_frame() {
        let id = page("4c4f4f4d040002000573686f776e00010101000101010000051100020a0003500b0003904e000c00010b0003e802010013000001010f0001260100010200000001030400000700");
        let empty = check(id, 0);
        assert_eq!(wheel_hit(id, 1., 1., false, false, Slide::default()), Some(-1));
        for shown in [true, false, true] {
            let result = step(id, Some(&packet(Some(shown), None)), Output::Advance);
            assert_eq!(result.state, crate::DONE);
            let bytes = check(id, usize::from(shown));
            assert_eq!(scroll_instance(id, None).is_some(), shown);
            assert_eq!(scroll_instance(id, Some("missing")), None);
            assert_eq!(wheel_hit(id, 210., 680., false, true, Slide::default()).unwrap() >= 0, shown);
            assert_eq!(wheel_hit(id, 210., 680., true, false, Slide::default()), Some(-1));
            assert_eq!(wheel_blocked(id, 210., 680., false, Slide::default()), Some(false));
            assert_eq!(wheel_hit(id, 1., 1., false, true, Slide::default()), Some(-1));
            assert_eq!(wheel_hit(id, f64::NAN, f64::NAN, false, false, Slide::default()).unwrap() >= 0, shown);
            if !shown {
                assert_eq!(bytes, empty);
            }
        }
        assert!(crate::free(id));
    }

    #[test]
    fn motion_tracks_duplicate_scroll_nodes_across_offsets_and_branch_changes() {
        let id = page("4c4f4f4d040002000573686f776e000101010002010100010201000a1100020a0003a01f0b000328001e00010b000350010013000001010f000126010001021100020a0003500b0003904e000c00010b0003e80201041000022700060303000302030428010101051100020a0003a01f0b000328001e00010b0003500107000000030306080900000700");
        let before = check(id, 4);
        let first = u32::from_le_bytes(before[9..13].try_into().unwrap());
        let advance = |shown, at| {
            assert_eq!(step(id, Some(&packet(shown, at)), Output::Advance).state, crate::DONE);
        };
        advance(None, Some(first));
        assert_ne!(check(id, 4), before);
        advance(Some(true), None);
        let inserted = check(id, 5);
        let horizontal = u32::from_le_bytes(inserted[9..13].try_into().unwrap());
        advance(None, Some(horizontal));
        assert_ne!(check(id, 5), inserted);
        advance(Some(false), None);
        check(id, 4);
        with_page_snapshot(id, |_| assert_eq!(motion(id).state, crate::REFUSED)).unwrap();
        assert!(crate::free(id));
        assert_eq!(motion(id).state, crate::REFUSED);
    }
}

#[cfg(test)]
mod measurement_tests {
    use super::*;

    #[test]
    fn a_surface_reads_each_setting_of_the_system_from_its_own_flag() {
        let read = |flags| {
            let [one, zero] = [Input::Double(1.), Input::Double(0.)];
            let fields = [one, one, zero, one, one, Input::Int(flags), Input::Null, Input::Int(0)];
            surface(Input::List(&fields))
                .map(|s| [s.dark, s.right_to_left, s.reduces_motion, s.accessibility, s.reduces_transparency, s.inactive, s.fields.hosts_text_fields])
        };
        for (at, flag) in [1, 2, 4, 8, 32, 64, 128].into_iter().enumerate() {
            assert_eq!(read(flag), Some(std::array::from_fn(|i| i == at)));
        }
        assert_eq!((read(0), read(16)), (Some([false; 7]), Some([false; 7])));
        assert_eq!((read(255), read(256)), (Some([true; 7]), None));
    }

    fn ask(metrics: &mut Measurements) -> TextAnswer {
        metrics.text(
            TextItem {
                instance: 0,
                text: "abc",
                line_limit: 1,
            },
            120.,
        )
    }

    #[test]
    fn text_request_keeps_its_font_after_the_instance_is_replaced() {
        let hex = include_str!("../../runtime/tests/fixtures/looks.txt").lines().next().unwrap();
        let bytes: Vec<_> = (0..hex.len()).step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i+2], 16).unwrap()).collect();
        let surface = surface(Input::List(&[64,32,0,1,1,0,0,0].map(Input::Int))).unwrap();
        let page = Page::open_bytes(&bytes, Trust::App, &[], &[], surface, &mut Measurements::default()).unwrap();
        let snapshot = page.snapshot().unwrap();
        let props = [EvaluatedProperty { key: 24, value: loom_runtime::model::Value::Int(14), action: None, binding: None }];
        let mut metrics = Measurements { requests: Some(measurements::Requests::default()), ..Default::default() };
        metrics.styled_text(TextItem { text: "row title", line_limit: 1, instance: u32::MAX },
            120., snapshot.session.values(), &props);
        let bytes = metrics.requests.unwrap().encode(snapshot).unwrap();
        let mut expected = 1u32.to_le_bytes().to_vec();
        expected.extend(24u16.to_le_bytes());
        expected.push(3);
        expected.extend(14i64.to_le_bytes());
        assert!(bytes.ends_with(&expected));
    }

    #[test]
    fn retained_measurements_survive_empty_batches_until_resources_change() {
        let entry = [
            Input::Int(0),
            Input::Int(0),
            Input::Text("abc"),
            Input::Int(1),
            Input::Int(120),
            Input::Int(7),
            Input::Int(12),
            Input::Bool(true),
        ];
        let values = [Input::List(&entry)];
        let mut metrics = Measurements::new(Input::List(&values)).unwrap();
        let empty = Measurements::default();
        let size = metrics.size_with(&empty, false).unwrap();
        metrics.install(empty, false, size);
        assert_eq!(ask(&mut metrics).size.width, 7.);
        let refreshed = Measurements::new(Input::List(&values)).unwrap();
        let duplicate = metrics.size_with(&refreshed, false).unwrap();
        assert_eq!(size, duplicate);
        metrics.install(refreshed, false, duplicate);
        metrics.install(Measurements::default(), true, 0);
        assert!(!ask(&mut metrics).reusable);
        assert!(metrics.missing);
    }

    #[test]
    fn host_rows_and_insets_decode_together_from_settings() {
        use Input::{Int, List, Null};
        let indices = [Int(1980), Int(1940), Int(1981)];
        let bound = [Int(1), List(&indices)];
        let full = [Int(2), Int(100), Int(110)];
        let all = [List(&bound), List(&full)];
        let mut settings = [Null; 11];
        settings[10] = List(&all);
        for edges in [None, Some([40., 20.])] {
            if let Some([top, bottom]) = edges {
                settings[8] = Input::Double(top);
                settings[9] = Input::Double(bottom);
            }
            assert_eq!(insets(List(&settings)), Some(edges));
            assert_eq!(host_rows(List(&settings)), Some(vec![
                HostRows { node: 1, range: 1980..1982, retained: vec![1940] },
                HostRows { node: 2, range: 100..110, retained: vec![] },
            ]));
        }
        assert_eq!(host_rows(List(&settings[..10])), Some(vec![]));
        let own = [Input::Double(3.), Input::Bool(true)];
        let mut settings = [&settings[..], &[List(&own)]].concat();
        assert_eq!(insets(List(&settings)), Some(Some([40., 20.])));
        assert_eq!(host_rows(List(&settings)).unwrap().len(), 2);
        let host = FieldHost { text_field_inset: 3., aligns_by_writing_direction: true, ..FieldHost::PLAIN };
        assert_eq!(fields(List(&settings), false), Some(host));
        assert_eq!(fields(List(&settings[..11]), true), Some(FieldHost { hosts_text_fields: true, ..FieldHost::PLAIN }));
        let empty = [own[0], own[1], Input::Bool(true)];
        settings[11] = List(&empty);
        assert_eq!(fields(List(&settings), false), Some(FieldHost { empty_secret_host: true, ..host }));
        let invalid = [own[0], own[1], Int(1)];
        settings[11] = List(&invalid);
        assert_eq!(fields(List(&settings), false), None);
        settings[11] = List(&own[..1]);
        assert_eq!(fields(List(&settings), false), None);
        let invalid = [Int(1), Int(20), Int(10)];
        let bad = [List(&invalid)];
        settings[10] = List(&bad);
        assert_eq!(host_rows(List(&settings)), None);
    }

    #[test]
    fn text_cache_reuses_monotonic_width_ranges_and_ideal_samples() {
        let single = TextAnswer {
            size: Size { width: 45.0, height: 17.0 },
            reusable: true,
        };
        let mut cache = TextCache::new(TextSample {
            raw_width: 120.4,
            floored_width: floored_text_width(120.4),
            answer: single,
            broke: Some(false),
        });
        let hit = |got: Option<(TextAnswer, Option<bool>)>| {
            got.map(|(a, b)| (a.size.width, a.size.height, a.reusable, b))
        };
        let want = Some((45.0, 17.0, true, Some(false)));
        assert_eq!(hit(cache.find(120.9, floored_text_width(120.9))), want);
        assert_eq!(hit(cache.find(45.0, floored_text_width(45.0))), want);
        assert_eq!(hit(cache.find(240.0, floored_text_width(240.0))), want);
        assert_eq!(hit(cache.find(f64::INFINITY, f64::INFINITY)), want);
        assert_eq!(hit(cache.find_ideal()), want);
        assert!(cache.find(44.9, floored_text_width(44.9)).is_none());

        for w in [30.0, 25.0, 20.0, 15.0, 10.0] {
            cache.put(TextSample {
                raw_width: w,
                floored_width: w,
                answer: TextAnswer {
                    size: Size { width: w, height: 34.0 },
                    reusable: true,
                },
                broke: Some(true),
            });
        }
        assert_eq!(cache.extra.len(), 4);
    }
}

#[cfg(test)]
mod history_tests;

#[test]
fn a_pinch_and_a_turn_find_the_row_of_a_long_list() {
    let id = motion_tests::test_page(r##"state n = 0
ScrollView { List(spacing: 0) {
    for i in range(400) key i { HStack(spacing: 0) {
        Rect().frame(width: 60, height: 40).onMagnify { n += 1 }
        Rect().frame(width: 60, height: 40).onRotate { n += 1 }
        Rect().frame(width: 60, height: 40).onMagnify { n += 1 }.disabled(true)
        ZStack {
            Rect().frame(width: 60, height: 40).onMagnify { n += 1 }.yieldsToControls(true)
            Rect().frame(width: 20, height: 20).onTap { n += 1 }
        }
    } }.rowHeight(40)
} }.fillWidth().fillHeight()"##);
    let found = |x, y, rotate| pinch_handler(id, 90. + x, y, rotate, Slide::default());
    let first = found(30., 20., false).unwrap();
    assert_eq!(found(30., 20., true), None);
    assert_ne!(found(90., 20., true), Some(first));
    assert!(found(90., 20., true).is_some());
    assert_eq!(found(90., 20., false), None);
    assert_eq!(found(150., 20., false), None);
    assert!(found(185., 5., false).is_some());
    assert_eq!(found(210., 20., false), None);
    let next = found(30., 60., false).unwrap();
    assert_eq!(next >> 32, first >> 32);
    assert_ne!(next, first);
    assert_eq!(swipe_target(id, 120., 20., false, Slide::default()), None);
    assert!(crate::free(id));
    let plain = motion_tests::test_page("Rect().frame(width: 60, height: 40)");
    assert_eq!(pinch_handler(plain, 30., 20., false, Slide::default()), None);
    assert!(crate::free(plain));
}

#[test]
fn disabled_scroll_handlers_do_not_claim_the_gesture() {
    let id = motion_tests::test_page(r#"state n = 0
VStack(spacing: 0) {
    Rect().frame(width: 80, height: 40).onScroll { n += 1 }
    Rect().frame(width: 80, height: 40).onScroll { n += 1 }.disabled(true)
}"#);
    assert!(wheel_target(id, 210., 660., None, Slide::default()).is_some());
    assert!(wheel_target(id, 210., 700., None, Slide::default()).is_none());
    assert!(wheel_target(id, 210., 660., Some(false), Slide::default()).is_none());
    assert!(crate::free(id));
}
